// SPDX-License-Identifier: Apache-2.0

use super::{ProjectError, check_regular_metadata, redirected, validate_component};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Component, Path, PathBuf},
    sync::Arc,
};

/// Development filesystem backend. A04 Windows uses handle-relative storage.
#[derive(Debug)]
pub struct Directory(PathBuf);

impl Directory {
    pub fn open(path: &Path, allow_create: bool) -> Result<Arc<Self>, ProjectError> {
        if !path.is_absolute() {
            return Err(ProjectError::Invalid("choose an absolute local directory"));
        }
        let mut checked = PathBuf::new();
        let mut components = path.components().peekable();
        while let Some(component) = components.next() {
            match component {
                Component::RootDir => checked.push(component.as_os_str()),
                Component::Normal(name) => {
                    validate_component(name)?;
                    checked.push(name);
                }
                _ => {
                    return Err(ProjectError::Invalid(
                        "directory traversal is not supported",
                    ));
                }
            }
            let status = match fs::symlink_metadata(&checked) {
                Err(error)
                    if error.kind() == io::ErrorKind::NotFound
                        && allow_create
                        && components.peek().is_none() =>
                {
                    match fs::create_dir(&checked) {
                        Ok(()) => {}
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(error) => return Err(error.into()),
                    }
                    fs::symlink_metadata(&checked)?
                }
                other => other?,
            };
            if !status.is_dir() || redirected(&status) {
                return Err(ProjectError::Invalid(
                    "choose a real local directory without redirections",
                ));
            }
        }
        Ok(Arc::new(Self(checked)))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn child(
        self: &Arc<Self>,
        name: &OsStr,
        allow_create: bool,
    ) -> Result<Arc<Self>, ProjectError> {
        validate_component(name)?;
        Self::open(&self.0.join(name), allow_create)
    }

    pub fn open_file(&self, name: &OsStr) -> Result<File, ProjectError> {
        validate_component(name)?;
        let path = self.0.join(name);
        check_regular_metadata(&fs::symlink_metadata(&path)?)?;
        let file = File::open(path)?;
        check_regular_metadata(&file.metadata()?)?;
        Ok(file)
    }

    pub fn lock_file(&self, name: &OsStr) -> Result<File, ProjectError> {
        validate_component(name)?;
        let path = self.0.join(name);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        let file = match options.open(&path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                check_regular_metadata(&fs::symlink_metadata(&path)?)?;
                options.create_new(false).open(path)?
            }
            other => other?,
        };
        check_regular_metadata(&file.metadata()?)?;
        Ok(file)
    }

    pub fn exists(&self, name: &OsStr) -> Result<bool, ProjectError> {
        validate_component(name)?;
        match fs::symlink_metadata(self.0.join(name)) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    pub fn names(&self, maximum: usize) -> Result<Vec<OsString>, ProjectError> {
        let mut names = Vec::new();
        for entry in fs::read_dir(&self.0)? {
            if names.len() == maximum {
                return Err(ProjectError::Invalid(
                    "workspace directory contains too many entries",
                ));
            }
            names.push(entry?.file_name());
        }
        Ok(names)
    }

    pub fn publish(&self, name: &OsStr, bytes: &[u8]) -> Result<(), ProjectError> {
        validate_component(name)?;
        let mut pending = tempfile::Builder::new()
            .prefix(".aitsnap-")
            .tempfile_in(&self.0)?;
        pending.write_all(bytes)?;
        pending.as_file().sync_all()?;
        if let Err(error) = pending.persist_noclobber(self.0.join(name)) {
            if error.error.kind() == io::ErrorKind::AlreadyExists {
                return Err(ProjectError::Conflict("output already exists"));
            }
            return Err(error.error.into());
        }
        #[cfg(unix)]
        File::open(&self.0)?.sync_all()?;
        Ok(())
    }
}
