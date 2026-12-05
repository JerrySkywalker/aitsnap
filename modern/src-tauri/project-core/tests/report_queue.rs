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

struct RecoveringAdapter {
    save_calls: usize,
    inspections: usize,
    image_digests: Vec<String>,
}

impl WordAdapter for RecoveringAdapter {
    fn defers_publication(&self) -> bool {
        true
    }

    fn preflight(&mut self, _: &ReportJob) -> Result<(), WordPreflightFailure> {
        Ok(())
    }

    fn save_and_verify(
        &mut self,
        prepared: PreparedReport<'_>,
    ) -> Result<WordCommit, WordMutationFailure> {
        self.save_calls += 1;
        self.image_digests = prepared
            .items
            .iter()
            .map(|image| sha256(&image.png))
            .collect();
        assert_eq!(prepared.items[0].caption, "original");
        assert_eq!(prepared.items[1].caption, "scene");
        let candidate = format!("fixture committed marker {}", prepared.marker).into_bytes();
        prepared.record_output(&sha256(&candidate)).unwrap();
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&prepared.job.target)
            .unwrap();
        file.write_all(&candidate).unwrap();
        file.sync_all().unwrap();
        // Model a missing acknowledgement after the exact staged bytes were published.
        Err(WordMutationFailure::Unverified)
    }

    fn inspect(
        &mut self,
        job: &ReportJob,
        bytes: &[u8],
    ) -> Result<WordCommit, WordMutationFailure> {
        self.inspections += 1;
        if bytes != format!("fixture committed marker {}", job.marker()).as_bytes() {
            return Err(WordMutationFailure::Unverified);
        }
        Ok(WordCommit {
            marker: job.marker(),
            document_sha256: sha256(bytes),
        })
    }
}

#[test]
fn uncertain_publication_recovers_exact_ordered_report_without_replay() {
    use aitsnap_project_core::{
        Layer, Scene,
        word::{ReportInput, ReportLayout},
    };
    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let original = workspace
        .ingest_rgba(1, 1, &[255, 1, 2, 255], "synth")
        .unwrap();
    let scene = Scene {
        width: 2,
        height: 1,
        background: None,
        layers: vec![Layer {
            asset_id: original.id.clone(),
            x: 0,
            y: 0,
            width: 2,
            height: 1,
            options: Default::default(),
        }],
    };
    let composite = workspace.render_png(&scene).unwrap();
    let queue = workspace.report_queue().unwrap();
    let target = temporary.path().join("report.docx");
    let other = temporary.path().join("other.docx");
    let job = queue
        .enqueue_items(
            &[
                ReportInput::Original {
                    asset_id: original.id.clone(),
                    caption: "original".into(),
                },
                ReportInput::Composite {
                    scene,
                    caption: "scene".into(),
                },
            ],
            &target,
            ReportMode::Create,
            ReportLayout::Table,
            "heading",
        )
        .unwrap();
    let mut adapter = RecoveringAdapter {
        save_calls: 0,
        inspections: 0,
        image_digests: vec![],
    };
    assert!(
        queue
            .execute_selected(&job.id, &other, &mut adapter)
            .is_err()
    );
    assert_eq!(adapter.save_calls, 0);
    assert_eq!(
        queue
            .execute_selected(&job.id, &target, &mut adapter)
            .unwrap()
            .state,
        ReportState::Uncertain
    );
    let unchanged = fs::read(&target).unwrap();
    assert_eq!(adapter.image_digests, [original.sha256, sha256(&composite)]);
    assert!(
        queue
            .execute_selected(&job.id, &target, &mut adapter)
            .is_err()
    );
    assert!(queue.resolve(&job.id, &other, &mut adapter).is_err());

    fs::write(&target, b"edited after dispatch").unwrap();
    assert_eq!(
        queue.resolve(&job.id, &target, &mut adapter).unwrap().state,
        ReportState::Uncertain
    );
    assert_eq!(adapter.inspections, 0);
    fs::write(&target, &unchanged).unwrap();
    assert_eq!(
        queue.resolve(&job.id, &target, &mut adapter).unwrap().state,
        ReportState::Committed
    );
    assert_eq!(queue.status(&job.id).unwrap().state, ReportState::Committed);
    assert!(queue.resolve(&job.id, &target, &mut adapter).is_err());
    assert_eq!(adapter.inspections, 1);
    assert_eq!(adapter.save_calls, 1);
    assert_eq!(fs::read(&target).unwrap(), unchanged);
}

