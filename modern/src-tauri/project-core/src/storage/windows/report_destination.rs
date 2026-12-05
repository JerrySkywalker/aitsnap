// SPDX-License-Identifier: Apache-2.0

//! Windows publication of a verified private Word working copy.
//! Keep the original handle exclusive until the update is no longer reversible.

use super::*;
use crate::storage::report_target::ReportPublicationOutcome;
use std::ffi::c_void;
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, GetKernelObjectSecurity,
        GetTokenInformation, OWNER_SECURITY_INFORMATION, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_ENCRYPTED,
        FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_READONLY,
        FILE_ATTRIBUTE_SPARSE_FILE, FILE_ATTRIBUTE_SYSTEM, FILE_ID_INFO, FILE_SHARE_DELETE,
        FileIdInfo, GetFileInformationByHandle, READ_CONTROL,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

fn attributes(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION, ProjectError> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // File owns the handle for this call, and info is a writable Win32 structure.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(info)
}

pub(in crate::storage) fn identity(file: &File) -> Result<[u64; 3], ProjectError> {
    let entry = attributes(file)?;
    let join = |hi: u32, lo: u32| (u64::from(hi) << 32) | u64::from(lo);
    let file_id = join(entry.nFileIndexHigh, entry.nFileIndexLow);
    if file_id == 0 {
        return Err(ProjectError::Invalid("local file identity is unavailable"));
    }
    Ok([
        u64::from(entry.dwVolumeSerialNumber),
        file_id,
        join(
            entry.ftCreationTime.dwHighDateTime,
            entry.ftCreationTime.dwLowDateTime,
        ),
    ])
}

pub(in crate::storage) fn plain_data_stream(file: &File) -> Result<(), ProjectError> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_STREAM_INFO, FileStreamInfo};
    // The expected record is only the primary NTFS data stream. A longer
    // result or unsupported enumeration is rejected rather than copied.
    let mut result = [0u64; 32];
    // The initialized buffer is aligned and remains writable for this Win32 call.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStreamInfo,
            result.as_mut_ptr().cast(),
            size_of_val(&result) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    // The entire buffer was initialized and only fixed offsets are read.
    let bytes =
        unsafe { std::slice::from_raw_parts(result.as_ptr().cast::<u8>(), size_of_val(&result)) };
    let length_offset = offset_of!(FILE_STREAM_INFO, StreamNameLength);
    let name_offset = offset_of!(FILE_STREAM_INFO, StreamName);
    let length =
        u32::from_ne_bytes(bytes[length_offset..length_offset + 4].try_into().unwrap()) as usize;
    const PRIMARY: &[u8] = b":\0:\0$\0D\0A\0T\0A\0";
    if bytes[..4] != [0, 0, 0, 0]
        || length != PRIMARY.len()
        || bytes[name_offset..name_offset + PRIMARY.len()] != *PRIMARY
    {
        return Err(ProjectError::Invalid(
            "Word documents with alternate data streams are unsupported",
        ));
    }
    Ok(())
}

fn owner_and_access(file: &File) -> Result<Vec<u8>, ProjectError> {
    const REQUEST: u32 =
        OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut needed = 0u32;
    // Ask for size, then fill a naturally aligned security descriptor buffer.
    unsafe {
        GetKernelObjectSecurity(file.as_raw_handle(), REQUEST, null_mut(), 0, &mut needed);
    }
    if !(1..=64 * 1024).contains(&needed) {
        return Err(ProjectError::Invalid(
            "cannot compare local document file permissions",
        ));
    }
    let mut buffer = vec![0u64; (needed as usize).div_ceil(size_of::<u64>())];
    let raw = buffer.as_mut_ptr().cast();
    // raw remains live and the call receives exactly the allocated size (or less).
    if unsafe { GetKernelObjectSecurity(file.as_raw_handle(), REQUEST, raw, needed, &mut needed) }
        == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    // The OS returned a self-relative descriptor. Never interpret embedded offsets.
    Ok(unsafe { std::slice::from_raw_parts(raw.cast::<u8>(), needed as usize) }.to_vec())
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

fn directory_identity(file: &File) -> Result<(u64, [u8; 16]), ProjectError> {
    let status = file.metadata()?;
    if !status.is_dir() || super::super::redirected(&status) {
        return Err(ProjectError::Invalid(
            "Word staging requires a real local directory",
        ));
    }
    let mut info = FILE_ID_INFO::default();
    // A live File owns the handle and the initialized output remains valid for Win32.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    if info.FileId.Identifier == [0; 16] {
        return Err(ProjectError::Integrity(
            "Word stage directory identity is unavailable",
        ));
    }
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}

