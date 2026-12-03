// SPDX-License-Identifier: Apache-2.0

//! Durable report state for a caller-supplied Word worker. Nothing opens Office implicitly.

use crate::{
    Asset, MAX_PNG_BYTES, ProjectError, Scene, Workspace, check_context, is_id, new_id, storage,
    timestamp, validate_id,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs::{File, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(all(windows, feature = "legacy-import"))]
mod legacy_daily;
#[cfg(all(windows, feature = "legacy-import"))]
pub use legacy_daily::{CaptureDailyPlan, LegacyDailyPlan};

const MAX_DOCUMENT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_RECORD_BYTES: u64 = 64 * 1024;
const MAX_QUEUE_ENTRIES: usize = 10_000;
const MAX_REPORT_ITEMS: usize = 16;
const MAX_REPORT_PNG_BYTES: usize = 96 * 1024 * 1024;

#[cfg(windows)]
pub use crate::storage::report_target::{
    ReportBinding, ReportDestination, ReportPublication, ReportPublicationOutcome, ReportScratch,
};

/// Digest used for the host's staging protocol and durable output proof.
pub fn report_digest(bytes: &[u8]) -> String {
    storage::sha256(bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportLayout {
    #[default]
    Inline,
    Table,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ReportInput {
    Original { asset_id: String, caption: String },
    Composite { scene: Scene, caption: String },
}

/// Daily routing date and the original digest shown in an archived-date review, when used.
#[derive(Clone, Copy)]
pub struct DailyReportDate<'a> {
    pub day: &'a str,
    pub original_sha256: Option<&'a str>,
}

#[derive(Debug, PartialEq, Eq)]
struct DailyOriginal {
    id: String,
    sha256: String,
}

#[derive(Clone, Copy)]
struct DailyChoice<'a> {
    date: DailyReportDate<'a>,
    capture_root: Option<[u64; 3]>,
    approved_originals: Option<&'a [DailyOriginal]>,
    #[cfg(windows)]
    approved_target: Option<(&'a ReportBinding, Option<&'a str>)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportItem {
    pub asset_id: Option<String>,
    pub sha256: String,
    pub caption: String,
    pub width: u32,
    pub height: u32,
}

pub struct PreparedImage {
    pub png: Vec<u8>,
    pub caption: String,
    asset: Asset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportMode {
    Create,
    Append,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReportState {
    Queued,
    Prepared,
    Committed,
    Uncertain,
    Cancelled,
    Archived,
    RolledBack,
    NoWrite,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportJob {
    pub id: String,
    pub asset_id: String,
    pub source_sha256: String,
    pub target: PathBuf,
    pub mode: ReportMode,
    pub original_target_sha256: Option<String>,
    pub caption: String,
    pub created_at_unix_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<ReportItem>,
    #[serde(default)]
    pub layout: ReportLayout,
    #[serde(default)]
    pub heading: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_capture_root: Option<[u64; 3]>,
    #[cfg(windows)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<ReportBinding>,
}

impl ReportJob {
    pub fn fingerprint(&self) -> Result<String, ProjectError> {
        serde_json::to_vec(self)
            .map(|data| storage::sha256(&data))
            .map_err(|_| ProjectError::Integrity("Word report identity cannot be encoded"))
    }

    pub fn marker(&self) -> String {
        marker_for(&self.id)
    }

    pub fn backup_name(&self) -> Option<String> {
        (self.mode == ReportMode::Append).then(|| format!(".aitsnap-original-{}.docx", self.id))
    }

    #[cfg(windows)]
    pub fn reserve_destination(&self) -> Result<ReportDestination, ProjectError> {
        let binding = self.binding.as_ref().ok_or(ProjectError::Conflict(
            "this previous report must be queued again with file identity",
        ))?;
        ReportDestination::open(
            &self.target,
            binding,
            self.original_target_sha256.as_deref(),
            self.backup_name().as_deref().unwrap_or_default(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportCandidateProof {
    pub name: String,
    pub identity: [u64; 3],
    pub sha256: String,
}

impl ReportCandidateProof {
    pub(crate) fn valid(&self) -> bool {
        let Some((pid, serial)) = self
            .name
            .strip_prefix(".aitsnap-report-stage-")
            .and_then(|suffix| suffix.split_once('-'))
        else {
            return false;
        };
        let Ok(process) = pid.parse::<u32>() else {
            return false;
        };
        let Ok(sequence) = serial.parse::<u64>() else {
            return false;
        };
        process != 0
            && pid == process.to_string()
            && serial == sequence.to_string()
            && self.identity[1] != 0
            && is_id(&self.sha256)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WordCommit {
    pub marker: String,
    pub document_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportStatus {
    pub job: ReportJob,
    pub state: ReportState,
    pub commit: Option<WordCommit>,
    #[serde(default)]
    pub archived: bool,
}

pub struct PreparedReport<'a> {
    pub job: &'a ReportJob,
    pub asset: &'a Asset,
    pub png: &'a [u8],
    pub marker: &'a str,
    pub items: &'a [PreparedImage],
    journal: &'a storage::Directory,
    deferred_publication: bool,
}

impl PreparedReport<'_> {
    /// Record the verified candidate before the host touches the selected output name.
    /// Recovery requires these exact saved bytes as well as a Word marker readback.
    pub fn record_output(&self, document_sha256: &str) -> Result<(), ProjectError> {
        self.record_output_intent(document_sha256, None)
    }

    /// Journal the exact flushed candidate before the sole no-replace create rename.
    #[cfg(windows)]
    pub fn record_create_candidate(
        &self,
        document_sha256: &str,
        candidate: ReportCandidateProof,
    ) -> Result<(), ProjectError> {
        if self.job.mode != ReportMode::Create
            || !self.deferred_publication
            || !candidate.valid()
            || candidate.sha256 != document_sha256
        {
            return Err(ProjectError::Integrity(
                "Word create candidate does not match its publication intent",
            ));
        }
        self.record_output_intent(document_sha256, Some(candidate))
    }

    fn record_output_intent(
        &self,
        document_sha256: &str,
        publication_candidate: Option<ReportCandidateProof>,
    ) -> Result<(), ProjectError> {
        validate_id(document_sha256)?;
        let proof = WordCommit {
            marker: self.marker.into(),
            document_sha256: document_sha256.into(),
        };
        if self.deferred_publication {
            self.journal.publish_json(
                event_name(&self.job.id, ReportState::Prepared),
                &Event {
                    job_id: self.job.id.clone(),
                    state: ReportState::Prepared,
                    marker: self.marker.into(),
                    commit: None,
                    recovered: false,
                    publication_proof: Some(proof),
                    publication_candidate,
                },
            )
        } else {
            self.journal.publish_json(output_name(&self.job.id), &proof)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordPreflightFailure {
    Busy,
    Unavailable,
    UnsupportedTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordMutationFailure {
    BeforePublication(WordPreflightFailure),
    CreateCollision,
    Unverified,
}

/// An optional interactive-user, out-of-process STA worker.
///
/// Preflight must be read-only. After PREPARED, recheck the original target
/// identity, embed the verified PNG with the assigned marker, and return
/// success only after saving and reading the marker back from the document.
/// Each invocation must be bounded. Any failure after PREPARED is uncertain.
pub trait WordAdapter {
    /// A staging adapter must call record_output immediately before accessing
    /// the destination for publication. The worker only edits private copies.
    fn defers_publication(&self) -> bool {
        false
    }

    fn preflight(&mut self, job: &ReportJob) -> Result<(), WordPreflightFailure>;
    fn save_and_verify(
        &mut self,
        report: PreparedReport<'_>,
    ) -> Result<WordCommit, WordMutationFailure>;

    /// Inspect an immutable copy of the explicitly chosen document. Cannot replay a job.
    fn inspect(
        &mut self,
        _job: &ReportJob,
        _document: &[u8],
    ) -> Result<WordCommit, WordMutationFailure> {
        Err(WordMutationFailure::Unverified)
    }
}

#[derive(Debug, Clone)]
pub struct ReportQueue {
    workspace: Workspace,
    directory: Arc<storage::Directory>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Event {
    job_id: String,
    state: ReportState,
    marker: String,
    commit: Option<WordCommit>,
    #[serde(default, skip_serializing_if = "is_false")]
    recovered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    publication_proof: Option<WordCommit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    publication_candidate: Option<ReportCandidateProof>,
}

struct DailyTarget {
    first: ReportJob,
    mode: ReportMode,
    predecessor: Option<WordCommit>,
}

impl ReportQueue {
    pub(crate) fn open(workspace: Workspace) -> Result<Self, ProjectError> {
        let directory = workspace.root.child(OsStr::new("report-queue"), true)?;
        let queue = Self {
            workspace,
            directory,
        };
        queue.recover_interrupted()?;
        Ok(queue)
    }

    /// Enqueue verified originals for an explicitly selected local DOCX target.
    pub fn enqueue(
        &self,
        asset_id: &str,
        target: impl AsRef<Path>,
        mode: ReportMode,
        caption: &str,
    ) -> Result<ReportJob, ProjectError> {
        self.enqueue_items(
            &[ReportInput::Original {
                asset_id: asset_id.to_owned(),
                caption: caption.to_owned(),
            }],
            target,
            mode,
            ReportLayout::Inline,
            "",
        )
    }

    /// Queue ordered originals and rendered scene snapshots using one native target choice.
    pub fn enqueue_items(
        &self,
        input: &[ReportInput],
        target: impl AsRef<Path>,
        mode: ReportMode,
        layout: ReportLayout,
        heading: &str,
    ) -> Result<ReportJob, ProjectError> {
        self.enqueue_selected(input, target.as_ref(), mode, layout, heading, None)
    }

    /// The first explicitly chosen daily target stays bound unless a create collision is confirmed.
    pub fn enqueue_daily_items(
        &self,
        input: &[ReportInput],
        target: &Path,
        mode: ReportMode,
        layout: ReportLayout,
        heading: &str,
        date: &str,
    ) -> Result<ReportJob, ProjectError> {
        self.enqueue_daily_items_for_date(
            input,
            target,
            mode,
            layout,
            heading,
            DailyReportDate {
                day: date,
                original_sha256: None,
            },
        )
    }

    pub fn enqueue_daily_items_for_date(
        &self,
        input: &[ReportInput],
        target: &Path,
        mode: ReportMode,
        layout: ReportLayout,
        heading: &str,
        date: DailyReportDate<'_>,
    ) -> Result<ReportJob, ProjectError> {
        check_daily_date(date.day)?;
        self.enqueue_selected(
            input,
            target,
            mode,
            layout,
            heading,
            Some(DailyChoice {
                date,
                capture_root: None,
                approved_originals: None,
                #[cfg(windows)]
                approved_target: None,
            }),
        )
    }

    pub fn daily_target(&self, date: &str) -> Result<Option<(PathBuf, ReportMode)>, ProjectError> {
        check_daily_date(date)?;
        let _guard = self.lock()?;
        Ok(self
            .daily_target_unlocked(&self.list_unlocked()?, date, None, None)?
            .map(|route| (route.first.target, route.mode)))
    }

    fn daily_target_unlocked(
        &self,
        entries: &[ReportStatus],
        date: &str,
        capture_root: Option<[u64; 3]>,
        executing: Option<&str>,
    ) -> Result<Option<DailyTarget>, ProjectError> {
        let mut reports = entries.iter().filter(|status| {
            // NoWrite is only returned for a proven create collision. An older recovered
            // marker without proof is still Uncertain and must retain the target binding.
            status.job.daily_date.as_deref() == Some(date)
                && status.job.daily_capture_root == capture_root
                && !(status.job.mode == ReportMode::Create && status.state == ReportState::NoWrite)
        });
        let Some(first) = reports.next() else {
            return Ok(None);
        };
        let mut inputs = HashSet::new();
        let mut commits = Vec::new();
        for status in std::iter::once(first).chain(reports) {
            if !storage::same_local_path(&status.job.target, &first.job.target) {
                return Err(ProjectError::Integrity(
                    "daily report journal has conflicting targets",
                ));
            }
            match status.state {
                ReportState::Committed => {
                    if let Some(input) = &status.job.original_target_sha256 {
                        inputs.insert(input.as_str());
                    }
                    commits.push(status.commit.as_ref().ok_or(ProjectError::Integrity(
                        "daily report commit has no output digest",
                    ))?);
                }
                ReportState::Cancelled | ReportState::RolledBack => (),
                ReportState::Queued if executing == Some(status.job.id.as_str()) => (),
                _ => {
                    return Err(ProjectError::Conflict(
                        "settle the previous report for this date before queuing another",
                    ));
                }
            }
        }
        let mut heads = commits
            .iter()
            .copied()
            .filter(|commit| !inputs.contains(commit.document_sha256.as_str()));
        let predecessor = heads.next();
        if heads.next().is_some() || (predecessor.is_none() && !commits.is_empty()) {
            return Err(ProjectError::Integrity(
                "daily report commit history has no single head",
            ));
        }
        let mode = if predecessor.is_some() {
            ReportMode::Append
        } else {
            first.job.mode
        };
        Ok(Some(DailyTarget {
            first: first.job.clone(),
            mode,
            predecessor: predecessor.cloned(),
        }))
    }

    fn enqueue_selected(
        &self,
        input: &[ReportInput],
        target: &Path,
        mode: ReportMode,
        layout: ReportLayout,
        heading: &str,
        daily: Option<DailyChoice<'_>>,
    ) -> Result<ReportJob, ProjectError> {
        let daily_date = daily.map(|choice| choice.date.day);
        let capture_root = daily.and_then(|choice| choice.capture_root);
        let original_sha256 = daily.and_then(|choice| choice.date.original_sha256);
        if original_sha256.is_some() && !matches!(input, [ReportInput::Original { .. }]) {
            return Err(ProjectError::Invalid(
                "archived report date requires one original",
            ));
        }
        check_context(heading)?;
        if input.is_empty() || input.len() > MAX_REPORT_ITEMS {
            return Err(ProjectError::Invalid(
                "choose between 1 and 16 Word report images",
            ));
        }
        let approved_originals = daily.and_then(|choice| choice.approved_originals);
        if let Some(approved) = approved_originals
            && (input.len() != approved.len()
                || !input.iter().zip(approved).all(|(item, proof)| {
                    matches!(item, ReportInput::Original { asset_id, .. } if *asset_id == proof.id)
                }))
        {
            return Err(ProjectError::Conflict("approved daily report original order changed"));
        }

        let _guard = self.lock()?;
        let selected = storage::checked_destination(target, "docx")?;
        let route = if let Some(date) = daily_date {
            let entries = self.list_unlocked()?;
            if let Some(approved) = approved_originals
                && entries.iter().any(|entry| {
                    entry.job.daily_date.as_deref() == Some(date)
                        && entry.job.daily_capture_root == capture_root
                        && !matches!(
                            entry.state,
                            ReportState::Cancelled | ReportState::RolledBack | ReportState::NoWrite
                        )
                        && approved.iter().any(|proof| {
                            entry.job.asset_id == proof.id
                                || entry
                                    .job
                                    .items
                                    .iter()
                                    .any(|item| item.asset_id.as_ref() == Some(&proof.id))
                        })
                })
            {
                return Err(ProjectError::Conflict(
                    "an original already has a report on this route",
                ));
            }
            self.daily_target_unlocked(&entries, date, capture_root, None)?
        } else {
            None
        };
        if let Some(daily) = &route {
            if mode != daily.mode {
                return Err(ProjectError::Conflict(
                    "daily report mode differs from the journal",
                ));
            }
            selected_target(&daily.first, target, true)?;
        }
        #[cfg(windows)]
        let (binding, original_target_sha256) =
            storage::report_target::snapshot_for(&selected, mode == ReportMode::Append)?;
        #[cfg(windows)]
        if let Some((approved_binding, approved_digest)) =
            daily.and_then(|choice| choice.approved_target)
            && (binding != *approved_binding
                || original_target_sha256.as_deref() != approved_digest)
        {
            return Err(ProjectError::Conflict(
                "approved daily report target changed",
            ));
        }
        #[cfg(not(windows))]
        let original_target_sha256 = target_snapshot(&selected, mode)?;
        if let Some(daily) = &route {
            verify_daily_predecessor(daily, original_target_sha256.as_deref())?;
        }
        let created_at_unix_ms = timestamp()?;
        let id = new_id("word-report", created_at_unix_ms);
        let mut items = Vec::with_capacity(input.len());
        let mut snapshots = Vec::new();
        let mut total = 0usize;
        for (index, item) in input.iter().enumerate() {
            let (item, png) = match item {
                ReportInput::Original { asset_id, caption } => {
                    check_context(caption)?;
                    let (asset, png) = self.workspace.read_original(asset_id)?;
                    if original_sha256.is_some_and(|digest| digest != asset.sha256)
                        || approved_originals
                            .is_some_and(|proofs| proofs[index].sha256 != asset.sha256)
                    {
                        return Err(ProjectError::Conflict(
                            "approved daily report original changed",
                        ));
                    }
                    (
                        ReportItem {
                            asset_id: Some(asset.id),
                            sha256: asset.sha256,
                            caption: caption.clone(),
                            width: asset.width,
                            height: asset.height,
                        },
                        png,
                    )
                }
                ReportInput::Composite { scene, caption } => {
                    check_context(caption)?;
                    let png = self.workspace.render_png(scene)?;
                    (
                        ReportItem {
                            asset_id: None,
                            sha256: storage::sha256(&png),
                            caption: caption.clone(),
                            width: scene.width,
                            height: scene.height,
                        },
                        png,
                    )
                }
            };
            total = bounded_png_total(total, png.len())?;
            if item.asset_id.is_none() {
                snapshots.push((image_name(&id, index), png));
            }
            items.push(item);
        }
        for (name, png) in snapshots {
            self.directory.publish(OsStr::new(&name), &png)?;
        }
        let first = &items[0];
        let job = ReportJob {
            id,
            asset_id: first.asset_id.as_ref().unwrap_or(&first.sha256).clone(),
            source_sha256: first.sha256.clone(),
            target: selected.path(),
            mode,
            original_target_sha256,
            caption: first.caption.clone(),
            created_at_unix_ms,
            items,
            layout,
            heading: heading.to_owned(),
            daily_date: daily_date.map(str::to_owned),
            daily_capture_root: capture_root,
            #[cfg(windows)]
            binding: Some(binding),
        };
        self.directory.publish_json(queued_name(&job.id), &job)?;
        Ok(job)
    }

    pub fn cancel(&self, job_id: &str) -> Result<(), ProjectError> {
        let _guard = self.lock()?;
        let status = self.read_status(job_id)?;
        match status.state {
            ReportState::Queued => self.event(&status.job, ReportState::Cancelled, None, false),
            ReportState::Cancelled => Ok(()),
            _ => Err(ProjectError::Conflict(
                "only a queued Word report can be cancelled",
            )),
        }
    }

    pub fn archive(&self, job_id: &str) -> Result<(), ProjectError> {
        let _guard = self.lock()?;
        let status = self.read_status(job_id)?;
        if status.archived {
            return Ok(());
        }
        if !matches!(
            status.state,
            ReportState::Committed
                | ReportState::Cancelled
                | ReportState::RolledBack
                | ReportState::NoWrite
        ) {
            return Err(ProjectError::Conflict(
                "only settled Word reports can be archived",
            ));
        }
        self.event(&status.job, ReportState::Archived, None, false)
    }

    pub fn status(&self, job_id: &str) -> Result<ReportStatus, ProjectError> {
        let _guard = self.lock()?;
        self.read_status(job_id)
    }

    pub fn list(&self) -> Result<Vec<ReportStatus>, ProjectError> {
        let _guard = self.lock()?;
        self.list_unlocked()
    }

    /// A stopped process cannot prove what Word did after a durable PREPARED.
    /// Recover only state. Never reopen or modify the Word document.
    pub fn recover_interrupted(&self) -> Result<Vec<String>, ProjectError> {
        let _guard = self.lock()?;
        self.mark_interrupted()
    }

    /// Run one explicit job through a trusted adapter. A failed preflight leaves it queued.
    /// Ambiguity after PREPARED is persisted and the job cannot be retried.
    pub fn execute(
        &self,
        job_id: &str,
        adapter: &mut impl WordAdapter,
    ) -> Result<ReportStatus, ProjectError> {
        self.execute_inner(job_id, None, adapter)
    }

    /// Native host entry point. A saved queue record is not file-selection authority.
    pub fn execute_selected(
        &self,
        job_id: &str,
        selected: &Path,
        adapter: &mut impl WordAdapter,
    ) -> Result<ReportStatus, ProjectError> {
        self.execute_inner(job_id, Some(selected), adapter)
    }

    fn execute_inner(
        &self,
        job_id: &str,
        selection: Option<&Path>,
        adapter: &mut impl WordAdapter,
    ) -> Result<ReportStatus, ProjectError> {
        let _guard = self.lock()?;
        self.mark_interrupted()?;
        let status = self.read_status(job_id)?;
        if status.state != ReportState::Queued {
            return Err(ProjectError::Conflict(
                "only a queued Word report can start",
            ));
        }
        let job = status.job;
        if let Some(selection) = selection {
            let _chosen = selected_target(&job, selection, true)?;
        }
        let entries = self.list_unlocked()?;
        if let Some(date) = &job.daily_date
            && let Some(daily) =
                self.daily_target_unlocked(&entries, date, job.daily_capture_root, Some(job_id))?
        {
            if daily.mode != job.mode {
                return Err(ProjectError::Conflict(
                    "queued daily report mode differs from the current journal",
                ));
            }
            verify_daily_predecessor(&daily, job.original_target_sha256.as_deref())?;
        }
        for other in entries {
            if other.state == ReportState::Uncertain
                && storage::same_local_path(&other.job.target, &job.target)
            {
                return Err(ProjectError::Conflict(
                    "Word target has an unresolved report",
                ));
            }
        }
        let items = self.prepared_images(&job)?;
        let first = &items[0];
        let target = storage::checked_destination(&job.target, "docx")?;
        verify_target(&job, &target)?;
        adapter.preflight(&job).map_err(preflight_error)?;
        verify_target(&job, &target)?;
        let marker = marker_for(&job.id);
        let deferred_publication = adapter.defers_publication();
        if !deferred_publication {
            self.event(&job, ReportState::Prepared, None, false)?;
        }
        let result = adapter.save_and_verify(PreparedReport {
            job: &job,
            asset: &first.asset,
            png: &first.png,
            marker: &marker,
            items: &items,
            journal: &self.directory,
            deferred_publication,
        });
        let proof = if deferred_publication {
            let Some(event) = self.read_event(job_id, ReportState::Prepared)? else {
                return match result {
                    Err(WordMutationFailure::BeforePublication(reason)) => {
                        Err(preflight_error(reason))
                    }
                    Err(WordMutationFailure::Unverified) => Err(ProjectError::Conflict(
                        "Word did not prepare a verifiable result; report remains queued",
                    )),
                    Err(WordMutationFailure::CreateCollision) | Ok(_) => {
                        Err(ProjectError::Integrity(
                            "Word publication was reported without a durable intent",
                        ))
                    }
                };
            };
            Some(event.publication_proof.ok_or(ProjectError::Integrity(
                "Word publication intent has no candidate digest",
            ))?)
        } else {
            None
        };
        if result == Err(WordMutationFailure::CreateCollision) {
            if proof.is_none() || job.mode != ReportMode::Create {
                return Err(ProjectError::Integrity(
                    "Word reported an invalid create collision",
                ));
            }
            self.event(&job, ReportState::NoWrite, None, false)?;
            // The collision is already durable. Discard only the exact stage
            // that still matches its proof. Missing or foreign files remain alone.
            #[cfg(windows)]
            if let Some(prepared) = self.read_event(job_id, ReportState::Prepared)?
                && let Some(candidate) = prepared.publication_candidate
                && let Ok(Some(held)) =
                    storage::report_target::verified_candidate(&target, &candidate)
            {
                held.discard();
            }
            return self.read_status(job_id);
        }
        if let Ok(commit) = result
            && proof.as_ref().is_none_or(|candidate| candidate == &commit)
            && valid_commit(&job, &target, &commit, &marker)
        {
            self.event(&job, ReportState::Committed, Some(commit.clone()), false)?;
            return Ok(ReportStatus {
                job,
                state: ReportState::Committed,
                commit: Some(commit),
                archived: false,
            });
        }
        self.event(&job, ReportState::Uncertain, None, false)?;
        Ok(ReportStatus {
            job,
            state: ReportState::Uncertain,
            commit: None,
            archived: false,
        })
    }

    /// Resolve an uncertain publication by digest and read-only Word marker inspection.
    /// It never reruns insertion and an unproven result stays blocked.
    pub fn resolve(
        &self,
        job_id: &str,
        selection: &Path,
        adapter: &mut impl WordAdapter,
    ) -> Result<ReportStatus, ProjectError> {
        let _guard = self.lock()?;
        self.mark_interrupted()?;
        let status = self.read_status(job_id)?;
        if status.state != ReportState::Uncertain {
            return Err(ProjectError::Conflict(
                "only uncertain Word reports can be inspected",
            ));
        }
        let job = &status.job;
        let target = selected_target(job, selection, false)?;
        let Some(proof) = self.publication_proof(job_id)? else {
            #[cfg(windows)]
            if job.binding.is_none() {
                return Err(legacy_hold());
            }
            return Ok(status);
        };
        let marker = marker_for(job_id);
        if !valid_commit(job, &target, &proof, &marker) {
            return Ok(status);
        }
        #[cfg(windows)]
        let document = storage::report_target::inspect_candidate(&target)?;
        #[cfg(not(windows))]
        let document = target.read_bounded(MAX_DOCUMENT_BYTES)?;
        if storage::sha256(&document) != proof.document_sha256 {
            return Ok(status);
        }
        if adapter
            .inspect(job, &document)
            .is_ok_and(|seen| seen == proof)
            && valid_commit(job, &target, &proof, &marker)
        {
            self.event(job, ReportState::Committed, Some(proof.clone()), true)?;
            return Ok(ReportStatus {
                job: status.job,
                state: ReportState::Committed,
                commit: Some(proof),
                archived: false,
            });
        }
        Ok(status)
    }

    fn publication_proof(&self, job_id: &str) -> Result<Option<WordCommit>, ProjectError> {
        if let Some(proof) = self
            .read_event(job_id, ReportState::Prepared)?
            .and_then(|intent| intent.publication_proof)
        {
            return Ok(Some(proof));
        }
        match self
            .directory
            .read_json(output_name(job_id), MAX_RECORD_BYTES)
        {
            Ok(proof) => Ok(Some(proof)),
            Err(ProjectError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Restore only the exact original to an empty selected name, or settle an
    /// already-restored original. No report insertion is replayed.
    #[cfg(windows)]
    pub fn restore_original(
        &self,
        job_id: &str,
        selection: &Path,
    ) -> Result<ReportStatus, ProjectError> {
        let _guard = self.lock()?;
        self.mark_interrupted()?;
        let status = self.read_status(job_id)?;
        if status.state != ReportState::Uncertain {
            return Err(ProjectError::Conflict(
                "only an uncertain publication can be restored",
            ));
        }
        let job = &status.job;
        let selected = selected_target(job, selection, false)?;
        let binding = job.binding.as_ref().ok_or_else(legacy_hold)?;
        if job.mode == ReportMode::Create {
            return Err(ProjectError::Conflict(
                "interrupted Word creation requires saved-result readback or manual review; preserve the prepared candidate",
            ));
        }
        let proof = self.publication_proof(job_id)?;
        if let Some(proof) = &proof
            && (proof.marker != marker_for(job_id) || !is_id(&proof.document_sha256))
        {
            return Err(ProjectError::Integrity(
                "Word publication intent is invalid",
            ));
        }
        match (job.original_target_sha256.as_deref(), proof) {
            (Some(expected), Some(_)) => {
                let backup = job
                    .backup_name()
                    .ok_or(ProjectError::Integrity("Word backup identity missing"))?;
                storage::report_target::restore_append(&selected, binding, expected, &backup)?;
            }
            (Some(expected), None) => {
                // An old record without output proof can settle only if the
                // explicitly selected original is still exact and present.
                if !storage::report_target::verify_present_original(&selected, binding, expected)? {
                    return Err(legacy_hold());
                }
            }
            (None, _) => return Err(legacy_hold()),
        }
        self.event(job, ReportState::RolledBack, None, false)?;
        self.read_status(job_id)
    }

    fn prepared_images(&self, job: &ReportJob) -> Result<Vec<PreparedImage>, ProjectError> {
        if job.items.is_empty() {
            let (asset, png) = self.workspace.read_original(&job.asset_id)?;
            if asset.sha256 != job.source_sha256 {
                return Err(ProjectError::Integrity(
                    "queued original no longer matches the report",
                ));
            }
            return Ok(vec![PreparedImage {
                asset,
                png,
                caption: job.caption.clone(),
            }]);
        }
        let mut total = 0usize;
        let mut images = Vec::with_capacity(job.items.len());
        for (index, item) in job.items.iter().enumerate() {
            let (asset, png) = if let Some(asset_id) = &item.asset_id {
                self.workspace.read_original(asset_id)?
            } else {
                let png = self
                    .directory
                    .read_bounded(image_name(&job.id, index), MAX_PNG_BYTES)?;
                (
                    Asset {
                        id: item.sha256.clone(),
                        width: item.width,
                        height: item.height,
                        context: String::new(),
                        sha256: storage::sha256(&png),
                        created_at_unix_ms: job.created_at_unix_ms,
                    },
                    png,
                )
            };
            if asset.sha256 != item.sha256
                || asset.width != item.width
                || asset.height != item.height
            {
                return Err(ProjectError::Integrity(
                    "queued image no longer matches the report",
                ));
            }
            total = bounded_png_total(total, png.len())?;
            images.push(PreparedImage {
                asset,
                png,
                caption: item.caption.clone(),
            });
        }
        Ok(images)
    }

    #[cfg(windows)]
    pub fn staging_parent(&self) -> ReportScratch {
        ReportScratch::from_directory(self.directory.clone())
    }

    fn lock(&self) -> Result<File, ProjectError> {
        let lock = self.directory.lock_file(OsStr::new("queue.lock"))?;
        match lock.try_lock() {
            Ok(()) => Ok(lock),
            Err(TryLockError::WouldBlock) => {
                Err(ProjectError::Conflict("Word report queue is busy"))
            }
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    fn list_unlocked(&self) -> Result<Vec<ReportStatus>, ProjectError> {
        let mut jobs = Vec::new();
        for entry in self.directory.names(MAX_QUEUE_ENTRIES)? {
            if let Some(id) = entry
                .to_str()
                .and_then(|name| name.strip_suffix(".queued.json"))
                && is_id(id)
            {
                jobs.push(self.read_status(id)?);
            }
        }
        jobs.sort_unstable_by(|a, b| {
            a.job
                .created_at_unix_ms
                .cmp(&b.job.created_at_unix_ms)
                .then_with(|| a.job.id.cmp(&b.job.id))
        });
        Ok(jobs)
    }

    fn mark_interrupted(&self) -> Result<Vec<String>, ProjectError> {
        let mut recovered = Vec::new();
        for status in self.list_unlocked()? {
            if status.state == ReportState::Prepared {
                self.event(&status.job, ReportState::Uncertain, None, false)?;
                recovered.push(status.job.id);
            }
        }
        Ok(recovered)
    }

    fn event(
        &self,
        job: &ReportJob,
        state: ReportState,
        commit: Option<WordCommit>,
        recovered: bool,
    ) -> Result<(), ProjectError> {
        self.directory.publish_json(
            event_name(&job.id, state),
            &Event {
                job_id: job.id.clone(),
                state,
                marker: marker_for(&job.id),
                commit,
                recovered,
                publication_proof: None,
                publication_candidate: None,
            },
        )
    }

    fn read_event(&self, id: &str, state: ReportState) -> Result<Option<Event>, ProjectError> {
        let name = event_name(id, state);
        let event: Event = match self.directory.read_json(name, MAX_RECORD_BYTES) {
            Ok(event) => event,
            Err(ProjectError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        if event.job_id != id
            || event.state != state
            || event.marker != marker_for(id)
            || (state == ReportState::Committed) != event.commit.is_some()
            || event.recovered && !matches!(state, ReportState::Committed | ReportState::NoWrite)
            || event.publication_proof.is_some() && state != ReportState::Prepared
            || event
                .publication_candidate
                .as_ref()
                .is_some_and(|candidate| {
                    !candidate.valid()
                        || event
                            .publication_proof
                            .as_ref()
                            .is_none_or(|proof| proof.document_sha256 != candidate.sha256)
                })
            || event
                .publication_proof
                .as_ref()
                .into_iter()
                .chain(event.commit.as_ref())
                .any(|commit| commit.marker != event.marker || !is_id(&commit.document_sha256))
        {
            return Err(ProjectError::Integrity(
                "Word report event does not match its identity",
            ));
        }
        Ok(Some(event))
    }

    fn read_status(&self, id: &str) -> Result<ReportStatus, ProjectError> {
        validate_id(id)?;
        let job: ReportJob = self
            .directory
            .read_json(queued_name(id), MAX_RECORD_BYTES)?;
        if job.id != id
            || !is_id(&job.asset_id)
            || !is_id(&job.source_sha256)
            || !job.target.is_absolute()
            || (job.mode == ReportMode::Append) != job.original_target_sha256.is_some()
            || job
                .original_target_sha256
                .as_deref()
                .is_some_and(|digest| !is_id(digest))
        {
            return Err(ProjectError::Integrity(
                "Word report job identity is invalid",
            ));
        }
        check_context(&job.caption)?;
        check_context(&job.heading)?;
        if let Some(date) = &job.daily_date {
            check_daily_date(date)?;
        }
        #[cfg(windows)]
        if let Some(root) = job.daily_capture_root
            && (job.daily_date.is_none()
                || job.binding.as_ref().map(|binding| binding.directory) != Some(root))
        {
            return Err(ProjectError::Integrity(
                "daily report capture root binding is invalid",
            ));
        }
        if job.items.len() > MAX_REPORT_ITEMS
            || job
                .items
                .first()
                .is_some_and(|first| first.sha256 != job.source_sha256)
        {
            return Err(ProjectError::Integrity(
                "Word report item count or identity is invalid",
            ));
        }
        for item in &job.items {
            if !is_id(&item.sha256)
                || item.asset_id.as_deref().is_some_and(|id| !is_id(id))
                || item.width == 0
                || item.height == 0
                || item.width > crate::MAX_EDGE
                || item.height > crate::MAX_EDGE
                || u64::from(item.width) * u64::from(item.height) > crate::MAX_PIXELS
            {
                return Err(ProjectError::Integrity("Word report item is invalid"));
            }
            check_context(&item.caption)?;
        }
        let prepared = self.read_event(id, ReportState::Prepared)?;
        let committed = self.read_event(id, ReportState::Committed)?;
        let uncertain = self.read_event(id, ReportState::Uncertain)?;
        let cancelled = self.read_event(id, ReportState::Cancelled)?.is_some();
        let archived = self.read_event(id, ReportState::Archived)?.is_some();
        let rolled_back = self.read_event(id, ReportState::RolledBack)?.is_some();
        let no_write = self.read_event(id, ReportState::NoWrite)?;
        // Older candidates could write a recovered NoWrite after checking the
        // stage's current identity. Keep that record as evidence, without
        // using it as proof that publication did not happen.
        let previous_unproven_recovery = no_write.as_ref().is_some_and(|event| event.recovered);
        let confirmed_no_write = no_write.as_ref().filter(|event| !event.recovered);
        if no_write.is_some() && job.mode != ReportMode::Create {
            return Err(ProjectError::Integrity(
                "Word no-write collision event is inconsistent",
            ));
        }
        if prepared
            .as_ref()
            .is_some_and(|event| event.publication_candidate.is_some())
            && job.mode != ReportMode::Create
        {
            return Err(ProjectError::Integrity(
                "Word create candidate exists on a non-create report",
            ));
        }
        if let Some(event) = no_write.as_ref() {
            let intent = prepared.as_ref().ok_or(ProjectError::Integrity(
                "Word no-write event has no publication intent",
            ))?;
            if intent.publication_proof.is_none()
                || uncertain.is_some() != event.recovered
                || event.recovered && intent.publication_candidate.is_none()
                || !event.recovered && committed.is_some()
                || cancelled
                || rolled_back
            {
                return Err(ProjectError::Integrity(
                    "Word no-write collision event is inconsistent",
                ));
            }
        }
        if let Some(intent) = prepared
            .as_ref()
            .and_then(|event| event.publication_proof.as_ref())
            && committed
                .as_ref()
                .is_some_and(|event| event.commit.as_ref() != Some(intent))
        {
            return Err(ProjectError::Integrity(
                "Word commit differs from its publication intent",
            ));
        }
        let (state, commit) = match (prepared, committed, uncertain, cancelled) {
            (None, None, None, false) => (ReportState::Queued, None),
            (None, None, None, true) => (ReportState::Cancelled, None),
            (Some(_), None, _, false) if confirmed_no_write.is_some() => {
                (ReportState::NoWrite, None)
            }
            (Some(_), None, None, false) => (ReportState::Prepared, None),
            (Some(_), Some(event), None, false) if !event.recovered => {
                (ReportState::Committed, event.commit)
            }
            (Some(_), Some(event), Some(_), false) if event.recovered => {
                (ReportState::Committed, event.commit)
            }
            (Some(_), None, Some(_), false) => (ReportState::Uncertain, None),
            _ => {
                return Err(ProjectError::Integrity(
                    "Word report state transitions are inconsistent",
                ));
            }
        };
        if rolled_back && state != ReportState::Uncertain {
            return Err(ProjectError::Integrity(
                "Word restore has no uncertain publication",
            ));
        }
        let state = if rolled_back {
            ReportState::RolledBack
        } else {
            state
        };
        let archived = archived && !(previous_unproven_recovery && state == ReportState::Uncertain);
        if archived
            && !matches!(
                state,
                ReportState::Committed
                    | ReportState::Cancelled
                    | ReportState::RolledBack
                    | ReportState::NoWrite
            )
        {
            return Err(ProjectError::Integrity(
                "unsettled Word report was archived",
            ));
        }
        Ok(ReportStatus {
            job,
            state,
            commit,
            archived,
        })
    }
}

fn verify_daily_predecessor(route: &DailyTarget, input: Option<&str>) -> Result<(), ProjectError> {
    if let Some(previous) = &route.predecessor
        && input != Some(previous.document_sha256.as_str())
    {
        return Err(ProjectError::Conflict(
            "daily document does not match the last verified report",
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn legacy_hold() -> ProjectError {
    ProjectError::Conflict(
        "Word report requires manual review: historical original identity or publication proof is insufficient",
    )
}

fn check_daily_date(date: &str) -> Result<(), ProjectError> {
    let bytes = date.as_bytes();
    if bytes.len() != 10
        || bytes.iter().enumerate().any(|(index, byte)| {
            if matches!(index, 4 | 7) {
                *byte != b'-'
            } else {
                !byte.is_ascii_digit()
            }
        })
    {
        return Err(ProjectError::Invalid(
            "daily report date must be YYYY-MM-DD",
        ));
    }
    let month = (bytes[5] - b'0') * 10 + (bytes[6] - b'0');
    let day = (bytes[8] - b'0') * 10 + (bytes[9] - b'0');
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err(ProjectError::Invalid(
            "daily report date is outside the calendar",
        ));
    }
    Ok(())
}

fn is_false(value: &bool) -> bool {
    !value
}

fn selected_target(
    job: &ReportJob,
    selection: &Path,
    _require_binding: bool,
) -> Result<storage::Destination, ProjectError> {
    let selected = storage::checked_destination(selection, "docx")?;
    if !storage::same_local_path(&selected.path(), &job.target) {
        return Err(ProjectError::Conflict(
            "selection differs from the queued Word target",
        ));
    }
    #[cfg(windows)]
    {
        match job.binding.as_ref() {
            Some(binding) if !storage::report_target::same_folder(&selected, binding)? => {
                return Err(ProjectError::Conflict(
                    "selected Word folder identity changed",
                ));
            }
            None if _require_binding => {
                return Err(ProjectError::Conflict(
                    "this previous report has no verified folder identity",
                ));
            }
            _ => {}
        }
    }
    Ok(selected)
}

fn bounded_png_total(previous: usize, next: usize) -> Result<usize, ProjectError> {
    previous
        .checked_add(next)
        .filter(|total| *total <= MAX_REPORT_PNG_BYTES && next as u64 <= MAX_PNG_BYTES)
        .ok_or(ProjectError::Invalid(
            "Word report image data exceeds its size limit",
        ))
}

fn image_name(id: &str, index: usize) -> String {
    format!("{id}.item-{index}.png")
}

fn output_name(id: &str) -> String {
    format!("{id}.output.json")
}

fn queued_name(id: &str) -> String {
    event_name(id, ReportState::Queued)
}

fn event_name(id: &str, state: ReportState) -> String {
    let name = match state {
        ReportState::Queued => "queued",
        ReportState::Prepared => "prepared",
        ReportState::Committed => "committed",
        ReportState::Uncertain => "uncertain",
        ReportState::Cancelled => "cancelled",
        ReportState::Archived => "archived",
        ReportState::RolledBack => "restored",
        ReportState::NoWrite => "no-write",
    };
    format!("{id}.{name}.json")
}

fn marker_for(id: &str) -> String {
    // Word bookmarks allow up to 40 characters and require a leading letter.
    format!("AITSnap_{}", &id[..32])
}

fn preflight_error(failure: WordPreflightFailure) -> ProjectError {
    match failure {
        WordPreflightFailure::Busy => ProjectError::Conflict("Word is busy; report remains queued"),
        WordPreflightFailure::Unavailable => {
            ProjectError::Conflict("Word is unavailable; report remains queued")
        }
        WordPreflightFailure::UnsupportedTarget => {
            ProjectError::Invalid("Word target is unsupported; report remains queued")
        }
    }
}

fn target_snapshot(
    target: &storage::Destination,
    mode: ReportMode,
) -> Result<Option<String>, ProjectError> {
    match mode {
        ReportMode::Create => {
            if target.exists()? {
                return Err(ProjectError::Conflict("Word create target already exists"));
            }
            Ok(None)
        }
        ReportMode::Append => Ok(Some(storage::sha256(
            &target.read_bounded(MAX_DOCUMENT_BYTES)?,
        ))),
    }
}

fn verify_target(job: &ReportJob, target: &storage::Destination) -> Result<(), ProjectError> {
    let digest = target_snapshot(target, job.mode)?;
    if !storage::same_local_path(&target.path(), &job.target)
        || job.original_target_sha256 != digest
    {
        return Err(ProjectError::Conflict(
            "Word target changed after the report was queued",
        ));
    }
    Ok(())
}

fn valid_commit(
    job: &ReportJob,
    target: &storage::Destination,
    commit: &WordCommit,
    marker: &str,
) -> bool {
    if commit.marker != marker
        || !is_id(&commit.document_sha256)
        || job.original_target_sha256.as_ref() == Some(&commit.document_sha256)
    {
        return false;
    }
    target
        .read_bounded(MAX_DOCUMENT_BYTES)
        .is_ok_and(|bytes| storage::sha256(&bytes) == commit.document_sha256)
}
