// SPDX-License-Identifier: Apache-2.0

use crate::ProjectError;
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fs::Metadata,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(windows)]
#[path = "storage/windows.rs"]
mod platform;
#[cfg(not(windows))]
#[path = "storage/portable.rs"]
mod platform;

pub use platform::Directory;
#[cfg(windows)]
pub(crate) fn local_file_identity(file: &std::fs::File) -> Result<[u64; 3], ProjectError> {
    platform::report_destination::identity(file)
}

#[cfg(windows)]
pub(crate) mod report_target;

pub fn sha256(bytes: &[u8]) -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut result = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        result.push(char::from(HEX[usize::from(byte >> 4)]));
        result.push(char::from(HEX[usize::from(byte & 15)]));
    }
    result
}

fn check_regular_metadata(metadata: &Metadata) -> Result<(), ProjectError> {
    if !metadata.is_file() || redirected(metadata) {
        return Err(ProjectError::Invalid("expected a regular local file"));
    }
    Ok(())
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

pub(crate) fn validate_component(component: &OsStr) -> Result<(), ProjectError> {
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
        .trim_end()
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

pub fn same_local_path(first: &Path, second: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
        let mut first: Vec<u16> = first.as_os_str().encode_wide().collect();
        let mut second: Vec<u16> = second.as_os_str().encode_wide().collect();
        let verbatim = [92, 92, 63, 92];
        for drive in [&mut first, &mut second] {
            if drive.starts_with(&verbatim) {
                drive.drain(..verbatim.len());
            }
        }
        let Ok(first_len) = i32::try_from(first.len()) else {
            return false;
        };
        let Ok(second_len) = i32::try_from(second.len()) else {
            return false;
        };
        // Both UTF-16 backing buffers outlive the length-bounded ordinal comparison.
        (unsafe { CompareStringOrdinal(first.as_ptr(), first_len, second.as_ptr(), second_len, 1) })
            == CSTR_EQUAL
    }
    #[cfg(not(windows))]
    {
        first == second
    }
}

impl Directory {
    #[cfg(all(windows, feature = "legacy-import"))]
    pub(crate) fn local_identity(&self) -> Result<[u64; 3], ProjectError> {
        self.report_directory_identity()
    }

    pub fn read_bounded(
        &self,
        name: impl AsRef<OsStr>,
        maximum: u64,
    ) -> Result<Vec<u8>, ProjectError> {
        let file = self.open_file(name.as_ref())?;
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

    pub fn read_json<T: DeserializeOwned>(
        &self,
        name: impl AsRef<OsStr>,
        maximum: u64,
    ) -> Result<T, ProjectError> {
        serde_json::from_slice(&self.read_bounded(name, maximum)?)
            .map_err(|_| ProjectError::Integrity("workspace record is not valid for this format"))
    }

    pub fn publish_json<T: Serialize>(
        &self,
        name: impl AsRef<OsStr>,
        value: &T,
    ) -> Result<(), ProjectError> {
        let bytes = serde_json::to_vec(value)
            .map_err(|_| ProjectError::Invalid("workspace record cannot be encoded"))?;
        self.publish(name.as_ref(), &bytes)
    }
}

pub struct Destination {
    directory: Arc<Directory>,
    name: OsString,
}

impl Destination {
    /// The display path is for the caller or an explicitly selected external adapter.
    /// In-process I/O always uses the retained directory capability.
    pub fn path(&self) -> PathBuf {
        self.directory.path().join(&self.name)
    }

    pub fn publish(&self, bytes: &[u8]) -> Result<(), ProjectError> {
        self.directory.publish(&self.name, bytes)
    }

    pub fn exists(&self) -> Result<bool, ProjectError> {
        self.directory.exists(&self.name)
    }

    pub fn read_bounded(&self, maximum: u64) -> Result<Vec<u8>, ProjectError> {
        self.directory.read_bounded(&self.name, maximum)
    }
}

pub fn checked_destination(path: &Path, extension: &str) -> Result<Destination, ProjectError> {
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
    Ok(Destination {
        directory: Directory::open(parent, false)?,
        name: name.to_owned(),
    })
}
