// SPDX-License-Identifier: Apache-2.0

//! Native report selection, bounded Word dispatch, and handle-bound publication.

use crate::{
    Project, UiResult, background, word_docx,
    word_stage::PrivateStage,
    word_worker::{self, ImageProof, Operation, Outcome, Request},
};
use aitsnap_project_core::{
    Asset, ProjectError,
    legacy::{LegacyOriginalBatchDate, LegacySettingsSource},
    word::{
        CaptureDailyPlan, DailyReportDate, PreparedImage, PreparedReport, ReportInput, ReportJob,
        ReportLayout, ReportMode, ReportPublicationOutcome, ReportQueue, ReportScratch,
        ReportState, ReportStatus, WordAdapter, WordCommit, WordMutationFailure,
        WordPreflightFailure, report_digest,
    },
};
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult};
use serde::Serialize;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tauri::{AppHandle, Emitter, EventTarget, Manager, WebviewWindow};
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::{
        SystemInformation::GetLocalTime,
        Time::{
            DYNAMIC_TIME_ZONE_INFORMATION, FileTimeToSystemTime, GetDynamicTimeZoneInformation,
            SystemTimeToFileTime, SystemTimeToTzSpecificLocalTimeEx,
        },
    },
};

const CAPTURE_DAILY_EVENT: &str = "aitsnap-capture-daily-report";

const WORD_PREFLIGHT: Duration = Duration::from_secs(20);
const WORD_SAVE: Duration = Duration::from_secs(90);

struct StaAdapter {
    scratch_parent: ReportScratch,
}

impl StaAdapter {
    fn invoke(
        &self,
        job: &ReportJob,
        document: &[u8],
        operation: Operation,
        images: &[PreparedImage],
    ) -> Result<Invocation, ()> {
        let temporary = PrivateStage::create(&self.scratch_parent).map_err(|_| ())?;
        let stage = temporary.scratch();
        stage
            .publish(word_worker::INPUT_DOCUMENT, document)
            .map_err(|_| ())?;
        let mut proof = Vec::with_capacity(images.len());
        for (index, item) in images.iter().enumerate() {
            stage
                .publish(&word_worker::image_name(index), &item.png)
                .map_err(|_| ())?;
            proof.push(ImageProof {
                sha256: report_digest(&item.png),
                caption: item.caption.clone(),
            });
        }
        let request = Request {
            version: word_worker::PROTOCOL_VERSION,
            nonce: word_worker::stage_name(stage.path()).ok_or(())?,
            job_id: job.id.clone(),
            operation,
            marker: job.marker(),
            fingerprint: job.fingerprint().map_err(|_| ())?,
            document_sha256: report_digest(document),
            layout: job.layout,
            heading: job.heading.clone(),
            images: proof,
        };
        let timeout = if operation == Operation::Publish {
            WORD_SAVE
        } else {
            WORD_PREFLIGHT
        };
        let response = word_worker::dispatch(stage, &request, timeout)?;
        if response.outcome != Outcome::Complete {
            return Ok(Invocation::Failed(response.outcome));
        }
        let digest = response.document_sha256.ok_or(())?;
        let name = if operation == Operation::Publish {
            word_worker::OUTPUT_DOCUMENT
        } else {
            word_worker::INPUT_DOCUMENT
        };
        let pinned = stage.pin_read_only(name).map_err(|_| ())?;
        let output =
            ReportScratch::read_pinned(&pinned, word_worker::DOCUMENT_BYTES).map_err(|_| ())?;
        if report_digest(&output) != digest
            || (operation == Operation::Publish) == (request.document_sha256 == digest)
        {
            return Err(());
        }
        Ok(Invocation::Verified {
            digest,
            document: output,
        })
    }

    fn document(original: Option<Vec<u8>>) -> Result<Vec<u8>, ()> {
        match original {
            Some(existing) => Ok(existing),
            None => word_docx::blank_docx(),
        }
    }
}

enum Invocation {
    Verified { digest: String, document: Vec<u8> },
    Failed(Outcome),
}

