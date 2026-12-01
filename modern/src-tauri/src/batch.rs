// SPDX-License-Identifier: Apache-2.0

use crate::{LatestCapture, Project, UiResult, background, with_hidden_workbench};
use aitsnap_capture_core::{capture_rects_checked, copy_to_clipboard};
use aitsnap_project_core::{
    Asset, CaptureBatchFrame, CaptureBatchRoute as Route, CaptureBatchSummary, CaptureProfile,
    CaptureProfileRevision, CaptureRegion,
};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Instant};
use tauri::{AppHandle, Manager, WebviewWindow};

const MAX_BATCH_REGIONS: usize = 16;

fn consent_label(route: Route) -> &'static str {
    match route {
        Route::Save => "保存原图",
        Route::Copy => "复制一张原图",
        Route::SaveAndCopy => "保存原图并复制一张",
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BatchRequest {
    regions: Vec<CaptureRegion>,
    context: String,
    layout_epoch: u32,
    copy_index: Option<usize>,
    route: Route,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RegionResult {
    name: String,
    asset: Option<Asset>,
    copied: bool,
    save_error: Option<String>,
    copy_error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchResult {
    batch_id: String,
    receipt_error: Option<String>,
    capture_duration_ms: u64,
    regions: Vec<RegionResult>,
}

#[tauri::command]
pub async fn capture_batch(
    app: AppHandle,
    window: WebviewWindow,
    request: BatchRequest,
) -> UiResult<Option<BatchResult>> {
    background(move || {
        if request.regions.is_empty()
            || request.regions.len() > MAX_BATCH_REGIONS
            || request.context.chars().count() > 256
            || request
                .context
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            return Err("请选择 1 至 16 个区域，上下文最多 256 个字符。".into());
        }
        let selection = request
            .regions
            .iter()
            .enumerate()
            .filter(|(_, region)| region.enabled)
            .collect::<Vec<_>>();
        if selection.is_empty() {
            return Err("至少启用一个采集区域。".into());
        }
        if request.route.copies()
            && !selection
                .iter()
                .any(|(index, _)| Some(*index) == request.copy_index)
        {
            return Err("请选择一张启用的原图复制。".into());
        }
        let mut selected_names = std::collections::HashSet::new();
        if selection.iter().any(|(_, region)| {
            let name = region.name.trim();
            name.is_empty()
                || name.chars().count() > 60
                || name.chars().any(char::is_control)
                || !selected_names.insert(name)
        }) {
            return Err("启用的区域需要使用不同的名称（最多 60 个字符）。".into());
        }

        let state = app.state::<Project>();
        let _capture_gate = state
            .capture
            .try_lock()
            .map_err(|_| "已有截图操作正在进行。")?;
        let _copy_gate = request
            .route
            .copies()
            .then(|| {
                state
                    .clipboard_copy
                    .try_lock()
                    .map_err(|_| "已有剪贴板操作正在进行。")
            })
            .transpose()?;
        let layout = state
            .layout
            .lock()
            .map_err(|_| "显示布局当前不可用。")?
            .for_selection(request.layout_epoch)
            .map_err(|error| error.to_string())?
            .to_vec();
        let rects = selection
            .iter()
            .map(|(_, region)| region.rect)
            .collect::<Vec<_>>();
        let mut description = format!(
            "{}。请核对每个所选屏幕区域。本机批次记录保留区域位置、摘要和处理结果。\n",
            consent_label(request.route)
        );
        use std::fmt::Write as _;
        for (index, region) in &selection {
            let rect = region.rect;
            let note = if Some(*index) == request.copy_index && request.route.copies() {
                "，复制"
            } else {
                ""
            };
            let _ = writeln!(
                description,
                "{}：({}, {})，{} × {} 物理像素{}",
                region.name.trim(),
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                note
            );
        }
        let consent = MessageDialog::new()
            .set_parent(&window)
            .set_title("确认批次截取")
            .set_description(description)
            .set_buttons(MessageButtons::YesNo)
            .show();
        if consent != MessageDialogResult::Yes {
            return Ok(None);
        }

        let selected = CaptureProfile {
            regions: selection
                .iter()
                .map(|(_, region)| (**region).clone())
                .collect(),
            displays: layout.clone(),
        };
        let copy_region = selection
            .iter()
            .position(|(index, _)| Some(*index) == request.copy_index)
            .filter(|_| request.route.copies());
        let receipt = state
            .workspace
            .begin_capture_batch(selected, request.route, copy_region, &request.context)
            .map_err(|error| error.to_string())?;
        let batch_id = receipt.id().to_owned();
        let captured = with_hidden_workbench(&window, || {
            let start = Instant::now();
            let frames =
                capture_rects_checked(&rects, &layout).map_err(|error| error.to_string())?;
            Ok((
                frames,
                u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
            ))
        });
        let (frames, capture_duration_ms) = match captured {
            Ok((frames, duration)) if frames.len() == selection.len() => (frames, duration),
            failure => {
                let message = failure
                    .err()
                    .unwrap_or_else(|| "截图区域与返回数据不一致。".into());
                return Err(match receipt.fail() {
                    Ok(()) => message,
                    Err(error) => format!("{} 批次记录未完成。{}", message, error),
                });
            }
        };
        let mut lineage = Vec::with_capacity(selection.len());
        let mut outcomes = Vec::with_capacity(selection.len());
        for ((index, region), frame) in selection.into_iter().zip(frames) {
            let mut trace = CaptureBatchFrame::captured(frame.rgba());
            let mut outcome = RegionResult {
                name: region.name.trim().to_owned(),
                asset: None,
                copied: false,
                save_error: None,
                copy_error: None,
            };
            if request.route.copies() && Some(index) == request.copy_index {
                match copy_to_clipboard(&frame) {
                    Ok(()) => outcome.copied = true,
                    Err(error) => outcome.copy_error = Some(error.to_string()),
                }
            }
            if request.route.saves() {
                let context = format!("{} {}", outcome.name, request.context)
                    .trim()
                    .to_owned();
                let rect = frame.rect();
                match state
                    .workspace
                    .ingest_rgba(rect.width, rect.height, frame.rgba(), &context)
                {
                    Ok(asset) => {
                        if let Ok(mut latest) = state.latest.lock() {
                            *latest = Some(LatestCapture {
                                id: asset.id.clone(),
                                frame: Arc::new(frame),
                            });
                        }
                        outcome.asset = Some(asset);
                    }
                    Err(error) => outcome.save_error = Some(error.to_string()),
                }
            }
            trace.copied = outcome.copied;
            trace.asset_id = outcome.asset.as_ref().map(|asset| asset.id.clone());
            lineage.push(trace);
            outcomes.push(outcome);
        }
        let receipt_error = receipt
            .complete(capture_duration_ms, lineage)
            .err()
            .map(|error| error.to_string());
        Ok(Some(BatchResult {
            batch_id,
            receipt_error,
            capture_duration_ms,
            regions: outcomes,
        }))
    })
    .await
}

#[tauri::command]
pub async fn capture_batch_history(app: AppHandle) -> UiResult<Vec<CaptureBatchSummary>> {
    background(move || {
        app.state::<Project>()
            .workspace
            .recent_capture_batches()
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn capture_profiles(app: AppHandle) -> UiResult<Vec<CaptureProfileRevision>> {
    background(move || {
        app.state::<Project>()
            .workspace
            .list_capture_profiles()
            .map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub async fn save_capture_profile(
    app: AppHandle,
    name: String,
    regions: Vec<CaptureRegion>,
    layout_epoch: u32,
) -> UiResult<CaptureProfileRevision> {
    background(move || {
        let state = app.state::<Project>();
        let displays = state
            .layout
            .lock()
            .map_err(|_| "显示布局当前不可用。")?
            .for_selection(layout_epoch)
            .map_err(|error| error.to_string())?
            .to_vec();
        let profile = CaptureProfile { regions, displays };
        state
            .workspace
            .save_capture_profile(&name, profile)
            .map_err(|error| error.to_string())
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenProfile {
    profile: CaptureProfile,
    matches_current_layout: bool,
}

#[tauri::command]
pub async fn open_capture_profile(
    app: AppHandle,
    id: String,
    layout_epoch: u32,
) -> UiResult<OpenProfile> {
    background(move || {
        let state = app.state::<Project>();
        let layout = state.layout.lock().map_err(|_| "显示布局当前不可用。")?;
        let displays = layout
            .for_selection(layout_epoch)
            .map_err(|error| error.to_string())?;
        let profile = state
            .workspace
            .load_capture_profile(&id)
            .map_err(|error| error.to_string())?;
        let matches_current_layout = profile.matches_displays(displays);
        Ok(OpenProfile {
            profile,
            matches_current_layout,
        })
    })
    .await
}
