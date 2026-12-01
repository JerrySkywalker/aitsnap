// SPDX-License-Identifier: Apache-2.0

//! Durable report state for a caller-supplied Word worker. Nothing opens Office implicitly.

use crate::{
    Asset, ProjectError, Workspace, check_context, is_id, new_id, storage, timestamp, validate_id,
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs::{File, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

const MAX_DOCUMENT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_RECORD_BYTES: u64 = 64 * 1024;
const MAX_QUEUE_ENTRIES: usize = 10_000;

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
}

pub struct PreparedReport<'a> {
    pub job: &'a ReportJob,
    pub asset: &'a Asset,
    pub png: &'a [u8],
    pub marker: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordPreflightFailure {
    Busy,
    Unavailable,
    UnsupportedTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordMutationFailure {
    Unverified,
}

/// An optional interactive-user, out-of-process STA worker.
///
/// Preflight must be read-only. After PREPARED, recheck the original target
/// identity, embed the verified PNG with the assigned marker, and return
/// success only after saving and reading the marker back from the document.
/// Each invocation must be bounded. Any failure after PREPARED is uncertain.
pub trait WordAdapter {
    fn preflight(&mut self, job: &ReportJob) -> Result<(), WordPreflightFailure>;
    fn save_and_verify(
        &mut self,
        report: PreparedReport<'_>,
    ) -> Result<WordCommit, WordMutationFailure>;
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
        check_context(caption)?;
        let _guard = self.lock()?;
        let (asset, _) = self.workspace.read_original(asset_id)?;
        let selected = storage::checked_destination(target.as_ref(), "docx")?;
        let original_target_sha256 = target_snapshot(&selected, mode)?;
        let created_at_unix_ms = timestamp()?;
        let job = ReportJob {
            id: new_id(asset_id, created_at_unix_ms),
            asset_id: asset_id.to_owned(),
            source_sha256: asset.sha256,
            target: selected.path(),
            mode,
            original_target_sha256,
            caption: caption.to_owned(),
            created_at_unix_ms,
        };
        self.directory.publish_json(queued_name(&job.id), &job)?;
        Ok(job)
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
        let _guard = self.lock()?;
        self.mark_interrupted()?;
        let status = self.read_status(job_id)?;
        if status.state != ReportState::Queued {
            return Err(ProjectError::Conflict(
                "only a queued Word report can start",
            ));
        }
        let job = status.job;
        for other in self.list_unlocked()? {
            if other.state == ReportState::Uncertain
                && storage::same_local_path(&other.job.target, &job.target)
            {
                return Err(ProjectError::Conflict(
                    "Word target has an unresolved report",
                ));
            }
        }
        let (asset, png) = self.workspace.read_original(&job.asset_id)?;
        if asset.sha256 != job.source_sha256 {
            return Err(ProjectError::Integrity(
                "queued original no longer matches the report",
            ));
        }
        let target = storage::checked_destination(&job.target, "docx")?;
        verify_target(&job, &target)?;
        adapter.preflight(&job).map_err(preflight_error)?;
        verify_target(&job, &target)?;
        let marker = marker_for(&job.id);
        self.event(&job, ReportState::Prepared, None)?;
        let result = adapter.save_and_verify(PreparedReport {
            job: &job,
            asset: &asset,
            png: &png,
            marker: &marker,
        });
        if let Ok(commit) = result
            && valid_commit(&job, &target, &commit, &marker)
        {
            self.event(&job, ReportState::Committed, Some(commit.clone()))?;
            return Ok(ReportStatus {
                job,
                state: ReportState::Committed,
                commit: Some(commit),
            });
        }
        self.event(&job, ReportState::Uncertain, None)?;
        Ok(ReportStatus {
            job,
            state: ReportState::Uncertain,
            commit: None,
        })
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
                self.event(&status.job, ReportState::Uncertain, None)?;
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
    ) -> Result<(), ProjectError> {
        self.directory.publish_json(
            event_name(&job.id, state),
            &Event {
                job_id: job.id.clone(),
                state,
                marker: marker_for(&job.id),
                commit,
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
            || event.commit.as_ref().is_some_and(|commit| {
                commit.marker != event.marker || !is_id(&commit.document_sha256)
            })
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
        let prepared = self.read_event(id, ReportState::Prepared)?;
        let committed = self.read_event(id, ReportState::Committed)?;
        let uncertain = self.read_event(id, ReportState::Uncertain)?;
        let (state, commit) = match (prepared, committed, uncertain) {
            (None, None, None) => (ReportState::Queued, None),
            (Some(_), None, None) => (ReportState::Prepared, None),
            (Some(_), Some(event), None) => (ReportState::Committed, event.commit),
            (Some(_), None, Some(_)) => (ReportState::Uncertain, None),
            _ => {
                return Err(ProjectError::Integrity(
                    "Word report state transitions are inconsistent",
                ));
            }
        };
        Ok(ReportStatus { job, state, commit })
    }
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