fn preflight_file_error(error: ProjectError) -> WordPreflightFailure {
    if matches!(
        error,
        ProjectError::Io(ref error)
            if matches!(error.raw_os_error(), Some(32 | 33))
    ) {
        WordPreflightFailure::Busy
    } else {
        WordPreflightFailure::UnsupportedTarget
    }
}

impl WordAdapter for StaAdapter {
    fn defers_publication(&self) -> bool {
        true
    }

    fn preflight(&mut self, job: &ReportJob) -> Result<(), WordPreflightFailure> {
        let held = job.reserve_destination().map_err(preflight_file_error)?;
        let original = held.original_bytes().map_err(preflight_file_error)?;
        let document =
            Self::document(original).map_err(|_| WordPreflightFailure::UnsupportedTarget)?;
        match self.invoke(job, &document, Operation::Check, &[]) {
            Ok(Invocation::Verified { .. }) => Ok(()),
            Ok(Invocation::Failed(Outcome::Busy)) => Err(WordPreflightFailure::Busy),
            Ok(Invocation::Failed(Outcome::Unavailable)) | Err(()) => {
                Err(WordPreflightFailure::Unavailable)
            }
            Ok(Invocation::Failed(_)) => Err(WordPreflightFailure::UnsupportedTarget),
        }
    }

    fn save_and_verify(
        &mut self,
        prepared: PreparedReport<'_>,
    ) -> Result<WordCommit, WordMutationFailure> {
        let failed = WordMutationFailure::Unverified;
        // Keep the selected original exclusive while the child works on its
        // disposable copy. Word never receives that original path or handle.
        let before = WordMutationFailure::BeforePublication;
        let held = prepared
            .job
            .reserve_destination()
            .map_err(|error| before(preflight_file_error(error)))?;
        let original = held
            .original_bytes()
            .map_err(|error| before(preflight_file_error(error)))?;
        let document = Self::document(original)
            .map_err(|_| before(WordPreflightFailure::UnsupportedTarget))?;
        let (digest, document) =
            match self.invoke(prepared.job, &document, Operation::Publish, prepared.items) {
                Ok(Invocation::Verified { digest, document }) => (digest, document),
                Ok(Invocation::Failed(Outcome::Busy)) => {
                    return Err(before(WordPreflightFailure::Busy));
                }
                Ok(Invocation::Failed(Outcome::Unavailable)) => {
                    return Err(before(WordPreflightFailure::Unavailable));
                }
                Ok(Invocation::Failed(Outcome::Unsupported)) => {
                    return Err(before(WordPreflightFailure::UnsupportedTarget));
                }
                _ => return Err(failed),
            };
        // A crash after publication can only upgrade from this exact digest,
        // plus a fresh read-only Word marker inspection.
        let publication = held
            .prepare_publication(&document)
            .map_err(|error| before(preflight_file_error(error)))?;
        if prepared.job.mode == ReportMode::Create {
            let proof = publication.candidate_proof().map_err(|_| failed)?;
            prepared
                .record_create_candidate(&digest, proof)
                .map_err(|_| failed)?;
        } else {
            prepared.record_output(&digest).map_err(|_| failed)?;
        }
        if publication.publish_journaled().map_err(|_| failed)?
            == ReportPublicationOutcome::CreateCollision
        {
            return Err(WordMutationFailure::CreateCollision);
        }
        Ok(WordCommit {
            marker: prepared.marker.into(),
            document_sha256: digest,
        })
    }

    fn inspect(&mut self, job: &ReportJob, doc: &[u8]) -> Result<WordCommit, WordMutationFailure> {
        let failed = WordMutationFailure::Unverified;
        let Invocation::Verified { digest, .. } = self
            .invoke(job, doc, Operation::Inspect, &[])
            .map_err(|_| failed)?
        else {
            return Err(failed);
        };
        Ok(WordCommit {
            marker: job.marker(),
            document_sha256: digest,
        })
    }
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("Word.docx")
        .to_owned()
}