#[cfg(windows)]
#[test]
fn windows_append_holds_original_and_retains_exact_recovery_copy() {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let original = workspace
        .ingest_rgba(1, 1, &[255, 1, 2, 255], "synth")
        .unwrap();
    let queue = workspace.report_queue().unwrap();
    let target = temporary.path().join("report.docx");
    fs::write(&target, b"original bytes").unwrap();
    let job = queue
        .enqueue(&original.id, &target, ReportMode::Append, "")
        .unwrap();
    let held = job.reserve_destination().unwrap();
    assert_eq!(held.original_bytes().unwrap().unwrap(), b"original bytes");
    assert!(fs::OpenOptions::new().write(true).open(&target).is_err());
    assert!(fs::rename(&target, temporary.path().join("other.docx")).is_err());
    held.publish(b"verified synthetic output").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"verified synthetic output");
    assert_eq!(
        fs::read(temporary.path().join(job.backup_name().unwrap())).unwrap(),
        b"original bytes"
    );
}

#[cfg(windows)]
#[test]
fn windows_rejects_same_byte_replacement_and_creation_collision() {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let original = workspace
        .ingest_rgba(1, 1, &[255, 1, 2, 255], "synth")
        .unwrap();
    let queue = workspace.report_queue().unwrap();
    let target = temporary.path().join("report.docx");
    fs::write(&target, b"original").unwrap();
    let append = queue
        .enqueue(&original.id, &target, ReportMode::Append, "")
        .unwrap();
    fs::rename(&target, temporary.path().join("renamed.docx")).unwrap();
    fs::write(&target, b"original").unwrap();
    assert!(append.reserve_destination().is_err());
    assert_eq!(fs::read(&target).unwrap(), b"original");

    let absent = temporary.path().join("new.docx");
    let create = queue
        .enqueue(&original.id, &absent, ReportMode::Create, "")
        .unwrap();
    let reserve = create.reserve_destination().unwrap();
    fs::write(&absent, b"another process created this").unwrap();
    assert!(reserve.publish(b"do not overwrite").is_err());
    assert_eq!(fs::read(&absent).unwrap(), b"another process created this");
}
#[cfg(windows)]
#[test]
fn windows_report_append_preserves_security_stream_by_refusing_to_copy() {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let asset = workspace
        .ingest_rgba(1, 1, &[1, 2, 3, 255], "synthetic")
        .unwrap();
    let queue = workspace.report_queue().unwrap();
    let target = temporary.path().join("synthetic.docx");
    let mut stream = target.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    fs::write(&target, b"synthetic primary").unwrap();
    fs::write(&stream, b"[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
    let job = queue
        .enqueue(&asset.id, &target, ReportMode::Append, "")
        .unwrap();
    assert!(job.reserve_destination().is_err());
    assert_eq!(fs::read(&target).unwrap(), b"synthetic primary");
    assert_eq!(
        fs::read(&stream).unwrap(),
        b"[ZoneTransfer]\r\nZoneId=3\r\n"
    );
    assert_eq!(queue.status(&job.id).unwrap().state, ReportState::Queued);
}

#[test]
fn daily_archive_date_refuses_a_changed_or_mixed_original_before_queueing() {
    use aitsnap_project_core::word::{DailyReportDate, ReportInput, ReportLayout};

    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let original = workspace
        .ingest_rgba(1, 1, &[35, 120, 210, 255], "synthetic")
        .unwrap();
    let input = ReportInput::Original {
        asset_id: original.id,
        caption: "archive".into(),
    };
    let queue = workspace.report_queue().unwrap();
    let target = temporary.path().join("selected.docx");
    let day = "2024-01-01";
    let enqueue = |inputs: &[ReportInput], digest: &str| {
        queue.enqueue_daily_items_for_date(
            inputs,
            &target,
            ReportMode::Create,
            ReportLayout::Inline,
            "",
            DailyReportDate {
                day,
                original_sha256: Some(digest),
            },
        )
    };
    assert!(enqueue(std::slice::from_ref(&input), &"0".repeat(64)).is_err());
    assert!(enqueue(&[input.clone(), input.clone()], &original.sha256).is_err());
    assert!(queue.list().unwrap().is_empty());
    assert_eq!(queue.daily_target(day).unwrap(), None);
    assert!(!target.exists());

    let job = enqueue(&[input], &original.sha256).unwrap();
    assert_eq!(job.daily_date.as_deref(), Some(day));
    assert_eq!(job.source_sha256, original.sha256);
    assert_eq!(queue.list().unwrap().len(), 1);
    assert!(!target.exists());
}

#[test]
fn daily_route_survives_restart_and_cancelled_reports_cannot_start() {
    use aitsnap_project_core::word::{ReportInput, ReportLayout};

    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let asset = workspace
        .ingest_rgba(1, 1, &[1, 2, 3, 255], "synthetic")
        .unwrap();
    let input = [ReportInput::Original {
        asset_id: asset.id,
        caption: "caption".into(),
    }];
    let target = temporary.path().join("daily-fixture.docx");
    let unrelated = temporary.path().join("unrelated.docx");
    let date = "2026-12-01";
    let queue = workspace.report_queue().unwrap();
    let create = |queue: &aitsnap_project_core::word::ReportQueue, path: &std::path::Path| {
        queue.enqueue_daily_items(
            &input,
            path,
            ReportMode::Create,
            ReportLayout::Inline,
            "",
            date,
        )
    };
    let cancelled = create(&queue, &target).unwrap();
    assert!(queue.daily_target(date).is_err());
    assert!(queue.archive(&cancelled.id).is_err());
    queue.cancel(&cancelled.id).unwrap();
    queue.cancel(&cancelled.id).unwrap();
    queue.archive(&cancelled.id).unwrap();
    let mut worker = SyntheticAdapter::at(temporary.path().join("report-queue"));
    assert!(
        queue
            .execute_selected(&cancelled.id, &target, &mut worker)
            .is_err()
    );
    assert_eq!(worker.calls, 0);
    assert!(!target.exists());
    drop(queue);
    let queue = Workspace::open(temporary.path())
        .unwrap()
        .report_queue()
        .unwrap();
    let status = queue.status(&cancelled.id).unwrap();
    assert_eq!(status.state, ReportState::Cancelled);
    assert!(status.archived);
    assert_eq!(
        queue.daily_target(date).unwrap(),
        Some((target.clone(), ReportMode::Create))
    );
    assert!(create(&queue, &unrelated).is_err());
    let second = create(&queue, &target).unwrap();
    let committed = queue
        .execute_selected(&second.id, &target, &mut worker)
        .unwrap();
    assert_eq!(committed.state, ReportState::Committed);
    queue.archive(&second.id).unwrap();
    let status = queue.status(&second.id).unwrap();
    assert_eq!(status.commit, committed.commit);
    assert!(status.archived);
    let expected = Some((target.clone(), ReportMode::Append));
    assert_eq!(queue.daily_target(date).unwrap(), expected);
    let predecessor_bytes = fs::read(&target).unwrap();
    let append = queue
        .enqueue_daily_items(
            &input,
            &target,
            ReportMode::Append,
            ReportLayout::Table,
            "",
            date,
        )
        .unwrap();
    assert_eq!(
        queue
            .execute_selected(&append.id, &target, &mut worker)
            .unwrap()
            .state,
        ReportState::Committed
    );
    assert_eq!(worker.calls, 2);
    let newest = fs::read(&target).unwrap();
    fs::write(&target, predecessor_bytes).unwrap();
    assert!(
        queue
            .enqueue_daily_items(
                &input,
                &target,
                ReportMode::Append,
                ReportLayout::Table,
                "",
                date
            )
            .is_err()
    );
    fs::write(&target, newest).unwrap();
    assert!(
        queue
            .enqueue_daily_items(
                &input,
                &target,
                ReportMode::Append,
                ReportLayout::Table,
                "",
                date
            )
            .is_ok()
    );
    assert!(!unrelated.exists());
    assert!(queue.daily_target("2026-13-03").is_err());
}

struct DeferredBusy;

impl WordAdapter for DeferredBusy {
    fn defers_publication(&self) -> bool {
        true
    }

    fn preflight(&mut self, _: &ReportJob) -> Result<(), WordPreflightFailure> {
        Ok(())
    }

    fn save_and_verify(
        &mut self,
        _: PreparedReport<'_>,
    ) -> Result<WordCommit, WordMutationFailure> {
        // The destination was never touched. Busy occurred after preflight.
        Err(WordMutationFailure::BeforePublication(
            WordPreflightFailure::Busy,
        ))
    }
}

#[test]
fn office_busy_after_preflight_leaves_a_retryable_durable_queue_record() {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let asset = workspace
        .ingest_rgba(1, 1, &[1, 2, 3, 255], "synthetic")
        .unwrap();
    let target = temporary.path().join("report.docx");
    fs::write(&target, b"original bytes").unwrap();
    let queue = workspace.report_queue().unwrap();
    let job = queue
        .enqueue(&asset.id, &target, ReportMode::Append, "")
        .unwrap();
    for _ in 0..2 {
        assert!(matches!(
            queue.execute_selected(&job.id, &target, &mut DeferredBusy),
            Err(ProjectError::Conflict(_))
        ));
    }
    let restarted = Workspace::open(temporary.path())
        .unwrap()
        .report_queue()
        .unwrap();
    assert_eq!(
        restarted.status(&job.id).unwrap().state,
        ReportState::Queued
    );
    assert!(
        !temporary
            .path()
            .join("report-queue")
            .join(format!("{}.prepared.json", job.id))
            .exists()
    );
    assert_eq!(fs::read(&target).unwrap(), b"original bytes");
}

#[cfg(windows)]
struct InterruptedAppend {
    move_original: bool,
}

#[cfg(windows)]
impl WordAdapter for InterruptedAppend {
    fn defers_publication(&self) -> bool {
        true
    }

    fn preflight(&mut self, _: &ReportJob) -> Result<(), WordPreflightFailure> {
        Ok(())
    }

    fn save_and_verify(
        &mut self,
        operation: PreparedReport<'_>,
    ) -> Result<WordCommit, WordMutationFailure> {
        operation
            .record_output(&sha256(b"verified synthetic candidate"))
            .unwrap();
        if self.move_original {
            let backup = operation
                .job
                .target
                .with_file_name(operation.job.backup_name().unwrap());
            fs::rename(&operation.job.target, backup).unwrap();
        }
        panic!("synthetic interruption at the append boundary");
    }
}

#[cfg(windows)]
#[test]
fn interrupted_append_can_restore_only_the_exact_backup_without_clobber() {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let asset = workspace
        .ingest_rgba(1, 1, &[1, 2, 3, 255], "synthetic")
        .unwrap();
    let target = temporary.path().join("report.docx");
    let original = b"synthetic exact original";
    fs::write(&target, original).unwrap();
    let queue = workspace.report_queue().unwrap();
    let job = queue
        .enqueue(&asset.id, &target, ReportMode::Append, "")
        .unwrap();
    let backup = target.with_file_name(job.backup_name().unwrap());
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            queue.execute_selected(
                &job.id,
                &target,
                &mut InterruptedAppend {
                    move_original: true,
                },
            )
        }))
        .is_err()
    );
    let restarted = Workspace::open(temporary.path())
        .unwrap()
        .report_queue()
        .unwrap();
    assert_eq!(
        restarted.status(&job.id).unwrap().state,
        ReportState::Uncertain
    );
    assert!(!target.exists());
    assert_eq!(fs::read(&backup).unwrap(), original);
    fs::write(&target, b"competing unrelated document").unwrap();
    assert!(restarted.restore_original(&job.id, &target).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"competing unrelated document");
    fs::rename(&target, target.with_file_name("unrelated-held.docx")).unwrap();
    fs::write(&backup, b"modified backup bytes").unwrap();
    assert!(restarted.restore_original(&job.id, &target).is_err());
    assert!(!target.exists());
    fs::write(&backup, original).unwrap();
    let restored = restarted.restore_original(&job.id, &target).unwrap();
    assert_eq!(restored.state, ReportState::RolledBack);
    assert_eq!(fs::read(&target).unwrap(), original);
    assert!(!backup.exists());
    restarted.archive(&job.id).unwrap();
    assert!(restarted.status(&job.id).unwrap().archived);
    assert_eq!(
        fs::read(target.with_file_name("unrelated-held.docx")).unwrap(),
        b"competing unrelated document"
    );
}

