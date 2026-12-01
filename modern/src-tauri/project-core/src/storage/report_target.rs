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
    original: Option<AppendOriginal>,
}

struct AppendOriginal {
    file: File,
    backup: OsString,
}

/// A flushed candidate in the selected directory and its exclusive original
/// handle. Preparing this capability does not change the selected name.
pub struct ReportPublication {
    target: ReportDestination,
    candidate: Option<File>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportPublicationOutcome {
    Published,
    CreateCollision,
}

impl ReportPublication {
    pub fn publish(self) -> Result<(), ProjectError> {
        match self.publish_with_outcome()? {
            ReportPublicationOutcome::Published => Ok(()),
            ReportPublicationOutcome::CreateCollision => {
                Err(ProjectError::Conflict("output already exists"))
            }
        }
    }

    pub fn publish_with_outcome(mut self) -> Result<ReportPublicationOutcome, ProjectError> {
        let candidate = self.candidate.as_ref().ok_or(ProjectError::Integrity(
            "Word publication candidate is missing",
        ))?;
        let original = self
            .target
            .original
            .as_ref()
            .map(|entry| (entry.backup.as_os_str(), &entry.file));
        let outcome = self.target.selected.directory.publish_report_candidate(
            &self.target.selected.name,
            original,
            candidate,
        )?;
        if outcome == ReportPublicationOutcome::Published {
            drop(self.candidate.take());
        }
        Ok(outcome)
    }
}

impl Drop for ReportPublication {
    fn drop(&mut self) {
        if let Some(candidate) = self.candidate.take() {
            self.target
                .selected
                .directory
                .discard_report_candidate(&candidate);
        }
    }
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
        let original = match expected_sha256 {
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
                Some(AppendOriginal {
                    file: held,
                    backup: OsString::from(backup),
                })
            }
            None => {
                if binding.original.is_some() || selected.exists()? {
                    return Err(ProjectError::Conflict("Word create target already exists"));
                }
                None
            }
        };
        Ok(Self { selected, original })
    }

    pub fn original_bytes(&self) -> Result<Option<Vec<u8>>, ProjectError> {
        self.original
            .as_ref()
            .map(|entry| read(&entry.file))
            .transpose()
    }

    pub fn prepare_publication(self, bytes: &[u8]) -> Result<ReportPublication, ProjectError> {
        if bytes.is_empty() || bytes.len() as u64 > MAX_DOCUMENT_BYTES {
            return Err(ProjectError::Invalid(
                "Word output exceeds the storage limit",
            ));
        }
        let original = self.original.as_ref().map(|entry| &entry.file);
        let candidate = self
            .selected
            .directory
            .prepare_report_candidate(original, bytes)?;
        Ok(ReportPublication {
            target: self,
            candidate: Some(candidate),
        })
    }

    pub fn publish(self, bytes: &[u8]) -> Result<(), ProjectError> {
        self.prepare_publication(bytes)?.publish()
    }
}

fn read(file: &File) -> Result<Vec<u8>, ProjectError> {
    ReportScratch::read_pinned(file, MAX_DOCUMENT_BYTES)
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
pub(crate) fn restore_append(
    selected: &Destination,
    binding: &ReportBinding,
    expected: &str,
    backup: &str,
) -> Result<(), ProjectError> {
    match selected.directory.open_file(&selected.name) {
        Ok(current) => {
            if same_original(&current, binding, expected)? {
                return Ok(());
            }
            return Err(ProjectError::Conflict(
                "Word target contains a different file; nothing was replaced",
            ));
        }
        Err(ProjectError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let held = selected
        .directory
        .reserve_report_append(OsStr::new(backup))?;
    if !same_original(&held, binding, expected)? {
        return Err(ProjectError::Conflict(
            "Word backup identity or content changed",
        ));
    }
    selected
        .directory
        .restore_report_backup(&held, &selected.name)
}

pub(crate) fn verify_present_original(
    selected: &Destination,
    binding: &ReportBinding,
    expected: &str,
) -> Result<bool, ProjectError> {
    match selected.directory.open_file(&selected.name) {
        Ok(held) => same_original(&held, binding, expected),
        Err(ProjectError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn same_original(
    file: &File,
    binding: &ReportBinding,
    expected: &str,
) -> Result<bool, ProjectError> {
    use super::platform::report_destination::{identity, plain_data_stream};
    plain_data_stream(file)?;
    Ok(Some(identity(file)?) == binding.original && sha256(&read(file)?) == expected)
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

    /// Identify the exact local file held open by the caller.
    pub fn file_identity(file: &File) -> Result<[u64; 3], ProjectError> {
        super::platform::report_destination::identity(file)
    }

    /// Read the same kept-open handle that excludes write, deletion and rename.
    pub fn read_pinned(file: &File, maximum: u64) -> Result<Vec<u8>, ProjectError> {
        use std::io::{Seek, SeekFrom};
        let mut file = file;
        if file.metadata()?.len() > maximum {
            return Err(ProjectError::Invalid(
                "Word staging file exceeds its size limit",
            ));
        }
        file.seek(SeekFrom::Start(0))?;
        let mut bytes = Vec::new();
        file.take(maximum.saturating_add(1))
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > maximum {
            return Err(ProjectError::Invalid(
                "Word staging file exceeds its size limit",
            ));
        }
        Ok(bytes)
    }
}
