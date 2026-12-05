// SPDX-License-Identifier: Apache-2.0

use crate::{ProjectError, Workspace, storage::Directory};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read},
};

const DIRECTORY: &str = "capture-control-preferences";
const MAX_PREFERENCES_BYTES: u64 = 8192;
const MAX_REVISIONS: usize = 4096;

/// The source revision and original read handle kept across confirmation.
/// On Windows the handle denies writes and deletion until the review ends.
pub struct CaptureControlPreferenceSnapshot {
    revision: u64,
    bytes: Vec<u8>,
    _record: File,
}

impl Workspace {
    pub fn snapshot_capture_control_preferences<T: DeserializeOwned>(
        &self,
        expected_revision: u64,
    ) -> Result<(CaptureControlPreferenceSnapshot, T), ProjectError> {
        let directory = self.root.child(OsStr::new(DIRECTORY), false)?;
        if expected_revision == 0 || latest_revision(&directory)?.0 != expected_revision {
            return Err(changed_preferences());
        }
        let (record, bytes) = read_pinned_preferences(&directory, expected_revision)?;
        let value = serde_json::from_slice(&bytes).map_err(|_| {
            ProjectError::Integrity("workspace record is not valid for this format")
        })?;
        Ok((
            CaptureControlPreferenceSnapshot {
                revision: expected_revision,
                bytes,
                _record: record,
            },
            value,
        ))
    }