#[cfg(windows)]
#[test]
fn intent_before_any_rename_can_settle_against_the_exact_original() {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let asset = workspace
        .ingest_rgba(1, 1, &[1, 2, 3, 255], "synthetic")
        .unwrap();
    let target = temporary.path().join("report.docx");
    fs::write(&target, b"original").unwrap();
    let queue = workspace.report_queue().unwrap();
    let job = queue
        .enqueue(&asset.id, &target, ReportMode::Append, "")
        .unwrap();
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            queue.execute_selected(
                &job.id,
                &target,
                &mut InterruptedAppend {
                    move_original: false,
                },
            )
        }))
        .is_err()
    );
    let restarted = Workspace::open(temporary.path())
        .unwrap()
        .report_queue()
        .unwrap();
    assert_eq!(
        restarted.restore_original(&job.id, &target).unwrap().state,
        ReportState::RolledBack
    );
    assert_eq!(fs::read(&target).unwrap(), b"original");
}

#[cfg(windows)]
#[test]
fn abandoning_flushed_stage_before_publication_preserves_target_and_cleans_stage() {
    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let asset = workspace
        .ingest_rgba(1, 1, &[1, 2, 3, 255], "synthetic")
        .unwrap();
    let target = temporary.path().join("report.docx");
    fs::write(&target, b"original").unwrap();
    let queue = workspace.report_queue().unwrap();
    let job = queue
        .enqueue(&asset.id, &target, ReportMode::Append, "")
        .unwrap();
    let names = || {
        let mut names = fs::read_dir(temporary.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        names.sort();
        names
    };
    let before = names();
    let staged = job
        .reserve_destination()
        .unwrap()
        .prepare_publication(b"verified synthetic candidate")
        .unwrap();
    assert_eq!(names().len(), before.len() + 1);
    drop(staged);
    assert_eq!(names(), before);
    assert_eq!(fs::read(&target).unwrap(), b"original");
    assert_eq!(queue.status(&job.id).unwrap().state, ReportState::Queued);
}

#[cfg(windows)]
struct RacingCreate {
    interrupt: bool,
}

#[cfg(windows)]
impl WordAdapter for RacingCreate {
    fn defers_publication(&self) -> bool {
        true
    }

    fn preflight(&mut self, _: &ReportJob) -> Result<(), WordPreflightFailure> {
        Ok(())
    }

    fn save_and_verify(
        &mut self,
        prepared: PreparedReport<'_>,
    ) -> Result<WordCommit, WordMutationFailure> {
        use aitsnap_project_core::word::ReportPublicationOutcome;
        let candidate = b"verified synthetic Word candidate";
        let publication = prepared
            .job
            .reserve_destination()
            .unwrap()
            .prepare_publication(candidate)
            .unwrap();
        let candidate_proof = publication.candidate_proof().unwrap();
        prepared
            .record_create_candidate(&sha256(candidate), candidate_proof)
            .unwrap();
        let mut competitor = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&prepared.job.target)
            .unwrap();
        competitor
            .write_all(b"independent winning document")
            .unwrap();
        competitor.sync_all().unwrap();
        drop(competitor);
        assert_eq!(
            publication.publish_journaled().unwrap(),
            ReportPublicationOutcome::CreateCollision
        );
        assert!(
            !self.interrupt,
            "synthetic crash after create collision before no-write event"
        );
        Err(WordMutationFailure::CreateCollision)
    }
}