fn daily_date(name: &str) -> Option<&str> {
    name.strip_prefix("AITSnap-")?.strip_suffix(".docx")
}

fn legacy_report_name(time: SYSTEMTIME) -> String {
    format!(
        "AITSnap-{:04}{:02}{:02}-{:02}{:02}{:02}{:03}.docx",
        time.wYear,
        time.wMonth,
        time.wDay,
        time.wHour,
        time.wMinute,
        time.wSecond,
        time.wMilliseconds,
    )
}

#[derive(Debug, PartialEq, Eq)]
struct ArchivedReportDate {
    source: LegacyOriginalBatchDate,
    local_day: String,
    filename: String,
}

fn archived_utc_time(stamp: &str) -> Option<SYSTEMTIME> {
    let shape = b"dddd-dd-ddTdd:dd:dd.dddZ";
    if stamp.len() != shape.len()
        || stamp.bytes().zip(shape).any(|(byte, expected)| {
            if *expected == b'd' {
                !byte.is_ascii_digit()
            } else {
                byte != *expected
            }
        })
    {
        return None;
    }
    let part = |start, stop| stamp.get(start..stop)?.parse::<u16>().ok();
    let time = SYSTEMTIME {
        wYear: part(0, 4)?,
        wMonth: part(5, 7)?,
        wDay: part(8, 10)?,
        wHour: part(11, 13)?,
        wMinute: part(14, 16)?,
        wSecond: part(17, 19)?,
        wMilliseconds: part(20, 23)?,
        ..Default::default()
    };
    let mut validated = FILETIME::default();
    // Win32 validates the calendar instant before it is used for the local-day conversion.
    (unsafe { SystemTimeToFileTime(&time, &mut validated) } != 0).then_some(time)
}

fn archived_report_date(app: &AppHandle, inputs: &[ReportInput]) -> UiResult<ArchivedReportDate> {
    let [ReportInput::Original { asset_id, .. }] = inputs else {
        return Err("旧批次日期仅适用于一张经核验的归档原图。".into());
    };
    let source = app
        .state::<Project>()
        .workspace
        .legacy_original_batch_date(asset_id)
        .map_err(|error| error.to_string())?
        .ok_or("所选原图缺少可核对的旧批次日期。")?;
    let utc = archived_utc_time(&source.created_at_utc)
        .ok_or("旧批次时间不是可核对的 UTC 日期和时间。")?;
    let local = report_local_time(utc)?;
    Ok(ArchivedReportDate {
        source,
        local_day: report_day(local),
        filename: legacy_report_name(local),
    })
}

fn report_day(local: SYSTEMTIME) -> String {
    format!("{:04}-{:02}-{:02}", local.wYear, local.wMonth, local.wDay)
}

fn report_local_time(utc: SYSTEMTIME) -> UiResult<SYSTEMTIME> {
    let mut zone = DYNAMIC_TIME_ZONE_INFORMATION::default();
    let mut local = SYSTEMTIME::default();
    if unsafe { GetDynamicTimeZoneInformation(&mut zone) } == u32::MAX
        || unsafe { SystemTimeToTzSpecificLocalTimeEx(&zone, &utc, &mut local) } == 0
        || local.wYear > 9999
    {
        return Err("无法将截图时间转换为本机日期。".into());
    }
    Ok(local)
}

fn systemtime_from_unix_millis(millis: u64) -> UiResult<SYSTEMTIME> {
    const FILETIME_UNIX_EPOCH: u64 = 116_444_736_000_000_000;
    let ticks = millis
        .checked_mul(10_000)
        .and_then(|value| value.checked_add(FILETIME_UNIX_EPOCH))
        .ok_or("截图时间超出可核验范围。")?;
    let raw = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    if unsafe { FileTimeToSystemTime(&raw, &mut utc) } == 0 || utc.wYear > 9999 {
        return Err("截图时间超出可核验范围。".into());
    }
    Ok(utc)
}

