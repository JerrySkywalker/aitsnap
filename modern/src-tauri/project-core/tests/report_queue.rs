// SPDX-License-Identifier: Apache-2.0

use aitsnap_project_core::{
    ProjectError, Workspace,
    word::{
        PreparedReport, ReportJob, ReportMode, ReportState, WordAdapter, WordCommit,
        WordMutationFailure, WordPreflightFailure,
    },
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
};

fn sha256(bytes: &[u8]) -> String {
    let mut output = String::new();
    for byte in Sha256::digest(bytes) {
        use std::fmt::Write;
        write!(output, "{byte:02x}").unwrap();
    }
    output
}

struct SyntheticAdapter {
    events: PathBuf,
    calls: u32,
    busy: bool,
    fail_after_write: bool,
    interrupt_after_prepare: bool,
}

impl SyntheticAdapter {
    fn at(path: PathBuf) -> Self {
        Self {
            events: path,
            calls: 0,
            busy: false,
            fail_after_write: false,
            interrupt_after_prepare: false,
        }
    }
}

impl WordAdapter for SyntheticAdapter {
    fn preflight(&mut self, _: &ReportJob) -> Result<(), WordPreflightFailure> {
        if self.busy {
            return Err(WordPreflightFailure::Busy);
        }
        Ok(())
    }

    fn save_and_verify(
        &mut self,
        prepared: PreparedReport<'_>,
    ) -> Result<WordCommit, WordMutationFailure> {
        self.calls += 1;
        let event = self
            .events
            .join(format!("{}.prepared.json", prepared.job.id));
        assert!(event.is_file());
        assert_eq!(sha256(prepared.png), prepared.job.source_sha256);
        assert!(prepared.marker.starts_with("AITSnap_") && prepared.marker.len() <= 40);
        assert!(
            !self.interrupt_after_prepare,
            "synthetic interrupted worker"
        );
        let mut output = fs::OpenOptions::new();
        match prepared.job.mode {
            ReportMode::Create => {
                output.write(true).create_new(true);
            }
            ReportMode::Append => {
                output.append(true);
            }
        }
        let mut stream = output.open(&prepared.job.target).unwrap();
        // Synthetic bytes only. This mock does not generate or parse an Office document.
        writeln!(stream, "synthetic marker:{}", prepared.marker).unwrap();
        stream.sync_all().unwrap();
        drop(stream);
        if self.fail_after_write {
            return Err(WordMutationFailure::Unverified);
        }
        let readback = fs::read(&prepared.job.target).unwrap();
        assert!(String::from_utf8_lossy(&readback).contains(prepared.marker));
        Ok(WordCommit {
            marker: prepared.marker.to_owned(),
            document_sha256: sha256(&readback),
        })
    }
}

#[test]
fn preflight_is_retryable_and_verified_append_commits_once() {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let asset = workspace
        .ingest_rgba(1, 1, &[9, 8, 7, 255], "synthetic")
        .unwrap();
    let queue = workspace.report_queue().unwrap();
    let target = temporary.path().join("synthetic.docx");
    fs::write(&target, b"fixture\n").unwrap();
    let job = queue
        .enqueue(&asset.id, &target, ReportMode::Append, "caption")
        .unwrap();
    let mut adapter = SyntheticAdapter::at(temporary.path().join("report-queue"));
    adapter.busy = true;
    assert!(matches!(
        queue.execute(&job.id, &mut adapter),
        Err(ProjectError::Conflict(_))
    ));
    assert_eq!(adapter.calls, 0);
    assert_eq!(queue.status(&job.id).unwrap().state, ReportState::Queued);
    assert_eq!(fs::read(&target).unwrap(), b"fixture\n");

    adapter.busy = false;
    let execution = queue.execute(&job.id, &mut adapter).unwrap();
    assert_eq!(execution.state, ReportState::Committed);
    assert_eq!(queue.status(&job.id).unwrap().commit, execution.commit);
    let bytes = fs::read(&target).unwrap();
    assert!(queue.execute(&job.id, &mut adapter).is_err());
    assert_eq!(fs::read(&target).unwrap(), bytes);
    assert_eq!(adapter.calls, 1);
    assert!(queue.recover_interrupted().unwrap().is_empty());
}

