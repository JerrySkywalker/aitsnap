// SPDX-License-Identifier: Apache-2.0

use crate::{
    CaptureProfile, ProjectError, Workspace, capture_profiles, is_id, new_id, storage, timestamp,
};
use serde::{Deserialize, Serialize};
use std::{ffi::OsStr, io, sync::Arc};

const DIRECTORY: &str = "capture-batches";
const MAX_FILES: usize = 4_000;
const RECORD_BYTES: u64 = 96 * 1024;
const HISTORY_LIMIT: usize = 20;
const SCHEMA_VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaptureBatchRoute {
    Save,
    Copy,
    SaveAndCopy,
}

impl CaptureBatchRoute {
    pub fn saves(self) -> bool {
        matches!(self, Self::Save | Self::SaveAndCopy)
    }

    pub fn copies(self) -> bool {
        matches!(self, Self::Copy | Self::SaveAndCopy)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    schema_version: u8,
    id: String,
    requested_at_unix_ms: u64,
    selected: CaptureProfile,
    route: CaptureBatchRoute,
    copy_region: Option<usize>,
    context_sha256: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureBatchFrame {
    pub rgba_sha256: String,
    pub asset_id: Option<String>,
    pub copied: bool,
}

impl CaptureBatchFrame {
    pub fn captured(rgba: &[u8]) -> Self {
        Self {
            rgba_sha256: storage::sha256(rgba),
            asset_id: None,
            copied: false,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Outcome {
    Captured {
        capture_duration_ms: u64,
        frames: Vec<CaptureBatchFrame>,
    },
    Failed,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Completion {
    schema_version: u8,
    id: String,
    outcome: Outcome,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureBatchSummary {
    pub id: String,
    pub requested_at_unix_ms: u64,
    pub route: CaptureBatchRoute,
    pub region_count: usize,
    pub status: &'static str,
    pub saved: usize,
    pub copied: bool,
}

pub struct CaptureBatchReceipt {
    directory: Arc<storage::Directory>,
    intent: Intent,
}

fn validate_intent(intent: &Intent) -> Result<(), ProjectError> {
    capture_profiles::validate(&intent.selected)?;
    if intent.schema_version != SCHEMA_VERSION
        || !is_id(&intent.id)
        || !is_id(&intent.context_sha256)
        || intent.selected.regions.len() > 16
        || intent.selected.regions.iter().any(|region| !region.enabled)
        || intent.route.copies() != intent.copy_region.is_some()
        || intent
            .copy_region
            .is_some_and(|index| index >= intent.selected.regions.len())
    {
        return Err(ProjectError::Invalid("invalid capture batch intent"));
    }
    Ok(())
}

fn validate_outcome(intent: &Intent, outcome: &Outcome) -> Result<(), ProjectError> {
    if let Outcome::Captured { frames, .. } = outcome
        && (frames.len() != intent.selected.regions.len()
            || frames.iter().enumerate().any(|(index, frame)| {
                !is_id(&frame.rgba_sha256)
                    || frame
                        .asset_id
                        .as_deref()
                        .is_some_and(|id| !is_id(id) || !intent.route.saves())
                    || (frame.copied && intent.copy_region != Some(index))
            }))
    {
        return Err(ProjectError::Invalid("invalid capture batch outcome"));
    }
    Ok(())
}

impl CaptureBatchReceipt {
    pub fn id(&self) -> &str {
        &self.intent.id
    }

    fn record(self, outcome: Outcome) -> Result<(), ProjectError> {
        validate_outcome(&self.intent, &outcome)?;
        self.directory.publish_json(
            format!("{}-complete.json", self.intent.id),
            &Completion {
                schema_version: SCHEMA_VERSION,
                id: self.intent.id,
                outcome,
            },
        )
    }

    pub fn complete(
        self,
        capture_duration_ms: u64,
        frames: Vec<CaptureBatchFrame>,
    ) -> Result<(), ProjectError> {
        self.record(Outcome::Captured {
            capture_duration_ms,
            frames,
        })
    }

    pub fn fail(self) -> Result<(), ProjectError> {
        self.record(Outcome::Failed)
    }
}

impl Workspace {
    /// Record the confirmed plan before capture or publication. A copy-only
    /// plan records geometry and digests without writing an image.
    pub fn begin_capture_batch(
        &self,
        selected: CaptureProfile,
        route: CaptureBatchRoute,
        copy_region: Option<usize>,
        context: &str,
    ) -> Result<CaptureBatchReceipt, ProjectError> {
        super::check_context(context)?;
        let requested_at_unix_ms = timestamp()?;
        let id = new_id("modern-capture-batch", requested_at_unix_ms);
        let intent = Intent {
            schema_version: SCHEMA_VERSION,
            id,
            requested_at_unix_ms,
            selected,
            route,
            copy_region,
            context_sha256: storage::sha256(context.as_bytes()),
        };
        validate_intent(&intent)?;
        let directory = self.root.child(OsStr::new(DIRECTORY), true)?;
        let lease = directory.lock_file(OsStr::new("history.lock"))?;
        lease
            .try_lock()
            .map_err(|_| ProjectError::Conflict("capture batch history is busy"))?;
        if directory.names(MAX_FILES)?.len() >= MAX_FILES - 2 {
            return Err(ProjectError::Invalid("capture batch history limit reached"));
        }
        directory.publish_json(format!("{}-intent.json", intent.id), &intent)?;
        Ok(CaptureBatchReceipt { directory, intent })
    }

    pub fn recent_capture_batches(&self) -> Result<Vec<CaptureBatchSummary>, ProjectError> {
        let directory = match self.root.child(OsStr::new(DIRECTORY), false) {
            Ok(directory) => directory,
            Err(ProjectError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error),
        };
        let mut intents = Vec::new();
        for name in directory.names(MAX_FILES)? {
            let Some(id) = name
                .to_str()
                .and_then(|name| name.strip_suffix("-intent.json"))
                .filter(|id| is_id(id))
            else {
                continue;
            };
            let intent: Intent = directory.read_json(format!("{id}-intent.json"), RECORD_BYTES)?;
            if intent.id != id {
                return Err(ProjectError::Integrity("invalid capture batch identity"));
            }
            validate_intent(&intent)?;
            intents.push(intent);
        }
        intents.sort_unstable_by(|a, b| {
            b.requested_at_unix_ms
                .cmp(&a.requested_at_unix_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        intents.truncate(HISTORY_LIMIT);
        intents
            .into_iter()
            .map(|intent| {
                let result = directory
                    .read_json::<Completion>(format!("{}-complete.json", intent.id), RECORD_BYTES);
                let (status, saved, copied) = match result {
                    Ok(result) => {
                        if result.schema_version != SCHEMA_VERSION || result.id != intent.id {
                            return Err(ProjectError::Integrity(
                                "invalid capture batch outcome identity",
                            ));
                        }
                        validate_outcome(&intent, &result.outcome)?;
                        match result.outcome {
                            Outcome::Captured { frames, .. } => (
                                "captured",
                                frames
                                    .iter()
                                    .filter(|frame| frame.asset_id.is_some())
                                    .count(),
                                frames.iter().any(|frame| frame.copied),
                            ),
                            Outcome::Failed => ("failed", 0, false),
                        }
                    }
                    Err(ProjectError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                        ("interrupted", 0, false)
                    }
                    Err(error) => return Err(error),
                };
                Ok(CaptureBatchSummary {
                    id: intent.id,
                    requested_at_unix_ms: intent.requested_at_unix_ms,
                    route: intent.route,
                    region_count: intent.selected.regions.len(),
                    status,
                    saved,
                    copied,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CaptureRegion;
    use aitsnap_capture_core::{Display, Rect};

    fn selected() -> CaptureProfile {
        let rect = Rect {
            x: -5,
            y: 0,
            width: 1,
            height: 1,
        };
        CaptureProfile {
            regions: vec![CaptureRegion {
                name: "fixture".into(),
                enabled: true,
                rect,
            }],
            displays: vec![Display {
                id: "fixture-display".into(),
                bounds: rect,
                dpi_x: Some(96),
                dpi_y: Some(96),
                primary: true,
            }],
        }
    }

    #[test]
    fn stable_receipts_distinguish_completed_copy_failed_and_interrupted_batches() {
        let root = tempfile::tempdir().unwrap();
        let work = Workspace::open(root.path()).unwrap();
        assert!(work.recent_capture_batches().unwrap().is_empty());
        let pending = work
            .begin_capture_batch(selected(), CaptureBatchRoute::Save, None, "private fixture")
            .unwrap();
        let pending_id = pending.id().to_owned();
        drop(pending);
        let failed = work
            .begin_capture_batch(selected(), CaptureBatchRoute::Save, None, "")
            .unwrap();
        let failed_id = failed.id().to_owned();
        failed.fail().unwrap();
        let copied = work
            .begin_capture_batch(selected(), CaptureBatchRoute::Copy, Some(0), "")
            .unwrap();
        let copied_id = copied.id().to_owned();
        let mut frame = CaptureBatchFrame::captured(&[1, 2, 3, 255]);
        frame.copied = true;
        copied.complete(123, vec![frame]).unwrap();
        assert!(work.list_assets().unwrap().is_empty());
        drop(work);

        let reopened = Workspace::open(root.path()).unwrap();
        let records = reopened.recent_capture_batches().unwrap();
        assert_eq!(records.len(), 3);
        let completed = records.iter().find(|entry| entry.id == copied_id).unwrap();
        assert_eq!(completed.status, "captured");
        assert_eq!(completed.saved, 0);
        assert!(completed.copied);
        assert_eq!(
            records
                .iter()
                .find(|entry| entry.id == failed_id)
                .unwrap()
                .status,
            "failed"
        );
        assert_eq!(
            records
                .iter()
                .find(|entry| entry.id == pending_id)
                .unwrap()
                .status,
            "interrupted"
        );
        let intent = std::fs::read_to_string(
            root.path()
                .join(DIRECTORY)
                .join(format!("{pending_id}-intent.json")),
        )
        .unwrap();
        assert!(!intent.contains("private fixture"));
    }

    #[test]
    fn copy_authorization_cannot_be_recorded_for_a_different_region() {
        let root = tempfile::tempdir().unwrap();
        let work = Workspace::open(root.path()).unwrap();
        assert!(
            work.begin_capture_batch(selected(), CaptureBatchRoute::Copy, Some(1), "")
                .is_err()
        );
        let receipt = work
            .begin_capture_batch(selected(), CaptureBatchRoute::Save, None, "")
            .unwrap();
        let mut frame = CaptureBatchFrame::captured(&[1, 2, 3, 255]);
        frame.copied = true;
        assert!(receipt.complete(5, vec![frame]).is_err());
        assert_eq!(
            work.recent_capture_batches().unwrap()[0].status,
            "interrupted"
        );
    }
}