fn discard_observed_private_stage(
    parent: &Directory,
    name: &[u16],
    witness: &File,
) -> Result<(), ProjectError> {
    let held = open_native(
        Some(&parent.handle),
        name,
        FILE_READ_ATTRIBUTES | DELETE,
        NORMAL_SHARE,
        FILE_OPEN,
        FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    )?;
    if directory_identity(&held)? != directory_identity(witness)? {
        return Err(ProjectError::Conflict(
            "Word stage directory identity changed",
        ));
    }
    // NT only marks the exact empty directory. Unexpected recovery files survive.
    mark_for_deletion(&held)?;
    Ok(())
}

impl Directory {
    pub(in crate::storage) fn create_private_report_stage(
        self: &Arc<Self>,
        name: &OsStr,
    ) -> Result<Arc<Self>, ProjectError> {
        validate_component(name)?;
        let descriptor = descriptor_for_current_user()?;
        let handle = open_native_with_security(
            Some(&self.handle),
            &units(name)?,
            DIRECTORY_ACCESS,
            NORMAL_SHARE,
            FILE_CREATE,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
            descriptor.0.cast(),
        )?;
        Ok(Arc::new(Self::from_handle(
            handle,
            self.path.join(name),
            Some(self.clone()),
        )?))
    }

    pub(in crate::storage) fn discard_private_report_stage(
        self: Arc<Self>,
    ) -> Result<(), ProjectError> {
        let parent = self._parent.as_ref().cloned().ok_or(ProjectError::Invalid(
            "Word stage parent capability is unavailable",
        ))?;
        let name = units(
            self.path
                .file_name()
                .ok_or(ProjectError::Invalid("Word stage name is unavailable"))?,
        )?;
        let witness = open_native(
            Some(&parent.handle),
            &name,
            FILE_READ_ATTRIBUTES,
            NORMAL_SHARE | FILE_SHARE_DELETE,
            FILE_OPEN,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        if directory_identity(&witness)? != directory_identity(&self.handle)? {
            return Err(ProjectError::Conflict(
                "Word stage directory identity changed",
            ));
        }
        // Hold the original object alive while letting the deny-delete pin go.
        // The next open alone can request DELETE. It is checked before disposition.
        drop(self);
        discard_observed_private_stage(&parent, &name, &witness)
    }

    pub(in crate::storage) fn discard_generated(&self, name: &OsStr) -> Result<(), ProjectError> {
        let held = self.file(name, DELETE | FILE_READ_ATTRIBUTES, 0, FILE_OPEN)?;
        discard_stage(&held);
        Ok(())
    }

    pub(in crate::storage) fn report_directory_identity(&self) -> Result<[u64; 3], ProjectError> {
        identity(&self.handle)
    }

    pub(in crate::storage) fn reserve_report_append(
        &self,
        name: &OsStr,
    ) -> Result<File, ProjectError> {
        let file = self.file(
            name,
            FILE_READ_DATA | FILE_READ_ATTRIBUTES | DELETE | READ_CONTROL,
            0,
            FILE_OPEN,
        )?;
        plain_data_stream(&file)?;
        let info = attributes(&file)?;
        let unsupported = FILE_ATTRIBUTE_READONLY
            | FILE_ATTRIBUTE_HIDDEN
            | FILE_ATTRIBUTE_SYSTEM
            | FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_ENCRYPTED
            | FILE_ATTRIBUTE_COMPRESSED
            | FILE_ATTRIBUTE_SPARSE_FILE;
        if info.dwFileAttributes & unsupported != 0 || info.nNumberOfLinks != 1 {
            return Err(ProjectError::Invalid(
                "report append requires an ordinary, unprotected, single-link file",
            ));
        }
        Ok(file)
    }

    pub(in crate::storage) fn prepare_report_candidate(
        &self,
        original: Option<&File>,
        bytes: &[u8],
    ) -> Result<(File, String), ProjectError> {
        let (mut candidate, name) = self.report_stage()?;
        let prepare = (|| -> Result<(), ProjectError> {
            candidate.write_all(bytes)?;
            candidate.sync_all()?;
            // Refuse an append that would change the original access descriptor.
            if let Some(original) = original
                && owner_and_access(&candidate)? != owner_and_access(original)?
            {
                return Err(ProjectError::Invalid(
                    "report append would change document ownership or access",
                ));
            }
            Ok(())
        })();
        if let Err(error) = prepare {
            discard_stage(&candidate);
            return Err(error);
        }
        Ok((candidate, name))
    }

    pub(in crate::storage) fn publish_report_candidate(
        &self,
        name: &OsStr,
        append: Option<(&OsStr, &File)>,
        candidate: &File,
    ) -> Result<ReportPublicationOutcome, ProjectError> {
        validate_component(name)?;
        let destination = units(name)?;
        let Some((backup, original)) = append else {
            return match rename_new_io(candidate, &self.handle, &destination) {
                Ok(()) => Ok(ReportPublicationOutcome::Published),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    Ok(ReportPublicationOutcome::CreateCollision)
                }
                Err(error) => Err(error.into()),
            };
        };
        validate_component(backup)?;
        // The durable journal intent precedes these non-overwriting renames.
        // A crash between them leaves the exact original at the backup name.
        rename_new(original, &self.handle, &units(backup)?)?;
        if let Err(error) = rename_new(candidate, &self.handle, &destination) {
            if rename_new(original, &self.handle, &destination).is_err() {
                return Err(ProjectError::Conflict(
                    "Word append interrupted; inspect the verified original backup",
                ));
            }
            return Err(error);
        }
        Ok(ReportPublicationOutcome::Published)
    }