#[cfg(windows)]
#[test]
fn definitive_create_collision_remains_no_write_across_restart() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(fixture.path()).unwrap();
    let asset = workspace
        .ingest_rgba(1, 1, &[2, 4, 6, 255], "synthetic")
        .unwrap();
    let target = fixture.path().join("report.docx");
    let queue = workspace.report_queue().unwrap();
    let job = queue
        .enqueue(&asset.id, &target, ReportMode::Create, "")
        .unwrap();
    assert_eq!(
        queue
            .execute_selected(&job.id, &target, &mut RacingCreate { interrupt: false })
            .unwrap()
            .state,
        ReportState::NoWrite
    );
    assert_eq!(fs::read(&target).unwrap(), b"independent winning document");
    let queue = Workspace::open(fixture.path())
        .unwrap()
        .report_queue()
        .unwrap();
    assert_eq!(queue.status(&job.id).unwrap().state, ReportState::NoWrite);
    assert!(
        !fixture
            .path()
            .join("report-queue")
            .join(format!("{}.uncertain.json", job.id))
            .exists()
    );
    assert!(fs::read_dir(fixture.path()).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".aitsnap-report-stage-")
    }));
    queue.archive(&job.id).unwrap();
    // Explicitly moving the fixture's competing document permits a new queue job.
    fs::rename(&target, fixture.path().join("other.docx")).unwrap();
    let next = queue
        .enqueue(&asset.id, &target, ReportMode::Create, "")
        .unwrap();
    let mut worker = SyntheticAdapter::at(fixture.path().join("report-queue"));
    assert_eq!(
        queue
            .execute_selected(&next.id, &target, &mut worker)
            .unwrap()
            .state,
        ReportState::Committed
    );
    assert_eq!(
        fs::read(fixture.path().join("other.docx")).unwrap(),
        b"independent winning document"
    );
}

