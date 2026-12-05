// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::legacy::{LegacyOriginalBatchDate, valid_legacy_report_name};

/// Exact originals and target reviewed before a newly captured report is queued.
/// Neither planning nor enqueueing grants permission to start Word.
#[derive(Debug, PartialEq, Eq)]
pub struct CaptureDailyPlan {
    day: String,
    originals: Vec<DailyOriginal>,
    path: PathBuf,
    mode: ReportMode,
    binding: ReportBinding,
    original_sha256: Option<String>,
}

impl CaptureDailyPlan {
    pub fn day(&self) -> &str {
        &self.day
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn mode(&self) -> ReportMode {
        self.mode
    }
}

/// A scoped plan derived from the explicitly selected archived original.
#[derive(Debug, PartialEq, Eq)]
pub struct LegacyDailyPlan(CaptureDailyPlan);

impl LegacyDailyPlan {
    pub fn day(&self) -> &str {
        self.0.day()
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }

    pub fn mode(&self) -> ReportMode {
        self.0.mode()
    }
}

impl ReportQueue {
    pub fn plan_legacy_daily(
        &self,
        asset_id: &str,
        selected_manifest: &Path,
        expected: &LegacyOriginalBatchDate,
        day: &str,
        suggested: &str,
    ) -> Result<LegacyDailyPlan, ProjectError> {
        let (root, archived_basename) = self.workspace.selected_legacy_capture_root(
            asset_id,
            selected_manifest,
            expected,
            day,
        )?;
        self.plan_scoped_daily(
            &root,
            day,
            suggested,
            archived_basename,
            vec![DailyOriginal {
                id: asset_id.to_owned(),
                sha256: expected.asset_sha256.clone(),
            }],
        )
        .map(LegacyDailyPlan)
    }

    /// The open workspace is the capture root for new Modern originals.
    /// Archived paths never nominate targets for new captures.
    pub fn plan_capture_daily(
        &self,
        originals: &[&Asset],
        day: &str,
        suggested: &str,
    ) -> Result<CaptureDailyPlan, ProjectError> {
        if !(1..=MAX_REPORT_ITEMS).contains(&originals.len()) {
            return Err(ProjectError::Invalid(
                "choose between 1 and 16 saved capture originals",
            ));
        }
        let mut seen = HashSet::new();
        let mut approved = Vec::with_capacity(originals.len());
        for asset in originals {
            validate_id(&asset.id)?;
            validate_id(&asset.sha256)?;
            if !seen.insert(&asset.id) {
                return Err(ProjectError::Conflict(
                    "capture report repeats one original",
                ));
            }
            approved.push(DailyOriginal {
                id: asset.id.clone(),
                sha256: asset.sha256.clone(),
            });
        }
        self.plan_scoped_daily(&self.workspace.root, day, suggested, None, approved)
    }

    fn plan_scoped_daily(
        &self,
        root: &storage::Directory,
        day: &str,
        suggested: &str,
        archived_basename: Option<String>,
        originals: Vec<DailyOriginal>,
    ) -> Result<CaptureDailyPlan, ProjectError> {
        check_daily_date(day)?;
        if !valid_legacy_report_name(suggested, day) || suggested.split('-').count() != 3 {
            return Err(ProjectError::Invalid("invalid first daily report name"));
        }
        let root_identity = root.local_identity()?;
        let _guard = self.lock()?;
        let entries = self.list_unlocked()?;
        if entries.iter().any(|entry| {
            entry.job.daily_date.as_deref() == Some(day)
                && entry
                    .job
                    .daily_capture_root
                    .is_some_and(|id| id != root_identity)
                && entry
                    .job
                    .target
                    .parent()
                    .is_some_and(|parent| storage::same_local_path(parent, root.path()))
        }) {
            return Err(ProjectError::Conflict(
                "the daily capture directory was replaced",
            ));
        }
        let journal = self.daily_target_unlocked(&entries, day, Some(root_identity), None)?;
        let (path, mode) = if let Some(previous) = &journal {
            (previous.first.target.clone(), previous.mode)
        } else if let Some(basename) = archived_basename {
            if !root.exists(OsStr::new(&basename))? {
                return Err(ProjectError::Conflict(
                    "archived daily document is missing; restore it or choose a separate manual report",
                ));
            }
            (root.path().join(basename), ReportMode::Append)
        } else {
            (first_available(root, suggested)?, ReportMode::Create)
        };

        let selected = storage::checked_destination(&path, "docx")?;
        let (binding, original_sha256) =
            storage::report_target::snapshot_for(&selected, mode == ReportMode::Append)?;
        if binding.directory != root_identity {
            return Err(ProjectError::Conflict("daily report capture root changed"));
        }
        if let Some(journal) = &journal {
            verify_daily_predecessor(journal, original_sha256.as_deref())?;
        }
        Ok(CaptureDailyPlan {
            day: day.to_owned(),
            originals,
            path,
            mode,
            binding,
            original_sha256,
        })
    }

    pub fn enqueue_legacy_daily(
        &self,
        items: &[ReportInput],
        target: &LegacyDailyPlan,
        layout: ReportLayout,
        heading: &str,
    ) -> Result<ReportJob, ProjectError> {
        self.enqueue_capture_daily(items, &target.0, layout, heading)
    }

    pub fn enqueue_capture_daily(
        &self,
        items: &[ReportInput],
        target: &CaptureDailyPlan,
        layout: ReportLayout,
        heading: &str,
    ) -> Result<ReportJob, ProjectError> {
        self.enqueue_selected(
            items,
            &target.path,
            target.mode,
            layout,
            heading,
            Some(DailyChoice {
                date: DailyReportDate {
                    day: &target.day,
                    original_sha256: None,
                },
                capture_root: Some(target.binding.directory),
                approved_originals: Some(&target.originals),
                approved_target: Some((&target.binding, target.original_sha256.as_deref())),
            }),
        )
    }
}

fn first_available(root: &storage::Directory, suggested: &str) -> Result<PathBuf, ProjectError> {
    let stem = suggested
        .strip_suffix(".docx")
        .ok_or(ProjectError::Invalid("invalid daily report filename"))?;
    if !root.exists(OsStr::new(suggested))? {
        return Ok(root.path().join(suggested));
    }
    for index in 1..10_000 {
        let name = format!("{stem}-{index}.docx");
        if !root.exists(OsStr::new(&name))? {
            return Ok(root.path().join(name));
        }
    }
    Err(ProjectError::Conflict(
        "daily report filename range exhausted",
    ))
}
