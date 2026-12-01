// SPDX-License-Identifier: Apache-2.0

//! Owned, restricted staging for temporarily opening user-approved Word bytes.

use aitsnap_project_core::word::ReportScratch;
use std::{
    ffi::c_void,
    fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, HANDLE, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::CreateDirectoryW,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

pub const STAGE_PREFIX: &str = "aitsnap-word-";
const HEX: &[u8] = b"0123456789abcdef";

pub struct PrivateStage {
    path: PathBuf,
    pinned: Option<ReportScratch>,
}

impl PrivateStage {
    pub fn create(parent: &Path) -> io::Result<Self> {
        let root = ReportScratch::open(parent).map_err(io::Error::other)?;
        let descriptor = descriptor_for_current_user()?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        for _ in 0..4 {
            let mut entropy = [0u8; 16];
            getrandom::fill(&mut entropy)
                .map_err(|_| io::Error::other("cannot allocate a private Word stage"))?;
            let mut name = String::from(STAGE_PREFIX);
            for byte in entropy {
                name.push(char::from(HEX[usize::from(byte >> 4)]));
                name.push(char::from(HEX[usize::from(byte & 15)]));
            }
            let path = root.path().join(name);
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            // The explicit DACL is applied atomically when the random directory
            // is created. An inherited workspace ACL is never used for copies.
            if unsafe { CreateDirectoryW(wide.as_ptr(), &attributes) } != 0 {
                let pinned = ReportScratch::open(&path).map_err(io::Error::other)?;
                return Ok(Self {
                    path,
                    pinned: Some(pinned),
                });
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
                return Err(error);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Word stage names are occupied",
        ))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PrivateStage {
    fn drop(&mut self) {
        if let Some(pinned) = self.pinned.take() {
            for name in [
                "request.json",
                "response.json",
                super::word_worker::INPUT_DOCUMENT,
                super::word_worker::OUTPUT_DOCUMENT,
                super::word_worker::BOOTSTRAP_DOCUMENT,
            ] {
                let _ = pinned.discard_generated(name);
            }
            for index in 0..super::word_worker::ITEM_LIMIT {
                let _ = pinned.discard_generated(&super::word_worker::image_name(index));
            }
            drop(pinned);
            // Only remove the empty directory we created. Unexpected Office
            // recovery/lock files retain the restricted directory for inspection.
            let _ = fs::remove_dir(&self.path);
        }
    }
}

struct Allocated(*mut c_void);

impl Drop for Allocated {
    fn drop(&mut self) {
        // Both Windows descriptor conversion routines allocate with LocalAlloc.
        unsafe {
            LocalFree(self.0);
        }
    }
}

struct Token(HANDLE);

impl Drop for Token {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn descriptor_for_current_user() -> io::Result<Allocated> {
    let mut raw = null_mut();
    // Query only the launching user's SID. Neither the token nor SID is logged.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = Token(raw);
    let mut required = 0u32;
    unsafe {
        GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut required);
    }
    if required < size_of::<TOKEN_USER>() as u32 || required > 4096 {
        return Err(io::Error::other("invalid Word stage user identity"));
    }
    let mut user = vec![0u64; (required as usize).div_ceil(size_of::<u64>())];
    let buffer = user.as_mut_ptr().cast::<c_void>();
    if unsafe { GetTokenInformation(token.0, TokenUser, buffer, required, &mut required) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut sid_text = null_mut();
    // The successful query returned a TOKEN_USER and SID stored in the live buffer.
    let sid = unsafe { (*buffer.cast::<TOKEN_USER>()).User.Sid };
    if unsafe { ConvertSidToStringSidW(sid, &mut sid_text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _sid_owner = Allocated(sid_text.cast());
    let mut utf16 = Vec::new();
    // Windows returned a NUL-terminated SID. Bound concatenation to SDDL's SID grammar.
    for index in 0..192 {
        let unit = unsafe { *sid_text.add(index) };
        if unit == 0 {
            break;
        }
        utf16.push(unit);
    }
    let sid = String::from_utf16(&utf16).map_err(io::Error::other)?;
    if !sid.starts_with("S-1-")
        || sid.len() >= 192
        || !sid[1..]
            .bytes()
            .all(|byte| byte == b'-' || byte.is_ascii_digit())
    {
        return Err(io::Error::other("unsupported Word stage user identity"));
    }
    // P protects the directory from inheritance. CI/OI copies this policy to
    // the staged document, Office's temporary files and the helper's response.
    let sddl: Vec<_> = format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;{sid})")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut descriptor = null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(Allocated(descriptor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_stage_disables_parent_acl_inheritance_and_keeps_unknown_files() {
        use windows_sys::Win32::Security::{
            Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT},
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, SE_DACL_PROTECTED,
        };

        let parent = tempfile::tempdir().unwrap();
        let stage = PrivateStage::create(parent.path()).unwrap();
        let path = stage.path().to_owned();
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut descriptor = null_mut();
        let mut dacl = null_mut();
        // The call reads only the ACL of the task-owned synthetic stage.
        let status = unsafe {
            GetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(status, 0);
        let descriptor = Allocated(descriptor);
        let mut controls = 0;
        let mut revision = 0;
        assert_ne!(
            unsafe { GetSecurityDescriptorControl(descriptor.0, &mut controls, &mut revision) },
            0
        );
        assert_ne!(controls & SE_DACL_PROTECTED, 0);
        assert!(!dacl.is_null());
        assert_eq!(unsafe { (*dacl).AceCount }, 2);
        let io = ReportScratch::open(&path).unwrap();
        io.publish("input.docx", b"synthetic").unwrap();
        io.publish("unrecognized.tmp", b"retain this recovery evidence")
            .unwrap();
        drop(io);
        drop(stage);
        assert!(!path.join("input.docx").exists());
        assert!(path.join("unrecognized.tmp").is_file());
    }

    #[test]
    fn private_stage_removes_its_exact_known_files() {
        let parent = tempfile::tempdir().unwrap();
        let stage = PrivateStage::create(parent.path()).unwrap();
        let path = stage.path().to_owned();
        let io = ReportScratch::open(&path).unwrap();
        io.publish("input.docx", b"synthetic").unwrap();
        io.publish("request.json", b"fixture").unwrap();
        drop(io);
        drop(stage);
        assert!(!path.exists());
    }
}
