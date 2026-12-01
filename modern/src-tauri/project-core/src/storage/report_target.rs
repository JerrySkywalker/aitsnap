// SPDX-License-Identifier: Apache-2.0

//! A Word worker receives only private staged copies. These capabilities stay in the host.

use super::{Destination, Directory, ProjectError, checked_destination, sha256};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) const MAX_DOCUMENT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportBinding {
    pub directory: [u64; 3],
    pub original: Option<[u64; 3]>,
}

pub struct ReportDestination {
    selected: Destination,
    original: Option<File>,
    backup: Option<OsString>,
}

impl ReportDestination {
    pub fn open(
        path: &Path,
        binding: &ReportBinding,
        expected_sha256: Option<&str>,
        backup: &str,
    ) -> Result<Self, ProjectError> {
        let selected = checked_destination(path, "docx")?;
        if selected.directory.report_directory_identity()? != binding.directory {
            return Err(ProjectError::Conflict(
                "selected Word folder identity changed",
            ));
        }
        let (original, backup) = match expected_sha256 {
            Some(expected) => {
                if selected.directory.exists(OsStr::new(backup))? {
                    return Err(ProjectError::Conflict(
                        "a previous append backup already exists",
                    ));
                }
                let held = selected.directory.reserve_report_append(&selected.name)?;
                let matches_identity = super::platform::report_destination::identity(&held)
                    .is_ok_and(|actual| Some(actual) == binding.original);
                if !matches_identity || sha256(&read(&held)?) != expected {
                    return Err(ProjectError::Conflict(
                        "selected Word document identity or content changed",
                    ));
                }
                (Some(held), Some(OsString::from(backup)))
            }
            None => {
                if binding.original.is_some() || selected.exists()? {
                    return Err(ProjectError::Conflict("Word create target already exists"));
                }
                (None, None)
            }
        };
        Ok(Self {
            selected,
            original,
            backup,
        })
    }

    pub fn original_bytes(&self) -> Result<Option<Vec<u8>>, ProjectError> {
        self.original.as_ref().map(read).transpose()
    }

    pub fn publish(self, bytes: &[u8]) -> Result<(), ProjectError> {
        if bytes.is_empty() || bytes.len() as u64 > MAX_DOCUMENT_BYTES {
            return Err(ProjectError::Invalid(
                "Word output exceeds the storage limit",
            ));
        }
        match (self.original, self.backup) {
            (Some(original), Some(backup)) => self.selected.directory.publish_report_append(
                &self.selected.name,
                &backup,
                original,
                bytes,
            ),
            (None, None) => self.selected.publish(bytes),
            _ => Err(ProjectError::Integrity(
                "report file capability is inconsistent",
            )),
        }
    }
}

fn read(file: &File) -> Result<Vec<u8>, ProjectError> {
    use std::io::{Seek, SeekFrom};
    let mut file = file;
    if file.metadata()?.len() > MAX_DOCUMENT_BYTES {
        return Err(ProjectError::Invalid(
            "selected Word document exceeds 64 MiB",
        ));
    }
    file.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    file.take(MAX_DOCUMENT_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err(ProjectError::Invalid(
            "selected Word document exceeds 64 MiB",
        ));
    }
    Ok(bytes)
}

pub(crate) fn snapshot_for(
    selected: &Destination,
    append: bool,
) -> Result<(ReportBinding, Option<String>), ProjectError> {
    let (original, digest) = if append {
        let handle = selected.directory.open_file(&selected.name)?;
        (
            Some(super::platform::report_destination::identity(&handle)?),
            Some(sha256(&read(&handle)?)),
        )
    } else {
        if selected.exists()? {
            return Err(ProjectError::Conflict("Word create target already exists"));
        }
        (None, None)
    };
    Ok((
        ReportBinding {
            directory: selected.directory.report_directory_identity()?,
            original,
        },
        digest,
    ))
}
pub(crate) fn inspect_candidate(selected: &Destination) -> Result<Vec<u8>, ProjectError> {
    let handle = selected.directory.open_file(&selected.name)?;
    super::platform::report_destination::plain_data_stream(&handle)?;
    read(&handle)
}

pub(crate) fn same_folder(
    selected: &Destination,
    binding: &ReportBinding,
) -> Result<bool, ProjectError> {
    Ok(selected.directory.report_directory_identity()? == binding.directory)
}

/// Existing staging directories and files are accessed via local pinned handles.
pub struct ReportScratch {
    directory: Arc<Directory>,
}

impl ReportScratch {
    pub fn open(path: &Path) -> Result<Self, ProjectError> {
        Ok(Self {
            directory: Directory::open(path, false)?,
        })
    }

    pub fn path(&self) -> &Path {
        self.directory.path()
    }

    pub fn publish(&self, name: &str, bytes: &[u8]) -> Result<PathBuf, ProjectError> {
        self.directory.publish(OsStr::new(name), bytes)?;
        Ok(self.path().join(name))
    }

    pub fn read(&self, name: &str, maximum: u64) -> Result<Vec<u8>, ProjectError> {
        self.directory.read_bounded(OsStr::new(name), maximum)
    }

    #[cfg(windows)]
    pub fn discard_generated(&self, name: &str) -> Result<(), ProjectError> {
        self.directory.discard_generated(OsStr::new(name))
    }

    pub fn pin_read_only(&self, name: &str) -> Result<File, ProjectError> {
        self.directory.open_file(OsStr::new(name))
    }
}
