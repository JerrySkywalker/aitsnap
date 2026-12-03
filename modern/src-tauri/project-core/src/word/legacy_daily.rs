// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::legacy::{LegacyOriginalBatchDate, valid_legacy_report_name};

/// An exact legacy target shown to the operator. The host must make a new
/// plan after consent, then queue against the same file and directory identity.
#[derive(Debug, PartialEq, Eq)]
pub struct LegacyDailyPlan {
    day: String,
    asset_id: String,
    asset_sha256: String,
    path: PathBuf,
    mode: ReportMode,
    binding: ReportBinding,
    original_sha256: Option<String>,
}

impl LegacyDailyPlan {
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

impl ReportQueue {
    pub fn plan_legacy_daily(
        &self,
        asset_id: &str,
        selected_manifest: &Path,
        expected: &LegacyOriginalBatchDate,
        day: &str,
        suggested: &str,
    ) -> Result<LegacyDailyPlan, ProjectError> {
        check_daily_date(day)?;
        if !valid_legacy_report_name(suggested, day) || suggested.split('-').count() != 3 {
            return Err(ProjectError::Invalid("invalid first legacy report name"));
        }
        let (root, archived_basename) = self.workspace.selected_legacy_capture_root(
            asset_id,
            selected_manifest,
            expected,
            day,
        )?;
        let root_identity = root.local_identity()?;
        let _guard = self.lock()?;
        let journal =
            self.daily_target_unlocked(&self.list_unlocked()?, day, Some(root_identity), None)?;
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
            (first_available(&root, suggested)?, ReportMode::Create)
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
        Ok(LegacyDailyPlan {
            day: day.to_owned(),
            asset_id: asset_id.to_owned(),
            asset_sha256: expected.asset_sha256.clone(),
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
        if !matches!(items, [ReportInput::Original { asset_id, .. }] if *asset_id == target.asset_id)
        {
            return Err(ProjectError::Conflict(
                "approved daily report original changed",
            ));
        }
        self.enqueue_selected(
            items,
            &target.path,
            target.mode,
            layout,
            heading,
            Some(DailyChoice {
                date: DailyReportDate {
                    day: &target.day,
                    original_sha256: Some(&target.asset_sha256),
                },
                capture_root: Some(target.binding.directory),
                approved_target: Some((&target.binding, target.original_sha256.as_deref())),
            }),
        )
    }
}

fn first_available(root: &storage::Directory, suggested: &str) -> Result<PathBuf, ProjectError> {
    let stem = suggested
        .strip_suffix(".docx")
        .ok_or(ProjectError::Invalid("invalid legacy report filename"))?;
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
