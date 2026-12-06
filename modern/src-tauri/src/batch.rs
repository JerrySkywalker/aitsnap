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
    background(move || capture_batch_inner(&app, &window, request, || true)).await
}

pub(crate) fn capture_with_shortcut(
    app: &AppHandle,
    window: &WebviewWindow,
    profile_id: &str,
    route: Route,
    copy_index: Option<usize>,
    still_authorized: impl Fn() -> bool,
) -> UiResult<Option<BatchResult>> {
    let state = app.state::<Project>();
    let profile = state
        .workspace
        .load_capture_profile(profile_id)
        .map_err(|error| error.to_string())?;
    let current = aitsnap_capture_core::displays().map_err(|error| error.to_string())?;
    let mut request = shortcut_request(profile, &current, route, copy_index)?;
    request.layout_epoch = state
        .layout
        .lock()
        .map_err(|_| "显示布局当前不可用。")?
        .update(current)
        .map_err(|error| error.to_string())?;
    capture_batch_inner(app, window, request, still_authorized)
}

fn shortcut_request(
    profile: CaptureProfile,
    current: &[aitsnap_capture_core::Display],
    route: Route,
    copy_index: Option<usize>,
) -> UiResult<BatchRequest> {
    if !profile.matches_displays(current) {
        return Err("显示布局已变化。请在工作台重新核对并保存采集配置。".into());
    }
    if route.copies()
        && !copy_index
            .and_then(|index| profile.regions.get(index))
            .is_some_and(|region| region.enabled)
    {
        return Err("请为热键选择固定且已启用的复制区域。".into());
    }
    Ok(BatchRequest {
        regions: profile.regions,
        context: String::new(),
        layout_epoch: 0,
        copy_index,
        route,
    })
}

impl BatchResult {
    pub(crate) fn shortcut_notice(&self) -> String {
        let saved = self
            .regions
            .iter()
            .filter(|region| region.asset.is_some())
            .count();
        let copied = self.regions.iter().any(|region| region.copied);
        let failed = self
            .regions
            .iter()
            .filter(|region| region.save_error.is_some() || region.copy_error.is_some())
            .count();
        let receipt = if self.receipt_error.is_some() {
            "，批次记录未完成"
        } else {
            ""
        };
        format!(
            "热键采集完成。保存 {saved} 项，复制 {} 项，失败 {failed} 项{receipt}。",
            usize::from(copied)
        )
    }
}

fn capture_batch_inner(
    app: &AppHandle,
    window: &WebviewWindow,
    request: BatchRequest,
    still_authorized: impl Fn() -> bool,
) -> UiResult<Option<BatchResult>> {
    #[cfg(windows)]
    let offer_daily = request.route.saves() && crate::chrome::offer_daily_report(app);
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
    if !still_authorized() {
        return Err("热键状态或采集设置已变化。请重新触发。".into());
    }
    let consent = MessageDialog::new()
        .set_parent(window)
        .set_title("确认批次截取")
        .set_description(description)
        .set_buttons(MessageButtons::YesNo)
        .show();
    if consent != MessageDialogResult::Yes {
        return Ok(None);
    }
    if !still_authorized() {
        return Err("热键状态或采集设置已变化。请重新触发。".into());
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
    let captured = with_hidden_workbench(window, || {
        let start = Instant::now();
        let frames = capture_rects_checked(&rects, &layout).map_err(|error| error.to_string())?;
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
    #[cfg(windows)]
    let captured_at = receipt.requested_at_unix_ms();
    let receipt_error = receipt
        .complete(capture_duration_ms, lineage)
        .err()
        .map(|error| error.to_string());
    #[cfg(windows)]
    if offer_daily {
        let originals = outcomes
            .iter()
            .filter_map(|result| result.asset.as_ref())
            .collect::<Vec<_>>();
        if receipt_error.is_none() && originals.len() == outcomes.len() {
            crate::word_report::offer_daily_after_capture(
                app,
                window,
                &originals,
                Some(captured_at),
            );
        } else {
            crate::word_report::publish_capture_daily_notice(
                app,
                "未排入日报。请核对未保存的原图或未完成的批次记录。".into(),
            );
        }
    }
    Ok(Some(BatchResult {
        batch_id,
        receipt_error,
        capture_duration_ms,
        regions: outcomes,
    }))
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
#[cfg(test)]
mod tests {
    use super::*;
    use aitsnap_capture_core::{Display, Rect};

    #[test]
    fn shortcut_only_accepts_exact_saved_layout_and_fixed_copy_pick() {
        let rect = Rect {
            x: -20,
            y: 0,
            width: 20,
            height: 10,
        };
        let display = Display {
            id: "synthetic-display".into(),
            bounds: rect,
            dpi_x: Some(144),
            dpi_y: Some(144),
            primary: true,
        };
        let profile = CaptureProfile {
            regions: vec![
                CaptureRegion {
                    name: "Saved region".into(),
                    enabled: true,
                    rect,
                },
                CaptureRegion {
                    name: "Disabled".into(),
                    enabled: false,
                    rect,
                },
            ],
            displays: vec![display.clone()],
        };
        assert!(shortcut_request(profile.clone(), &[display.clone()], Route::Save, None).is_ok());
        for copy_index in [None, Some(1), Some(2)] {
            assert!(
                shortcut_request(profile.clone(), &[display.clone()], Route::Copy, copy_index)
                    .is_err()
            );
        }
        let accepted = shortcut_request(
            profile.clone(),
            &[display.clone()],
            Route::SaveAndCopy,
            Some(0),
        )
        .unwrap();
        assert_eq!(accepted.copy_index, Some(0));
        assert_eq!(accepted.route, Route::SaveAndCopy);
        assert!(
            shortcut_request(
                profile,
                &[Display {
                    dpi_x: Some(96),
                    ..display
                }],
                Route::Save,
                None
            )
            .is_err()
        );
    }
}