#[cfg(windows)]
#[test]
fn confirmed_daily_create_collision_allows_new_target_after_restart() {
    use aitsnap_project_core::word::{ReportInput, ReportLayout};

    let temporary = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(temporary.path()).unwrap();
    let asset = workspace
        .ingest_rgba(1, 1, &[2, 4, 6, 255], "synthetic daily collision")
        .unwrap();
    let inputs = [ReportInput::Original {
        asset_id: asset.id,
        caption: "synthetic caption".into(),
    }];
    let target = temporary.path().join("AITSnap-20261201-120102000.docx");
    let successor = temporary.path().join("AITSnap-20261201-120102000-1.docx");
    let date = "2026-12-01";
    let queue = workspace.report_queue().unwrap();
    let enqueue =
        |queue: &aitsnap_project_core::word::ReportQueue, path: &std::path::Path, mode| {
            queue.enqueue_daily_items(&inputs, path, mode, ReportLayout::Inline, "", date)
        };
    let first = enqueue(&queue, &target, ReportMode::Create).unwrap();
    assert!(queue.daily_target(date).is_err());
    assert_eq!(
        queue
            .execute_selected(&first.id, &target, &mut RacingCreate { interrupt: false })
            .unwrap()
            .state,
        ReportState::NoWrite
    );
    let incumbent = fs::read(&target).unwrap();
    assert_eq!(incumbent, b"independent winning document");
    queue.archive(&first.id).unwrap();
    drop(queue);

    let queue = Workspace::open(temporary.path())
        .unwrap()
        .report_queue()
        .unwrap();
    let previous = queue.status(&first.id).unwrap();
    assert_eq!(previous.state, ReportState::NoWrite);
    assert!(previous.archived);
    assert_eq!(queue.daily_target(date).unwrap(), None);
    assert!(enqueue(&queue, &target, ReportMode::Create).is_err());

    let next = enqueue(&queue, &successor, ReportMode::Create).unwrap();
    let mut worker = SyntheticAdapter::at(temporary.path().join("report-queue"));
    assert!(
        queue
            .execute_selected(&next.id, &target, &mut worker)
            .is_err()
    );
    assert_eq!(worker.calls, 0);
    assert!(!successor.exists());
    assert_eq!(
        queue
            .execute_selected(&next.id, &successor, &mut worker)
            .unwrap()
            .state,
        ReportState::Committed
    );
    assert_eq!(
        queue.daily_target(date).unwrap(),
        Some((successor.clone(), ReportMode::Append))
    );
    assert!(enqueue(&queue, &target, ReportMode::Append).is_err());

    let append = enqueue(&queue, &successor, ReportMode::Append).unwrap();
    assert_eq!(
        queue
            .execute_selected(&append.id, &successor, &mut worker)
            .unwrap()
            .state,
        ReportState::Committed
    );
    assert_eq!(worker.calls, 2);
    assert_eq!(fs::read(&target).unwrap(), incumbent);
}

