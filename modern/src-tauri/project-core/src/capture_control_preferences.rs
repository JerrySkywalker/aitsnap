// SPDX-License-Identifier: Apache-2.0

use crate::{ProjectError, Workspace, storage::Directory};
use serde::{Serialize, de::DeserializeOwned};
use std::{ffi::OsStr, io};

const DIRECTORY: &str = "capture-control-preferences";
const MAX_PREFERENCES_BYTES: u64 = 8192;
const MAX_REVISIONS: usize = 4096;

impl Workspace {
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
        let value = directory.read_json(revision_name(revision), MAX_PREFERENCES_BYTES)?;
        Ok(Some((revision, value)))
    }

    /// Publish only if the caller still has the latest revision. Interrupted writes
    /// and competing writers leave the last complete immutable record available.
    pub fn save_capture_control_preferences<T: Serialize>(
        &self,
        expected_revision: u64,
        value: &T,
    ) -> Result<u64, ProjectError> {
        let bytes = serde_json::to_vec(value)
            .map_err(|_| ProjectError::Invalid("capture control preferences cannot be encoded"))?;
        if bytes.len() as u64 > MAX_PREFERENCES_BYTES {
            return Err(ProjectError::Invalid(
                "capture control preferences are too large",
            ));
        }
        let directory = self.root.child(OsStr::new(DIRECTORY), true)?;
        let (current, record_count) = latest_revision(&directory)?;
        if expected_revision != current {
            return Err(ProjectError::Conflict(
                "capture control preferences changed in another window",
            ));
        }
        if record_count >= MAX_REVISIONS {
            return Err(ProjectError::Conflict(
                "capture control preference revision limit reached",
            ));
        }
        let revision = current.checked_add(1).ok_or(ProjectError::Conflict(
            "capture control preference revision limit reached",
        ))?;
        directory.publish(OsStr::new(&revision_name(revision)), &bytes)?;
        Ok(revision)
    }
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