    pub fn save_capture_control_preferences_checked<T: Serialize>(
        &self,
        expected: &CaptureControlPreferenceSnapshot,
        value: &T,
    ) -> Result<u64, ProjectError> {
        self.save_preferences(expected.revision, Some(expected), value)
    }
    /// Load the newest immutable preference record through the pinned workspace.
    pub fn load_capture_control_preferences<T: DeserializeOwned>(
        &self,
    ) -> Result<Option<(u64, T)>, ProjectError> {
        let directory = match self.root.child(OsStr::new(DIRECTORY), false) {
            Ok(directory) => directory,
            Err(ProjectError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let (revision, _) = latest_revision(&directory)?;
        if revision == 0 {
            return Ok(None);
        }
        let value = read_published_preferences(&directory, revision)?;
        Ok(Some((revision, value)))
    }

    /// Publish only if the caller still has the latest revision. Interrupted writes
    /// and competing writers leave the last complete immutable record available.
    pub fn save_capture_control_preferences<T: Serialize>(
        &self,
        expected_revision: u64,
        value: &T,
    ) -> Result<u64, ProjectError> {
        self.save_preferences(expected_revision, None, value)
    }

    fn save_preferences<T: Serialize>(
        &self,
        expected_revision: u64,
        snapshot: Option<&CaptureControlPreferenceSnapshot>,
        value: &T,
    ) -> Result<u64, ProjectError> {
        let bytes = serde_json::to_vec(value)
            .map_err(|_| ProjectError::Invalid("capture control preferences cannot be encoded"))?;
        if bytes.len() as u64 > MAX_PREFERENCES_BYTES {
            return Err(ProjectError::Invalid(
                "capture control preferences are too large",
            ));
        }
        let directory = self.root.child(OsStr::new(DIRECTORY), snapshot.is_none())?;
        let (current, record_count) = latest_revision(&directory)?;
        if expected_revision != current {
            return Err(changed_preferences());
        }
        let verified_record = if let Some(snapshot) = snapshot {
            let (file, current_bytes) = read_pinned_preferences(&directory, current)?;
            if snapshot.bytes != current_bytes {
                return Err(changed_preferences());
            }
            #[cfg(windows)]
            if crate::storage::local_file_identity(&snapshot._record)?
                != crate::storage::local_file_identity(&file)?
            {
                return Err(changed_preferences());
            }
            // Both the original and the checked name stay pinned across the
            // no-clobber publication of the successor.
            Some(file)
        } else {
            None
        };
        if record_count >= MAX_REVISIONS {
            return Err(ProjectError::Conflict(
                "capture control preference revision limit reached",
            ));
        }
        let revision = current.checked_add(1).ok_or(ProjectError::Conflict(
            "capture control preference revision limit reached",
        ))?;
        directory.publish(OsStr::new(&revision_name(revision)), &bytes)?;
        drop(verified_record);
        Ok(revision)
    }
}

fn changed_preferences() -> ProjectError {
    ProjectError::Conflict("capture control preferences changed since they were reviewed")
}

fn read_pinned_preferences(
    directory: &Directory,
    revision: u64,
) -> Result<(File, Vec<u8>), ProjectError> {
    let name = revision_name(revision);
    read_after_publication(
        || {
            let mut file = directory.open_file(OsStr::new(&name))?;
            let mut bytes = Vec::new();
            (&mut file)
                .take(MAX_PREFERENCES_BYTES + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_PREFERENCES_BYTES {
                return Err(ProjectError::Invalid(
                    "capture control preferences are too large",
                ));
            }
            Ok((file, bytes))
        },
        std::thread::sleep,
    )
}

fn read_published_preferences<T: DeserializeOwned>(
    directory: &Directory,
    revision: u64,
) -> Result<T, ProjectError> {
    let name = revision_name(revision);
    read_after_publication(
        || directory.read_json(&name, MAX_PREFERENCES_BYTES),
        std::thread::sleep,
    )
}

fn read_after_publication<T>(
    mut read: impl FnMut() -> Result<T, ProjectError>,
    mut wait: impl FnMut(std::time::Duration),
) -> Result<T, ProjectError> {
    // The immutable name can become visible before the writer drops its
    // exclusive staging handle. Retry only that exact Windows file-open error.
    for delay_ms in [10, 20, 40] {
        let result = read();
        if !result.as_ref().is_err_and(transient_publication_sharing) {
            return result;
        }
        wait(std::time::Duration::from_millis(delay_ms));
    }
    read()
}

fn transient_publication_sharing(error: &ProjectError) -> bool {
    #[cfg(windows)]
    if let ProjectError::Io(error) = error {
        use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;
        return error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32);
    }
    let _ = error;
    false
}

fn revision_name(revision: u64) -> String {
    format!("preferences-{revision:020}.json")
}

fn latest_revision(directory: &Directory) -> Result<(u64, usize), ProjectError> {
    let mut revision = 0;
    let mut record_count = 0;
    // The extra entry permits a concurrent unpublished stage.
    for name in directory.names(MAX_REVISIONS + 1)? {
        let Some(sequence) = name
            .to_str()
            .and_then(|name| name.strip_prefix("preferences-"))
            .and_then(|name| name.strip_suffix(".json"))
            .filter(|name| name.len() == 20 && name.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|name| name.parse::<u64>().ok())
            .filter(|sequence| *sequence != 0)
        else {
            continue;
        };
        revision = revision.max(sequence);
        record_count += 1;
    }
    Ok((revision, record_count))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn reopens_the_latest_preferences_and_preserves_existing_workspace_data() {
        let folder = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(folder.path()).unwrap();
        assert_eq!(
            workspace
                .load_capture_control_preferences::<Value>()
                .unwrap(),
            None
        );
        let legacy_settings = folder.path().join("settings.json");
        std::fs::write(&legacy_settings, br#"{"startInTray":true}"#).unwrap();

        let old = json!({"schemaVersion":1,"startInTray":true});
        let first = workspace.save_capture_control_preferences(0, &old).unwrap();
        let current = json!({"schemaVersion":1,"startInTray":false,"minimizeToTray":true});
        let second = workspace
            .save_capture_control_preferences(first, &current)
            .unwrap();

        let reopened = Workspace::open(folder.path()).unwrap();
        assert_eq!(
            reopened
                .load_capture_control_preferences::<Value>()
                .unwrap(),
            Some((second, current))
        );
        assert_eq!(
            std::fs::read(legacy_settings).unwrap(),
            br#"{"startInTray":true}"#
        );
        let directory = workspace.root.child(OsStr::new(DIRECTORY), false).unwrap();
        assert_eq!(
            directory
                .read_json::<Value>(revision_name(first), MAX_PREFERENCES_BYTES)
                .unwrap(),
            old
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn confirmed_snapshot_rejects_same_revision_edit_or_deletion_without_publishing() {
        for removal in [false, true] {
            let folder = tempfile::tempdir().unwrap();
            let workspace = Workspace::open(folder.path()).unwrap();
            let reviewed = json!({"startInTray":true,"legacySources":{"startup":"archive-a"}});
            let restore = json!({"startInTray":false});
            let revision = workspace
                .save_capture_control_preferences(0, &reviewed)
                .unwrap();
            let (snapshot, stored) = workspace
                .snapshot_capture_control_preferences::<Value>(revision)
                .unwrap();
            assert_eq!(stored, reviewed);
            let directory = folder.path().join(DIRECTORY);
            let source = directory.join(revision_name(revision));
            let modified = br#"{"startInTray":true,"legacySources":{"startup":"archive-b"}}"#;
            if removal {
                std::fs::remove_file(&source).unwrap();
            } else {
                std::fs::write(&source, modified).unwrap();
            }

            assert!(matches!(
                workspace.save_capture_control_preferences_checked(&snapshot, &restore),
                Err(ProjectError::Conflict(_))
            ));
            assert!(!directory.join(revision_name(revision + 1)).exists());
            if removal {
                assert!(!source.exists());
            } else {
                assert_eq!(std::fs::read(&source).unwrap(), modified);
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn reviewed_handle_denies_write_delete_and_replacement_until_decline_releases_it() {
        use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;

        let folder = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(folder.path()).unwrap();
        let original = json!({"startInTray":true});
        let revision = workspace
            .save_capture_control_preferences(0, &original)
            .unwrap();
        let (pending_confirmation, actual) = workspace
            .snapshot_capture_control_preferences::<Value>(revision)
            .unwrap();
        assert_eq!(actual, original);

        let directory = folder.path().join(DIRECTORY);
        let source = directory.join(revision_name(revision));
        let displaced = directory.join("held-existing-record.json");
        let replacement = directory.join("replacement-record.json");
        let original_bytes = std::fs::read(&source).unwrap();
        std::fs::write(&replacement, &original_bytes).unwrap();
        let write_error = std::fs::OpenOptions::new()
            .write(true)
            .open(&source)
            .unwrap_err();
        assert_eq!(
            write_error.raw_os_error(),
            Some(ERROR_SHARING_VIOLATION as i32)
        );
        assert!(std::fs::remove_file(&source).is_err());
        assert!(std::fs::rename(&source, &displaced).is_err());
        assert!(std::fs::rename(&replacement, &source).is_err());
        assert_eq!(std::fs::read(&source).unwrap(), original_bytes);
        assert_eq!(std::fs::read(&replacement).unwrap(), original_bytes);

        // The native No path returns without save and drops this exact object.
        drop(pending_confirmation);
        assert!(!directory.join(revision_name(revision + 1)).exists());
        assert_eq!(
            workspace
                .load_capture_control_preferences::<Value>()
                .unwrap(),
            Some((revision, original))
        );
        drop(
            std::fs::OpenOptions::new()
                .write(true)
                .open(&source)
                .unwrap(),
        );
        std::fs::rename(&source, &displaced).unwrap();
        std::fs::rename(&displaced, &source).unwrap();
    }

    #[test]
    fn pending_confirmation_rejects_a_competing_new_revision() {
        let folder = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(folder.path()).unwrap();
        let prior = json!({"previewFps":5});
        let newer = json!({"previewFps":1});
        let rollback = json!({"previewFps":2});
        let revision = workspace
            .save_capture_control_preferences(0, &prior)
            .unwrap();
        let (pending_confirmation, _) = workspace
            .snapshot_capture_control_preferences::<Value>(revision)
            .unwrap();
        let competing = Workspace::open(folder.path()).unwrap();
        let second = competing
            .save_capture_control_preferences(revision, &newer)
            .unwrap();
        assert!(matches!(
            workspace.save_capture_control_preferences_checked(&pending_confirmation, &rollback),
            Err(ProjectError::Conflict(_))
        ));
        assert_eq!(
            competing
                .load_capture_control_preferences::<Value>()
                .unwrap(),
            Some((second, newer))
        );
        assert!(
            !folder
                .path()
                .join(DIRECTORY)
                .join(revision_name(second + 1))
                .exists()
        );
    }

    #[test]
    fn confirmed_snapshot_publishes_only_once_and_reopens_exact_restored_values() {
        let folder = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(folder.path()).unwrap();
        let reviewed = json!({"startInTray":true,"legacySources":{"startup":"archive-b"}});
        let restored = json!({"startInTray":true,"legacySources":{"startup":"archive-a"}});
        let revision = workspace
            .save_capture_control_preferences(0, &reviewed)
            .unwrap();
        let source = folder.path().join(DIRECTORY).join(revision_name(revision));
        let original = std::fs::read(&source).unwrap();
        let (snapshot, _) = workspace
            .snapshot_capture_control_preferences::<Value>(revision)
            .unwrap();

        let committed = workspace
            .save_capture_control_preferences_checked(&snapshot, &restored)
            .unwrap();
        assert_eq!(committed, revision + 1);
        assert!(matches!(
            workspace.save_capture_control_preferences_checked(&snapshot, &reviewed),
            Err(ProjectError::Conflict(_))
        ));
        assert_eq!(std::fs::read(&source).unwrap(), original);
        let reopened = Workspace::open(folder.path()).unwrap();
        assert_eq!(
            reopened
                .load_capture_control_preferences::<Value>()
                .unwrap(),
            Some((committed, restored))
        );
    }

    #[test]
    fn rejects_stale_oversized_and_uncommitted_preferences() {
        let folder = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(folder.path()).unwrap();
        let value = json!({"schemaVersion":1});
        let revision = workspace
            .save_capture_control_preferences(0, &value)
            .unwrap();
        assert!(matches!(
            workspace.save_capture_control_preferences(0, &value),
            Err(ProjectError::Conflict(_))
        ));
        assert!(matches!(
            workspace.save_capture_control_preferences(revision, &"x".repeat(8193)),
            Err(ProjectError::Invalid(_))
        ));
        std::fs::write(
            folder.path().join(DIRECTORY).join(".aitsnap-stage-fixture"),
            b"incomplete",
        )
        .unwrap();
        assert_eq!(
            workspace
                .load_capture_control_preferences::<Value>()
                .unwrap(),
            Some((revision, value))
        );
    }

    #[cfg(windows)]
    #[test]
    fn retries_renamed_record_while_its_exclusive_publish_handle_is_live() {
        let folder = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(folder.path()).unwrap();
        workspace
            .save_capture_control_preferences(0, &json!("prior"))
            .unwrap();
        let directory = workspace.root.child(OsStr::new(DIRECTORY), false).unwrap();
        let newest = revision_name(2);
        let mut writer = Some(
            directory
                .publish_tracked(OsStr::new(&newest), br#""latest""#)
                .unwrap(),
        );
        assert_eq!(latest_revision(&directory).unwrap().0, 2);
        let mut waits = Vec::new();
        let loaded: Value = read_after_publication(
            || directory.read_json(&newest, MAX_PREFERENCES_BYTES),
            |delay| {
                waits.push(delay);
                drop(writer.take());
            },
        )
        .unwrap();
        assert_eq!(loaded, json!("latest"));
        assert_eq!(waits, [std::time::Duration::from_millis(10)]);
        assert_eq!(
            workspace
                .load_capture_control_preferences::<Value>()
                .unwrap(),
            Some((2, json!("latest")))
        );
    }

    #[cfg(windows)]
    #[test]
    fn persistent_sharing_is_bounded_and_all_other_errors_return_immediately() {
        use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};

        let mut calls = 0;
        let mut waited = std::time::Duration::ZERO;
        let result: Result<Value, _> = read_after_publication(
            || {
                calls += 1;
                Err(io::Error::from_raw_os_error(ERROR_SHARING_VIOLATION as i32).into())
            },
            |delay| waited += delay,
        );
        assert!(result.as_ref().is_err_and(transient_publication_sharing));
        assert_eq!(calls, 4);
        assert_eq!(waited, std::time::Duration::from_millis(70));

        for error in [
            ProjectError::Integrity("malformed JSON"),
            ProjectError::Invalid("oversized JSON"),
            io::Error::from_raw_os_error(ERROR_ACCESS_DENIED as i32).into(),
        ] {
            let mut error = Some(error);
            let result: Result<Value, _> = read_after_publication(
                || Err(error.take().expect("read ran more than once")),
                |_| panic!("permanent errors must not wait"),
            );
            assert!(result.is_err());
        }
    }

    #[test]
    fn damaged_latest_revision_is_reported_without_overwriting_it() {
        let folder = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(folder.path()).unwrap();
        let directory = workspace.root.child(OsStr::new(DIRECTORY), true).unwrap();
        let name = revision_name(1);
        directory.publish(OsStr::new(&name), b"not json").unwrap();
        assert!(matches!(
            workspace.load_capture_control_preferences::<Value>(),
            Err(ProjectError::Integrity(_))
        ));
        assert!(
            workspace
                .save_capture_control_preferences(0, &json!({}))
                .is_err()
        );
        assert_eq!(
            directory
                .read_bounded(&name, MAX_PREFERENCES_BYTES)
                .unwrap(),
            b"not json"
        );
    }
}