#[cfg(windows)]
fn old_prepared_record(root: &std::path::Path, job: &ReportJob, keep_identity: bool) {
    let journal = root.join("report-queue");
    let queued = journal.join(format!("{}.queued.json", job.id));
    if !keep_identity {
        let mut record: serde_json::Value =
            serde_json::from_slice(&fs::read(&queued).unwrap()).unwrap();
        record.as_object_mut().unwrap().remove("binding");
        fs::write(queued, serde_json::to_vec(&record).unwrap()).unwrap();
    }
    let old_prepared = serde_json::json!({
        "jobId": job.id, "state": "PREPARED", "marker": job.marker(), "commit": null,
    });
    fs::write(
        journal.join(format!("{}.prepared.json", job.id)),
        serde_json::to_vec(&old_prepared).unwrap(),
    )
    .unwrap();
}

#[cfg(windows)]
#[test]
fn historic_prepare_settles_only_with_exact_present_original_identity_or_saved_proof() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(fixture.path()).unwrap();
    let asset = workspace
        .ingest_rgba(1, 1, &[2, 4, 6, 255], "synthetic")
        .unwrap();
    let queue = workspace.report_queue().unwrap();
    let original = b"synthetic known original";
    let bound_path = fixture.path().join("bound.docx");
    fs::write(&bound_path, original).unwrap();
    let bound = queue
        .enqueue(&asset.id, &bound_path, ReportMode::Append, "")
        .unwrap();
    old_prepared_record(fixture.path(), &bound, true);

    let unknown_path = fixture.path().join("unbound.docx");
    fs::write(&unknown_path, original).unwrap();
    let unknown = queue
        .enqueue(&asset.id, &unknown_path, ReportMode::Append, "")
        .unwrap();
    old_prepared_record(fixture.path(), &unknown, false);

    let saved_path = fixture.path().join("saved.docx");
    let saved = queue
        .enqueue(&asset.id, &saved_path, ReportMode::Create, "")
        .unwrap();
    old_prepared_record(fixture.path(), &saved, false);
    let bytes = format!("fixture committed marker {}", saved.marker()).into_bytes();
    fs::write(&saved_path, &bytes).unwrap();
    let saved_proof = WordCommit {
        marker: saved.marker(),
        document_sha256: sha256(&bytes),
    };
    fs::write(
        fixture
            .path()
            .join("report-queue")
            .join(format!("{}.output.json", saved.id)),
        serde_json::to_vec(&saved_proof).unwrap(),
    )
    .unwrap();

    let queue = Workspace::open(fixture.path())
        .unwrap()
        .report_queue()
        .unwrap();
    let original_path = fixture.path().join("temporarily-held.docx");
    fs::rename(&bound_path, &original_path).unwrap();
    fs::write(&bound_path, original).unwrap();
    assert!(queue.restore_original(&bound.id, &bound_path).is_err());
    fs::rename(
        &bound_path,
        fixture.path().join("same-bytes-replacement.docx"),
    )
    .unwrap();
    fs::rename(&original_path, &bound_path).unwrap();
    assert_eq!(
        queue
            .restore_original(&bound.id, &bound_path)
            .unwrap()
            .state,
        ReportState::RolledBack
    );
    assert_eq!(fs::read(&bound_path).unwrap(), original);

    let mut inspector = RecoveringAdapter {
        save_calls: 0,
        inspections: 0,
        image_digests: vec![],
    };
    let unknown_failure = queue
        .restore_original(&unknown.id, &unknown_path)
        .unwrap_err();
    assert!(unknown_failure.to_string().contains("manual review"));
    assert!(
        queue
            .resolve(&unknown.id, &unknown_path, &mut inspector)
            .is_err()
    );
    assert_eq!(
        queue.status(&unknown.id).unwrap().state,
        ReportState::Uncertain
    );
    assert_eq!(fs::read(&unknown_path).unwrap(), original);
    assert_eq!(inspector.inspections, 0);

    assert_eq!(
        queue
            .resolve(&saved.id, &saved_path, &mut inspector)
            .unwrap()
            .commit,
        Some(saved_proof)
    );
    assert_eq!(inspector.inspections, 1);
    assert_eq!(inspector.save_calls, 0);
}

