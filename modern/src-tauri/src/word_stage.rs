// SPDX-License-Identifier: Apache-2.0

//! Owned, restricted staging for temporarily opening user-approved Word bytes.

use aitsnap_project_core::{ProjectError, word::ReportScratch};
use std::io;

pub const STAGE_PREFIX: &str = "aitsnap-word-";
const HEX: &[u8] = b"0123456789abcdef";

pub struct PrivateStage {
    pinned: Option<ReportScratch>,
}

impl PrivateStage {
    pub fn create(parent: &ReportScratch) -> io::Result<Self> {
        for _ in 0..4 {
            let mut entropy = [0u8; 16];
            getrandom::fill(&mut entropy)
                .map_err(|_| io::Error::other("cannot allocate a private Word stage"))?;
            let mut name = String::from(STAGE_PREFIX);
            for byte in entropy {
                name.push(char::from(HEX[usize::from(byte >> 4)]));
                name.push(char::from(HEX[usize::from(byte & 15)]));
            }
            match parent.create_private_child(&name) {
                Ok(pinned) => {
                    return Ok(Self {
                        pinned: Some(pinned),
                    });
                }
                Err(ProjectError::Io(error)) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io::Error::other(error)),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Word stage names are occupied",
        ))
    }

    pub fn scratch(&self) -> &ReportScratch {
        self.pinned
            .as_ref()
            .expect("Word stage remains pinned until drop")
    }

    #[cfg(test)]
    pub fn path(&self) -> &std::path::Path {
        self.scratch().path()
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
            // Unknown Office or recovery files retain the restricted directory.
            let _ = pinned.discard_empty_child();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::c_void, os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::Foundation::LocalFree;

    struct TestDescriptor(*mut c_void);

    impl Drop for TestDescriptor {
        fn drop(&mut self) {
            // The Windows ACL query returned an allocation owned by this test.
            unsafe { LocalFree(self.0) };
        }
    }

    #[test]
    fn private_stage_disables_parent_acl_inheritance_and_keeps_unknown_files() {
        use windows_sys::Win32::Security::{
            Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT},
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, SE_DACL_PROTECTED,
        };

        let parent = tempfile::tempdir().unwrap();
        let stage = PrivateStage::create(&ReportScratch::open(parent.path()).unwrap()).unwrap();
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
        let descriptor = TestDescriptor(descriptor);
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
        let stage = PrivateStage::create(&ReportScratch::open(parent.path()).unwrap()).unwrap();
        let path = stage.path().to_owned();
        let io = ReportScratch::open(&path).unwrap();
        io.publish("input.docx", b"synthetic").unwrap();
        io.publish("request.json", b"fixture").unwrap();
        drop(io);
        drop(stage);
        assert!(!path.exists());
    }
}