pub(crate) fn capture_report_time() -> Option<u64> {
    u64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()?
            .as_millis(),
    )
    .ok()
}

fn enqueue_confirmed_capture_report(
    queue: &ReportQueue,
    originals: &[&Asset],
    utc: SYSTEMTIME,
    report_enabled: impl Fn() -> bool,
    confirm_target: impl FnOnce(&CaptureDailyPlan) -> bool,
) -> UiResult<Option<ReportJob>> {
    if !report_enabled() {
        return Ok(None);
    }
    let plan = || {
        let local = report_local_time(utc)?;
        queue
            .plan_capture_daily(originals, &report_day(local), &legacy_report_name(local))
            .map_err(|error| error.to_string())
    };
    let approved = plan()?;
    if !confirm_target(&approved) || !report_enabled() {
        return Ok(None);
    }
    if plan()? != approved {
        return Err("截图日期或日报目标已更改。请重新核对。".into());
    }
    let items = originals
        .iter()
        .map(|asset| ReportInput::Original {
            asset_id: asset.id.clone(),
            caption: asset.context.clone(),
        })
        .collect::<Vec<_>>();
    queue
        .enqueue_capture_daily(&items, &approved, ReportLayout::Inline, "")
        .map(Some)
        .map_err(|error| error.to_string())
}

pub(crate) fn offer_daily_after_capture(
    app: &AppHandle,
    window: &WebviewWindow,
    originals: &[&Asset],
    captured_at: Option<u64>,
) {
    let report_enabled = || crate::chrome::offer_daily_report(app);
    if window.label() != "main" || !report_enabled() {
        return;
    }
    let result = (|| {
        let captured_at = captured_at.ok_or("缺少可核对的截图时间。")?;
        let utc = systemtime_from_unix_millis(captured_at)?;
        let queue = queue(app)?;
        enqueue_confirmed_capture_report(&queue, originals, utc, report_enabled, |plan| {
            let action = match plan.mode() {
                ReportMode::Create => "创建",
                ReportMode::Append => "追加",
            };
            confirm(
                window,
                "确认本次截图日报",
                format!(
                    "本地截图日期：{}\n{} 张原图 · {}到：{}\n确认只排队。执行 Word 需另行确认。",
                    plan.day(),
                    originals.len(),
                    action,
                    plan.path().display(),
                ),
            )
        })
    })();
    let notice = match result {
        Ok(Some(job)) => format!("本次截图已排入日报：{}。", file_label(&job.target)),
        Ok(None) => "已取消本次截图的日报排队。".to_owned(),
        Err(error) => format!("原图已保存。未排入日报：{error}"),
    };
    publish_capture_daily_notice(app, notice);
}

pub(crate) fn publish_capture_daily_notice(app: &AppHandle, message: String) {
    let _ = app.emit_to(
        EventTarget::webview_window("main"),
        CAPTURE_DAILY_EVENT,
        message,
    );
}

fn verify_legacy_automatic_name(app: &AppHandle, source: &LegacySettingsSource) -> UiResult<()> {
    let reviewed = app
        .state::<Project>()
        .workspace
        .preview_legacy_settings(source)
        .map_err(|error| error.to_string())?;
    if !reviewed.word_report_automatic_name {
        return Err("归档没有明确的旧版自动报告模式。请重新预览。".into());
    }
    Ok(())
}

fn choose(window: &WebviewWindow, title: &str, mode: ReportMode, default: &str) -> Option<PathBuf> {
    let dialog = FileDialog::new()
        .set_parent(window)
        .set_title(title)
        .add_filter("Word 文档", &["docx"])
        .set_file_name(default);

    match mode {
        ReportMode::Append => dialog.pick_file(),
        ReportMode::Create => dialog.save_file(),
    }
}

fn confirm(window: &WebviewWindow, title: &str, summary: String) -> bool {
    MessageDialog::new()
        .set_parent(window)
        .set_title(title)
        .set_description(summary)
        .set_buttons(MessageButtons::YesNo)
        .show()
        == MessageDialogResult::Yes
}