#[test]
fn executing_historical_daily_append_rechecks_current_head_before_preflight() {
    use aitsnap_project_core::word::{ReportInput, ReportLayout};
    let fixture = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(fixture.path()).unwrap();
    let asset = workspace
        .ingest_rgba(1, 1, &[2, 4, 6, 255], "synthetic")
        .unwrap();
    let queue = workspace.report_queue().unwrap();
    let target = fixture.path().join("daily.docx");
    let input = [ReportInput::Original {
        asset_id: asset.id.clone(),
        caption: "".into(),
    }];
    let date = "2026-12-01";
    let first = queue
        .enqueue_daily_items(
            &input,
            &target,
            ReportMode::Create,
            ReportLayout::Inline,
            "",
            date,
        )
        .unwrap();
    let mut initial = SyntheticAdapter::at(fixture.path().join("report-queue"));
    assert_eq!(
        queue
            .execute_selected(&first.id, &target, &mut initial)
            .unwrap()
            .state,
        ReportState::Committed
    );
    let expected = fs::read(&target).unwrap();
    let older = b"restored stale earlier copy";
    fs::write(&target, older).unwrap();
    let stale = queue
        .enqueue(&asset.id, &target, ReportMode::Append, "")
        .unwrap();
    // Simulate the older journal schema's accepted daily entry against the stale bytes.
    let queued = fixture
        .path()
        .join("report-queue")
        .join(format!("{}.queued.json", stale.id));
    let mut record: serde_json::Value =
        serde_json::from_slice(&fs::read(&queued).unwrap()).unwrap();
    record["dailyDate"] = serde_json::Value::String(date.to_owned());
    fs::write(&queued, serde_json::to_vec(&record).unwrap()).unwrap();

    let mut must_not_dispatch = SyntheticAdapter::at(fixture.path().join("report-queue"));
    must_not_dispatch.busy = true;
    let rejection = queue
        .execute_selected(&stale.id, &target, &mut must_not_dispatch)
        .unwrap_err();
    assert!(rejection.to_string().contains("last verified report"));
    assert_eq!(must_not_dispatch.calls, 0);
    assert_eq!(queue.status(&stale.id).unwrap().state, ReportState::Queued);
    assert_eq!(fs::read(&target).unwrap(), older);
    queue.cancel(&stale.id).unwrap();
    fs::write(&target, expected).unwrap();
    let current = queue
        .enqueue_daily_items(
            &input,
            &target,
            ReportMode::Append,
            ReportLayout::Inline,
            "",
            date,
        )
        .unwrap();
    assert_eq!(
        queue
            .execute_selected(&current.id, &target, &mut initial)
            .unwrap()
            .state,
        ReportState::Committed
    );
}

#[cfg(windows)]
#[test]
fn interruption_after_collision_preserves_candidate_and_competitor() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(fixture.path()).unwrap();
    let asset = workspace
        .ingest_rgba(1, 1, &[1, 3, 5, 255], "synthetic")
        .unwrap();
    let queue = workspace.report_queue().unwrap();
    let target = fixture.path().join("report.docx");
    let job = queue
        .enqueue(&asset.id, &target, ReportMode::Create, "")
        .unwrap();
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            queue.execute_selected(&job.id, &target, &mut RacingCreate { interrupt: true })
        }))
        .is_err()
    );
    let journal = fixture.path().join("report-queue");
    let prepared: serde_json::Value = serde_json::from_slice(
        &fs::read(journal.join(format!("{}.prepared.json", job.id))).unwrap(),
    )
    .unwrap();
    let candidate = fixture
        .path()
        .join(prepared["publicationCandidate"]["name"].as_str().unwrap());
    assert_eq!(
        fs::read(&candidate).unwrap(),
        b"verified synthetic Word candidate"
    );

    let queue = Workspace::open(fixture.path())
        .unwrap()
        .report_queue()
        .unwrap();
    assert_eq!(queue.status(&job.id).unwrap().state, ReportState::Uncertain);
    let exact_bytes = fs::read(&candidate).unwrap();
    fs::write(&candidate, b"same identity with wrong digest").unwrap();
    assert!(queue.restore_original(&job.id, &target).is_err());
    fs::write(&candidate, &exact_bytes).unwrap();
    let genuine = fixture.path().join("genuine-stage-held.tmp");
    fs::rename(&candidate, &genuine).unwrap();
    assert!(queue.restore_original(&job.id, &target).is_err());
    fs::write(&candidate, &exact_bytes).unwrap();
    assert!(queue.restore_original(&job.id, &target).is_err());
    let substitute = fixture.path().join("different-identity-same-bytes.tmp");
    fs::rename(&candidate, &substitute).unwrap();
    fs::rename(&genuine, &candidate).unwrap();

    assert!(queue.restore_original(&job.id, &target).is_err());
    assert_eq!(fs::read(&candidate).unwrap(), exact_bytes);
    assert_eq!(fs::read(&substitute).unwrap(), exact_bytes);
    assert_eq!(fs::read(&target).unwrap(), b"independent winning document");
    let queue = Workspace::open(fixture.path())
        .unwrap()
        .report_queue()
        .unwrap();
    assert_eq!(queue.status(&job.id).unwrap().state, ReportState::Uncertain);
    assert!(queue.archive(&job.id).is_err());
}

