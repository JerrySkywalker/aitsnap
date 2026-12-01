// SPDX-License-Identifier: Apache-2.0

use crate::ProjectError;
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::{self, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

pub fn sha256(bytes: &[u8]) -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut result = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        result.push(char::from(HEX[usize::from(byte >> 4)]));
        result.push(char::from(HEX[usize::from(byte & 15)]));
    }
    result
}

pub fn check_file(path: &Path) -> Result<Metadata, ProjectError> {
    let metadata = fs::symlink_metadata(path)?;
    check_regular_metadata(&metadata)?;
    Ok(metadata)
}

pub fn check_regular_metadata(metadata: &Metadata) -> Result<(), ProjectError> {
    if !metadata.is_file() || redirected(metadata) {
        return Err(ProjectError::Invalid("expected a regular local file"));
    }
    Ok(())
}

pub fn reject_reparse_open(options: &mut OpenOptions) {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(not(windows))]
    let _ = options;
}

pub fn same_local_path(first: &Path, second: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
        let first: Vec<u16> = first.as_os_str().encode_wide().collect();
        let second: Vec<u16> = second.as_os_str().encode_wide().collect();
        let Ok(first_len) = i32::try_from(first.len()) else {
            return false;
        };
        let Ok(second_len) = i32::try_from(second.len()) else {
            return false;
        };
        // UTF-16 backing buffers outlive this length-bounded ordinal comparison.
        (unsafe { CompareStringOrdinal(first.as_ptr(), first_len, second.as_ptr(), second_len, 1) })
            == CSTR_EQUAL
    }
    #[cfg(not(windows))]
    {
        first == second
    }
}

fn redirected(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    false
}

fn validate_component(component: &OsStr) -> Result<(), ProjectError> {
    let text = component
        .to_str()
        .ok_or(ProjectError::Invalid("path component is not valid Unicode"))?;
    if text.is_empty()
        || text.ends_with(['.', ' '])
        || text
            .chars()
            .any(|character| character.is_control() || "<>:\"/\\|?*".contains(character))
    {
        return Err(ProjectError::Invalid("unsafe local path component"));
    }

    let stem = text
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || (stem.starts_with("COM") || stem.starts_with("LPT"))
        && matches!(
            stem.get(3..),
            Some("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        )
    {
        return Err(ProjectError::Invalid(
            "Windows device names cannot be used for project files",
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn check_drive(prefix: std::path::Prefix<'_>) -> Result<(), ProjectError> {
    use std::path::Prefix;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let drive = match prefix {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
        _ => {
            return Err(ProjectError::Invalid(
                "network and device paths are outside the local workspace",
            ));
        }
    };
    let root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
    // The input is a complete NUL-terminated drive root.
    let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
    // Windows DRIVE_REMOVABLE, DRIVE_FIXED and DRIVE_RAMDISK.
    if !matches!(kind, 2 | 3 | 6) {
        return Err(ProjectError::Invalid(
            "the selected drive is not an accessible local volume",
        ));
    }
    Ok(())
}

pub fn checked_directory(path: &Path) -> Result<PathBuf, ProjectError> {
    if !path.is_absolute() {
        return Err(ProjectError::Invalid("choose an absolute local directory"));
    }
    let mut built = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => {
                #[cfg(windows)]
                check_drive(prefix.kind())?;
                built.push(prefix.as_os_str());
                continue;
            }
            Component::RootDir => built.push(component.as_os_str()),
            Component::Normal(name) => {
                validate_component(name)?;
                built.push(name);
            }
            Component::CurDir | Component::ParentDir => {
                return Err(ProjectError::Invalid(
                    "directory traversal is not supported",
                ));
            }
        }
        let status = fs::symlink_metadata(&built)?;
        if !status.is_dir() || redirected(&status) {
            return Err(ProjectError::Invalid(
                "choose a real local directory without redirections",
            ));
        }
    }

    let resolved = fs::canonicalize(&built)?;
    #[cfg(windows)]
    if let Some(Component::Prefix(prefix)) = resolved.components().next() {
        check_drive(prefix.kind())?;
    }
    Ok(resolved)
}

pub fn child_directory(root: &Path, name: &str) -> Result<PathBuf, ProjectError> {
    validate_component(OsStr::new(name))?;
    let path = checked_directory(root)?.join(name);
    match fs::create_dir(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    checked_directory(&path)
}

pub fn checked_destination(path: &Path, extension: &str) -> Result<PathBuf, ProjectError> {
    let name = path
        .file_name()
        .ok_or(ProjectError::Invalid("choose a local output file"))?;
    validate_component(name)?;
    if !path
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
    {
        return Err(ProjectError::Invalid(
            "the output file has an unsupported extension",
        ));
    }
    let parent = path
        .parent()
        .ok_or(ProjectError::Invalid("choose a local output directory"))?;
    checked_directory(parent).map(|directory| directory.join(name))
}

pub fn read_bounded(path: &Path, maximum: u64) -> Result<Vec<u8>, ProjectError> {
    check_file(path)?;
    let mut options = OpenOptions::new();
    options.read(true);
    reject_reparse_open(&mut options);
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    check_regular_metadata(&metadata)?;
    if metadata.len() > maximum {
        return Err(ProjectError::Invalid("local file exceeds the size limit"));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(maximum + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > maximum {
        return Err(ProjectError::Invalid("local file exceeds the size limit"));
    }
    Ok(bytes)
}

pub fn read_json<T: DeserializeOwned>(path: &Path, maximum: u64) -> Result<T, ProjectError> {
    serde_json::from_slice(&read_bounded(path, maximum)?)
        .map_err(|_| ProjectError::Integrity("workspace record is not valid for this format"))
}

pub fn publish_json<T: Serialize>(path: &Path, value: &T) -> Result<(), ProjectError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|_| ProjectError::Invalid("workspace record cannot be encoded"))?;
    publish_new(path, &bytes)
}

pub fn publish_new(path: &Path, bytes: &[u8]) -> Result<(), ProjectError> {
    let parent = path
        .parent()
        .ok_or(ProjectError::Invalid("output needs a local directory"))?;
    let name = path
        .file_name()
        .ok_or(ProjectError::Invalid("output needs a file name"))?;
    validate_component(name)?;
    let parent = checked_directory(parent)?;
    let destination = parent.join(name);
    let mut pending = tempfile::Builder::new()
        .prefix(".aitsnap-")
        .tempfile_in(&parent)?;
    pending.write_all(bytes)?;
    pending.as_file().sync_all()?;
    if let Err(error) = pending.persist_noclobber(&destination) {
        if error.error.kind() == io::ErrorKind::AlreadyExists {
            return Err(ProjectError::Conflict("output already exists"));
        }
        return Err(error.error.into());
    }
    #[cfg(unix)]
    fs::File::open(&parent)?.sync_all()?;
    Ok(())
}