    pub(in crate::storage) fn discard_report_candidate(&self, candidate: &File) {
        discard_stage(candidate);
    }

    pub(in crate::storage) fn restore_report_backup(
        &self,
        backup: &File,
        destination: &OsStr,
    ) -> Result<(), ProjectError> {
        validate_component(destination)?;
        rename_new(backup, &self.handle, &units(destination)?)
    }

    fn report_stage(&self) -> Result<(File, String), ProjectError> {
        for _ in 0..16 {
            let serial = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let name = format!(".aitsnap-report-stage-{}-{serial}", std::process::id());
            let label: Vec<u16> = name.encode_utf16().collect();
            match open_native(
                Some(&self.handle),
                &label,
                FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | DELETE | READ_CONTROL,
                0,
                FILE_CREATE,
                FILE_OPEN_REPARSE_POINT,
            ) {
                Ok(file) => return Ok((file, name)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(ProjectError::Conflict("report staging names are occupied"))
    }
}

#[cfg(test)]
mod stage_tests {
    use super::*;

    #[test]
    fn private_stage_protects_acl_and_preserves_unknown_recovery_files() {
        use windows_sys::Win32::Security::{
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
            GetSecurityDescriptorControl, SE_DACL_PROTECTED,
        };

        let temp = tempfile::tempdir().unwrap();
        let parent = Directory::open(temp.path(), false).unwrap();
        let name = OsStr::new("protected-stage");
        let stage = parent.create_private_report_stage(name).unwrap();
        let inspector = open_native(
            Some(&parent.handle),
            &units(name).unwrap(),
            READ_CONTROL,
            NORMAL_SHARE,
            FILE_OPEN,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )
        .unwrap();
        let mut dacl = null_mut();
        let mut descriptor = null_mut();
        assert_eq!(
            unsafe {
                GetSecurityInfo(
                    inspector.as_raw_handle(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    &mut dacl,
                    null_mut(),
                    &mut descriptor,
                )
            },
            0
        );
        let descriptor = Allocated(descriptor);
        let mut control = 0;
        let mut revision = 0;
        assert_ne!(
            unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) },
            0
        );
        assert_ne!(control & SE_DACL_PROTECTED, 0);
        assert!(!dacl.is_null());
        assert_eq!(unsafe { (*dacl).AceCount }, 2);
        drop(inspector);

        let evidence = OsStr::new("retain.tmp");
        stage.publish(evidence, b"synthetic recovery").unwrap();
        let _ = stage.discard_private_report_stage();
        assert_eq!(
            std::fs::read(temp.path().join(name).join(evidence)).unwrap(),
            b"synthetic recovery"
        );

        let empty = OsStr::new("empty-stage");
        parent
            .create_private_report_stage(empty)
            .unwrap()
            .discard_private_report_stage()
            .unwrap();
        assert!(!temp.path().join(empty).exists());
    }

    #[test]
    fn private_stage_cleanup_refuses_replaced_empty_name() {
        let temp = tempfile::tempdir().unwrap();
        let parent = Directory::open(temp.path(), false).unwrap();
        let original_name = OsStr::new("created-stage");
        let alternate_name = OsStr::new("moved-stage");
        let stage = parent.create_private_report_stage(original_name).unwrap();
        let relative = units(original_name).unwrap();
        let witness = open_native(
            Some(&parent.handle),
            &relative,
            FILE_READ_ATTRIBUTES,
            NORMAL_SHARE | FILE_SHARE_DELETE,
            FILE_OPEN,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )
        .unwrap();
        assert_eq!(
            directory_identity(&witness).unwrap(),
            directory_identity(&stage.handle).unwrap()
        );
        drop(stage);

        let replacement = temp.path().join(original_name);
        let alternate = temp.path().join(alternate_name);
        std::fs::rename(&replacement, &alternate).unwrap();
        std::fs::create_dir(&replacement).unwrap();
        assert!(matches!(
            discard_observed_private_stage(&parent, &relative, &witness),
            Err(ProjectError::Conflict(
                "Word stage directory identity changed"
            ))
        ));
        assert!(replacement.is_dir());
        assert!(alternate.is_dir());

        discard_observed_private_stage(&parent, &units(alternate_name).unwrap(), &witness).unwrap();
        drop(witness);
        assert!(!alternate.exists());
        assert!(replacement.is_dir());
    }
}