fn queue(app: &AppHandle) -> UiResult<ReportQueue> {
    app.state::<Project>()
        .workspace
        .report_queue()
        .map_err(|error| error.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportRow {
    id: String,
    state: ReportState,
    file_name: String,
    mode: ReportMode,
    item_count: usize,
    created_at_unix_ms: u64,
    backup_name: Option<String>,
    archived: bool,
}

fn row(status: ReportStatus) -> ReportRow {
    let backup_name = matches!(
        status.state,
        ReportState::Committed | ReportState::Uncertain
    )
    .then(|| status.job.backup_name())
    .flatten();
    ReportRow {
        file_name: file_label(&status.job.target),
        id: status.job.id,
        state: status.state,
        mode: status.job.mode,
        item_count: status.job.items.len().max(1),
        created_at_unix_ms: status.job.created_at_unix_ms,
        backup_name,
        archived: status.archived,
    }
}

#[tauri::command]
pub async fn report_list(app: AppHandle, include_archived: bool) -> UiResult<Vec<ReportRow>> {
    background(move || {
        queue(&app)?
            .list()
            .map(|states| {
                states
                    .into_iter()
                    .rev()
                    .filter(|status| include_archived || !status.archived)
                    .map(row)
                    .collect()
            })
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn report_disposition(
    app: AppHandle,
    window: WebviewWindow,
    id: String,
    archive: bool,
) -> UiResult<bool> {
    background(move || {
        let queue = queue(&app)?;
        let status = queue.status(&id).map_err(|error| error.to_string())?;
        let action = if archive {
            "归档报告记录"
        } else {
            "取消排队报告"
        };
        if !confirm(
            &window,
            action,
            format!("{}：{}", action, file_label(&status.job.target)),
        ) {
            return Ok(false);
        }
        let result = if archive {
            queue.archive(&id)
        } else {
            queue.cancel(&id)
        };
        result.map(|()| true).map_err(|error| error.to_string())
    })
    .await
}

fn enqueue_legacy_daily_route(
    app: &AppHandle,
    window: &WebviewWindow,
    items: &[ReportInput],
    layout: ReportLayout,
    heading: &str,
) -> UiResult<Option<ReportJob>> {
    let [ReportInput::Original { asset_id, .. }] = items else {
        return Err("旧版自动日报仅适用于一张已核验的归档原图。".into());
    };
    let review = archived_report_date(app, items)?;
    let Some(manifest) = FileDialog::new()
        .set_parent(window)
        .set_title("选择导入时使用的旧版截图批次清单")
        .add_filter("旧版批次清单", &["json"])
        .pick_file()
    else {
        return Ok(None);
    };

    let queue = queue(app)?;
    let plan = || {
        queue
            .plan_legacy_daily(
                asset_id,
                &manifest,
                &review.source,
                &review.local_day,
                &review.filename,
            )
            .map_err(|error| error.to_string())
    };
    let approved = plan()?;
    let action = match approved.mode() {
        ReportMode::Create => "创建",
        ReportMode::Append => "追加",
    };
    if !confirm(
        window,
        "确认旧版自动日报目标",
        format!(
            "本地截图日期：{}\n{}到：{}\n确认仅将报告加入队列。执行仍需再次选择目标并确认。",
            approved.day(),
            action,
            approved.path().display()
        ),
    ) {
        return Ok(None);
    }
    if archived_report_date(app, items)? != review || plan()? != approved {
        return Err("原图、截图根目录或日报目标已更改。请重新核对。".into());
    }

    queue
        .enqueue_legacy_daily(items, &approved, layout, heading)
        .map(Some)
        .map_err(|error| error.to_string())
}

fn queued_row(job: ReportJob) -> ReportRow {
    row(ReportStatus {
        job,
        state: ReportState::Queued,
        commit: None,
        archived: false,
    })
}

#[tauri::command]
pub async fn report_enqueue(
    app: AppHandle,
    window: WebviewWindow,
    mode: ReportMode,
    layout: ReportLayout,
    heading: String,
    items: Vec<ReportInput>,
    daily_name: Option<String>,
    legacy_automatic_source: Option<LegacySettingsSource>,
    use_archived_batch_date: Option<bool>,
    use_legacy_daily_route: Option<bool>,
) -> UiResult<Option<ReportRow>> {
    background(move || {
        if items.is_empty() || items.len() > 16 {
            return Err("请选择 1 至 16 项报告图像。".into());
        }
        if use_legacy_daily_route.unwrap_or(false) {
            if window.label() != "main"
                || daily_name.is_some()
                || legacy_automatic_source.is_some()
                || use_archived_batch_date.unwrap_or(false)
            {
                return Err("请选择一种日报日期与目标来源。".into());
            }
            return enqueue_legacy_daily_route(&app, &window, &items, layout, &heading)
                .map(|job| job.map(queued_row));
        }
        let archived = if use_archived_batch_date.unwrap_or(false) {
            if window.label() != "main" || daily_name.is_some() || legacy_automatic_source.is_some()
            {
                return Err("请选择一种日报日期来源。".into());
            }
            Some(archived_report_date(&app, &items)?)
        } else {
            None
        };
        let legacy_name = if let Some(source) = &legacy_automatic_source {
            if window.label() != "main" || mode != ReportMode::Create || daily_name.is_some() {
                return Err("旧版文件名建议仅适用于工作台创建单独的 DOCX。".into());
            }
            verify_legacy_automatic_name(&app, source)?;
            let mut local = SYSTEMTIME::default();
            // GetLocalTime writes a calendar value in the machine’s current local time zone.
            unsafe { GetLocalTime(&mut local) };
            Some(legacy_report_name(local))
        } else {
            None
        };
        let queue = queue(&app)?;
        let date = daily_name
            .as_deref()
            .map(|name| daily_date(name).ok_or(String::from("无效的每日报告日期。")))
            .transpose()?;
        let date = archived
            .as_ref()
            .map(|review| review.local_day.as_str())
            .or(date);
        let route = date
            .map(|day| queue.daily_target(day))
            .transpose()
            .map_err(|error| error.to_string())?
            .flatten();
        let known_target = route.as_ref().map(|(path, _)| path.as_path());
        let mode = route.as_ref().map(|(_, mode)| *mode).unwrap_or(mode);
        let suggested = known_target.map(file_label);
        let name = suggested
            .as_deref()
            .or(archived.as_ref().map(|review| review.filename.as_str()))
            .or(daily_name.as_deref())
            .or(legacy_name.as_deref())
            .unwrap_or("AITSnap.docx");
        let title = archived
            .as_ref()
            .map(|review| format!("选择本机 Word 报告 · 旧批次日期 {}", review.local_day));
        let Some(path) = choose(
            &window,
            title.as_deref().unwrap_or("选择本机 Word 报告"),
            mode,
            name,
        ) else {
            return Ok(None);
        };
        if let Some(source) = &legacy_automatic_source {
            verify_legacy_automatic_name(&app, source)?;
        }
        let job = if let Some(review) = &archived {
            if &archived_report_date(&app, &items)? != review {
                return Err("旧批次日期或归档原图已更改。请重新核对选择。".into());
            }
            queue.enqueue_daily_items_for_date(
                &items,
                &path,
                mode,
                layout,
                &heading,
                DailyReportDate {
                    day: &review.local_day,
                    original_sha256: Some(&review.source.asset_sha256),
                },
            )
        } else if let Some(day) = date {
            queue.enqueue_daily_items(&items, &path, mode, layout, &heading, day)
        } else {
            queue.enqueue_items(&items, path, mode, layout, &heading)
        }
        .map_err(|error| error.to_string())?;
        Ok(Some(queued_row(job)))
    })
    .await
}

#[tauri::command]
pub async fn report_execute(
    app: AppHandle,
    window: WebviewWindow,
    id: String,
) -> UiResult<Option<ReportRow>> {
    background(move || {
        let queue = queue(&app)?;
        let status = queue.status(&id).map_err(|error| error.to_string())?;
        if status.state != ReportState::Queued {
            return Err("只有排队中的报告可以执行。".into());
        }
        let name = file_label(&status.job.target);
        let Some(chosen) = choose(&window, "重新选择排队时的 DOCX", status.job.mode, &name)
        else {
            return Ok(None);
        };
        if !confirm(
            &window,
            "确认运行 Word 报告",
            format!(
                "请确认本机目标：{}\n队列将使用收录的图像。追加时会保存原文档恢复副本。",
                file_label(&chosen)
            ),
        ) {
            return Ok(None);
        }
        queue
            .execute_selected(
                &id,
                &chosen,
                &mut StaAdapter {
                    scratch_parent: queue.staging_parent(),
                },
            )
            .map(row)
            .map(Some)
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn report_inspect(
    app: AppHandle,
    window: WebviewWindow,
    id: String,
) -> UiResult<Option<ReportRow>> {
    background(move || {
        let queue = queue(&app)?;
        let status = queue.status(&id).map_err(|error| error.to_string())?;
        if status.state != ReportState::Uncertain {
            return Err("只有待核对的报告可以检查保存标记。".into());
        }
        let Some(chosen) = choose(
            &window,
            "选择同一份 DOCX 供只读核对",
            ReportMode::Append,
            &file_label(&status.job.target),
        ) else {
            return Ok(None);
        };
        queue
            .resolve(
                &id,
                &chosen,
                &mut StaAdapter {
                    scratch_parent: queue.staging_parent(),
                },
            )
            .map(row)
            .map(Some)
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn report_restore(
    app: AppHandle,
    window: WebviewWindow,
    id: String,
) -> UiResult<Option<ReportRow>> {
    background(move || {
        let queue = queue(&app)?;
        let status = queue.status(&id).map_err(|error| error.to_string())?;
        if status.state != ReportState::Uncertain || status.job.mode != ReportMode::Append {
            return Err("只有待核对的追加报告可以恢复原件。".into());
        }
        let Some(chosen) = choose(
            &window,
            "选择排队时的原 DOCX 路径",
            ReportMode::Create,
            &file_label(&status.job.target),
        ) else {
            return Ok(None);
        };
        if !confirm(
            &window,
            "确认核验 Word 报告",
            format!(
                "目标：{}。应用会核验已在原处的原件，或在目标名空缺时恢复已核验的原件。",
                file_label(&chosen)
            ),
        ) {
            return Ok(None);
        }
        queue
            .restore_original(&id, &chosen)
            .map(row)
            .map(Some)
            .map_err(|error| error.to_string())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_suggestion_is_only_a_date_filename() {
        assert_eq!(daily_date("AITSnap-2026-12-01.docx"), Some("2026-12-01"));
        for name in [
            "../AITSnap-2026-12-01.docx",
            "AITSnap-2026-12-01.docm",
            "AITSnap-2026-12-01.docx/extra",
        ] {
            assert_eq!(daily_date(name), None);
        }
    }

    #[test]
    fn archived_report_time_requires_exact_qt_utc_and_a_real_calendar_instant() {
        let time = archived_utc_time("2024-02-29T23:59:58.007Z").unwrap();
        assert_eq!((time.wYear, time.wMonth, time.wDay), (2024, 2, 29));
        assert_eq!(
            (time.wHour, time.wMinute, time.wSecond, time.wMilliseconds),
            (23, 59, 58, 7)
        );
        for invalid in [
            "2023-02-29T23:59:58.007Z",
            "2024-02-29T24:00:00.000Z",
            "2024-02-29T23:59:58.007",
            "2024-02-29T23:59:58Z",
            "2024-02-29T23:59:58.007+00:00",
        ] {
            assert!(archived_utc_time(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn legacy_report_name_is_a_basename_with_local_millisecond_precision() {
        let local = SYSTEMTIME {
            wYear: 2026,
            wMonth: 1,
            wDay: 2,
            wHour: 3,
            wMinute: 4,
            wSecond: 5,
            wMilliseconds: 6,
            ..Default::default()
        };
        let name = legacy_report_name(local);
        assert_eq!(name, "AITSnap-20260102-030405006.docx");
        assert_eq!(Path::new(&name).file_name(), Some(OsStr::new(&name)));
    }

    #[test]
    fn fresh_capture_automatic_route_respects_saved_opt_in_consent_and_recheck() {
        use std::{cell::Cell, fs};

        let fixture = tempfile::tempdir().unwrap();
        let workspace = aitsnap_project_core::Workspace::open(fixture.path()).unwrap();
        let first = workspace
            .ingest_rgba(1, 1, &[1, 2, 3, 255], "first capture")
            .unwrap();
        let second = workspace
            .ingest_rgba(1, 1, &[3, 2, 1, 255], "second capture")
            .unwrap();
        let originals = [&first, &second];
        let queue = workspace.report_queue().unwrap();
        let utc = systemtime_from_unix_millis(1_704_067_200_005).unwrap();
        assert_eq!(
            (utc.wYear, utc.wMonth, utc.wDay, utc.wMilliseconds),
            (2024, 1, 1, 5)
        );

        let enabled = Cell::new(false);
        let checked = || enabled.get();
        assert!(
            enqueue_confirmed_capture_report(&queue, &originals, utc, checked, |_| {
                panic!("disabled captures must not ask for report confirmation");
            })
            .unwrap()
            .is_none()
        );
        enabled.set(true);
        assert!(
            enqueue_confirmed_capture_report(&queue, &originals, utc, checked, |_| false)
                .unwrap()
                .is_none()
        );
        assert!(
            enqueue_confirmed_capture_report(&queue, &originals, utc, checked, |_| {
                enabled.set(false);
                true
            })
            .unwrap()
            .is_none()
        );
        assert!(queue.list().unwrap().is_empty());

        enabled.set(true);
        let local = report_local_time(utc).unwrap();
        let name = legacy_report_name(local);
        let old_file = fixture.path().join(&name);
        let race_file = fixture.path().join(name.replace(".docx", "-1.docx"));
        fs::write(&old_file, b"existing document").unwrap();
        let rejected = enqueue_confirmed_capture_report(&queue, &originals, utc, checked, |plan| {
            assert_eq!(plan.path(), race_file);
            fs::write(plan.path(), b"competing document after prompt").unwrap();
            true
        });
        assert!(rejected.is_err());
        assert!(queue.list().unwrap().is_empty());
        assert_eq!(
            fs::read(&race_file).unwrap(),
            b"competing document after prompt"
        );

        let accepted = enqueue_confirmed_capture_report(&queue, &originals, utc, checked, |plan| {
            assert_eq!(plan.mode(), ReportMode::Create);
            assert_eq!(
                plan.path(),
                fixture.path().join(name.replace(".docx", "-2.docx"))
            );
            true
        })
        .unwrap()
        .unwrap();
        assert_eq!(
            accepted.daily_date.as_deref(),
            Some(report_day(local).as_str())
        );
        assert!(accepted.daily_capture_root.is_some());
        assert_eq!(
            accepted.items[0].asset_id.as_deref(),
            Some(first.id.as_str())
        );
        assert_eq!(
            accepted.items[1].asset_id.as_deref(),
            Some(second.id.as_str())
        );
        assert!(!accepted.target.exists());
        assert_eq!(queue.list().unwrap().len(), 1);
        assert_eq!(fs::read(&old_file).unwrap(), b"existing document");
        assert!(systemtime_from_unix_millis(u64::MAX).is_err());
    }

    #[test]
    fn preflight_sharing_error_is_retryable() {
        let simulated = ProjectError::Io(std::io::Error::from_raw_os_error(32));
        assert_eq!(preflight_file_error(simulated), WordPreflightFailure::Busy);
    }
}
