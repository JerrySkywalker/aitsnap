// SPDX-License-Identifier: Apache-2.0

//! Windows publication of a verified private Word working copy.
//! Keep the original handle exclusive until the update is no longer reversible.

use super::*;
use crate::storage::report_target::ReportPublicationOutcome;
use windows_sys::Win32::{
    Security::{
        DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, GetKernelObjectSecurity,
        OWNER_SECURITY_INFORMATION,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_ENCRYPTED,
        FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_READONLY,
        FILE_ATTRIBUTE_SPARSE_FILE, FILE_ATTRIBUTE_SYSTEM, GetFileInformationByHandle,
        READ_CONTROL,
    },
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

impl Directory {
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