#[test]
fn ambiguous_write_blocks_related_jobs_and_allows_independent_target() {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let asset = workspace.ingest_rgba(1, 1, &[9, 8, 7, 255], "").unwrap();
    let queue = workspace.report_queue().unwrap();
    let target = temporary.path().join("synthetic.docx");
    let first = queue
        .enqueue(&asset.id, &target, ReportMode::Create, "")
        .unwrap();
    let second = queue
        .enqueue(&asset.id, &target, ReportMode::Create, "")
        .unwrap();
    let independent = queue
        .enqueue(
            &asset.id,
            temporary.path().join("independent.docx"),
            ReportMode::Create,
            "",
        )
        .unwrap();
    let mut adapter = SyntheticAdapter::at(temporary.path().join("report-queue"));
    adapter.fail_after_write = true;
    assert_eq!(
        queue.execute(&first.id, &mut adapter).unwrap().state,
        ReportState::Uncertain
    );
    assert!(target.exists());
    assert!(queue.execute(&first.id, &mut adapter).is_err());
    assert!(matches!(
        queue.execute(&second.id, &mut adapter),
        Err(ProjectError::Conflict(_))
    ));
    adapter.fail_after_write = false;
    assert_eq!(
        queue.execute(&independent.id, &mut adapter).unwrap().state,
        ReportState::Committed
    );
    assert_eq!(adapter.calls, 2);
}

#[test]
fn interrupted_prepared_recovers_to_uncertain_without_opening_word() {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let asset = workspace.ingest_rgba(1, 1, &[9, 8, 7, 255], "").unwrap();
    let queue = workspace.report_queue().unwrap();
    let target = temporary.path().join("absent.docx");
    let job = queue
        .enqueue(&asset.id, &target, ReportMode::Create, "")
        .unwrap();
    let mut adapter = SyntheticAdapter::at(temporary.path().join("report-queue"));
    adapter.interrupt_after_prepare = true;
    assert!(catch_unwind(AssertUnwindSafe(|| queue.execute(&job.id, &mut adapter))).is_err());
    assert_eq!(queue.status(&job.id).unwrap().state, ReportState::Prepared);

    let reopened = Workspace::open(temporary.path())
        .unwrap()
        .report_queue()
        .unwrap();
    assert!(reopened.recover_interrupted().unwrap().is_empty());
    assert_eq!(
        reopened.status(&job.id).unwrap().state,
        ReportState::Uncertain
    );
    assert!(reopened.execute(&job.id, &mut adapter).is_err());
    assert!(!target.exists());
    assert_eq!(adapter.calls, 1);
}

#[test]
fn rejects_changed_source_and_document_before_the_adapter_mutates() {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let asset = workspace.ingest_rgba(1, 1, &[9, 8, 7, 255], "").unwrap();
    let queue = workspace.report_queue().unwrap();
    let target = temporary.path().join("synthetic.docx");
    fs::write(&target, b"original synthetic bytes").unwrap();
    let job = queue
        .enqueue(&asset.id, &target, ReportMode::Append, "")
        .unwrap();
    let mut adapter = SyntheticAdapter::at(temporary.path().join("report-queue"));
    fs::write(&target, b"new bytes at the same path").unwrap();
    assert!(matches!(
        queue.execute(&job.id, &mut adapter),
        Err(ProjectError::Conflict(_))
    ));
    assert_eq!(queue.status(&job.id).unwrap().state, ReportState::Queued);
    let new = queue
        .enqueue(&asset.id, &target, ReportMode::Append, "")
        .unwrap();
    let capture = temporary
        .path()
        .join("assets")
        .join(format!("{}.png", asset.id));
    fs::write(capture, b"synthetic damage").unwrap();
    assert!(matches!(
        queue.execute(&new.id, &mut adapter),
        Err(ProjectError::Integrity(_))
    ));
    assert_eq!(adapter.calls, 0);
}