#[cfg(windows)]
struct InterruptedCreateAfterSuccessfulRename;

#[cfg(windows)]
impl WordAdapter for InterruptedCreateAfterSuccessfulRename {
    fn defers_publication(&self) -> bool {
        true
    }

    fn preflight(&mut self, _: &ReportJob) -> Result<(), WordPreflightFailure> {
        Ok(())
    }

    fn save_and_verify(
        &mut self,
        prepared: PreparedReport<'_>,
    ) -> Result<WordCommit, WordMutationFailure> {
        use aitsnap_project_core::word::ReportPublicationOutcome;
        let output = b"the originally published synthetic document";
        let publication = prepared
            .job
            .reserve_destination()
            .unwrap()
            .prepare_publication(output)
            .unwrap();
        let proof = publication.candidate_proof().unwrap();
        prepared
            .record_create_candidate(&sha256(output), proof)
            .unwrap();
        assert_eq!(
            publication.publish_journaled().unwrap(),
            ReportPublicationOutcome::Published
        );
        panic!("synthetic crash after successful rename before durable commit");
    }
}

#[cfg(windows)]
#[test]
fn renamed_back_output_never_yields_a_no_write_or_discard() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(fixture.path()).unwrap();
    let asset = workspace
        .ingest_rgba(1, 1, &[1, 3, 5, 255], "synthetic")
        .unwrap();
    let queue = workspace.report_queue().unwrap();
    let target = fixture.path().join("report.docx");
    let job = queue
        .enqueue(&asset.id, &target, ReportMode::Create, "")
        .unwrap();
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            queue.execute_selected(
                &job.id,
                &target,
                &mut InterruptedCreateAfterSuccessfulRename,
            )
        }))
        .is_err()
    );
    let journal = fixture.path().join("report-queue");
    let prepared: serde_json::Value = serde_json::from_slice(
        &fs::read(journal.join(format!("{}.prepared.json", job.id))).unwrap(),
    )
    .unwrap();
    let candidate = fixture
        .path()
        .join(prepared["publicationCandidate"]["name"].as_str().unwrap());
    assert!(!candidate.exists());
    fs::rename(&target, &candidate).unwrap();
    fs::write(&target, b"another owned synthetic document").unwrap();

    let reopened = Workspace::open(fixture.path())
        .unwrap()
        .report_queue()
        .unwrap();
    assert_eq!(
        reopened.status(&job.id).unwrap().state,
        ReportState::Uncertain
    );
    assert!(reopened.restore_original(&job.id, &target).is_err());
    let no_write = journal.join(format!("{}.no-write.json", job.id));
    assert!(!no_write.exists());
    assert_eq!(
        fs::read(&candidate).unwrap(),
        b"the originally published synthetic document"
    );
    assert_eq!(
        fs::read(&target).unwrap(),
        b"another owned synthetic document"
    );

    // Historical previews with an inferred NoWrite must not unblock or hide the job.
    for (filename, state, recovered) in [
        (no_write, "NO_WRITE", true),
        (
            journal.join(format!("{}.archived.json", job.id)),
            "ARCHIVED",
            false,
        ),
    ] {
        fs::write(filename, serde_json::to_vec(&serde_json::json!({
            "jobId":job.id, "marker":job.marker(), "state":state, "commit":null, "recovered":recovered,
        })).unwrap()).unwrap();
    }
    let status = reopened.status(&job.id).unwrap();
    assert_eq!(status.state, ReportState::Uncertain);
    assert!(!status.archived);
    assert!(candidate.exists());
}
