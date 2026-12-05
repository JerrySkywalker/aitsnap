// SPDX-License-Identifier: Apache-2.0

use crate::{Project, UiResult, background, output};
use aitsnap_capture_core::{Rect, capture_rect_checked};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult};
use serde::{Deserialize, Serialize};
use std::{
    sync::TryLockError,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, WebviewWindow, WindowEvent, ipc::Response};

const MAX_PREVIEW_PIXELS: u64 = 1_048_576;
const MAX_SESSION: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewRate {
    Low,
    #[default]
    Standard,
    Smooth,
}

impl PreviewRate {
    fn fps(self) -> u32 {
        match self {
            Self::Low => 1,
            Self::Standard => 2,
            Self::Smooth => 5,
        }
    }

    fn interval(self) -> Duration {
        Duration::from_millis(1000 / u64::from(self.fps()))
    }
}

#[derive(Clone, Copy)]
struct Permit {
    id: u32,
    rect: Rect,
    owner: &'static str,
    layout_epoch: u32,
    started: Instant,
    interval: Duration,
    next_frame: Instant,
}

#[derive(Default)]
pub struct LivePreview {
    sequence: u32,
    running: Option<Permit>,
}

impl LivePreview {
    fn start(
        &mut self,
        rect: Rect,
        layout_epoch: u32,
        rate: PreviewRate,
        owner: &'static str,
        now: Instant,
    ) -> UiResult<u32> {
        self.sequence = self.sequence.checked_add(1).ok_or("实时预览会话已用完。")?;
        self.running = Some(Permit {
            id: self.sequence,
            rect,
            owner,
            layout_epoch,
            started: now,
            interval: rate.interval(),
            next_frame: now,
        });
        Ok(self.sequence)
    }

    fn stop(&mut self, id: u32) {
        if self.running.is_some_and(|permit| permit.id == id) {
            self.running = None;
        }
    }

    fn step(&mut self, id: u32, owner: &str, now: Instant) -> UiResult<Option<Permit>> {
        let offset = self
            .running
            .as_mut()
            .filter(|permit| permit.id == id && permit.owner == owner)
            .ok_or("实时预览已结束，请重新确认区域。")?;
        if now.duration_since(offset.started) >= MAX_SESSION {
            self.running = None;
            return Err("实时预览已到时，请重新确认区域。".into());
        }
        if now < offset.next_frame {
            return Ok(None);
        }
        offset.next_frame = now + offset.interval;
        Ok(Some(*offset))
    }
}

fn overlaps(a: Rect, b: Rect) -> bool {
    let right = |rect: Rect| i64::from(rect.x) + i64::from(rect.width);
    let bottom = |rect: Rect| i64::from(rect.y) + i64::from(rect.height);
    i64::from(a.x) < right(b)
        && i64::from(b.x) < right(a)
        && i64::from(a.y) < bottom(b)
        && i64::from(b.y) < bottom(a)
}

fn verify_window(window: &WebviewWindow, selected: Rect) -> UiResult<()> {
    if !window.is_focused().map_err(|_| "无法核对工作台焦点。")? {
        return Err("工作台失去焦点，实时预览已停止。".into());
    }
    // Guard all of this app's surfaces. The preview must not sample itself or
    // another AITSnap window if it is moved over the approved capture area.
    for other in window.app_handle().webview_windows().values() {
        if !other.is_visible().map_err(|_| "无法核对预览窗口状态。")?
            || other.is_minimized().map_err(|_| "无法核对预览窗口状态。")?
        {
            continue;
        }
        let position = other
            .outer_position()
            .map_err(|_| "无法核对预览窗口坐标。")?;
        let dimensions = other.outer_size().map_err(|_| "无法核对预览窗口尺寸。")?;
        let bounds = Rect {
            x: position.x,
            y: position.y,
            width: dimensions.width,
            height: dimensions.height,
        };
        if overlaps(selected, bounds) {
            return Err("先将 AITSnap 窗口移到所选预览区域外。".into());
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn start_live_preview(
    app: AppHandle,
    window: WebviewWindow,
    rect: Rect,
    layout_epoch: u32,
    rate: Option<PreviewRate>,
    detached: Option<bool>,
) -> UiResult<Option<u32>> {
    background(move || {
        if window.label() != "main" {
            return Err("仅工作台可启动屏幕预览。".into());
        }
        if rect.width == 0
            || rect.height == 0
            || u64::from(rect.width) * u64::from(rect.height) > MAX_PREVIEW_PIXELS
        {
            return Err("请选择不超过 1,048,576 物理像素的预览区域。".into());
        }
        let state = app.state::<Project>();
        let _choice = state.capture.try_lock().map_err(|_| "已有截图操作正在进行。")?;
        if app.get_webview_window(output::REGION_OUTPUT).is_some() {
            return Err("请关闭已有的独立区域预览。".into());
        }
        {
            let layout = state.layout.lock().map_err(|_| "显示布局当前不可用。")?;
            layout
                .for_selection(layout_epoch)
                .map_err(|error| error.to_string())?;
        }
        verify_window(&window, rect)?;
        let rate = rate.unwrap_or_default();
        let detached = detached.unwrap_or(false);
        let surface = if detached { "独立窗口" } else { "工作台" };
        let accepted = MessageDialog::new()
            .set_parent(&window)
            .set_title("确认实时预览")
            .set_description(format!(
                "在{}实时读取所选屏幕区域，最多 2 分钟，每秒最多 {} 帧。位置 ({}, {})，大小 {} × {} 物理像素。",
                surface, rate.fps(), rect.x, rect.y, rect.width, rect.height
            ))
            .set_buttons(MessageButtons::YesNo)
            .show()
            == MessageDialogResult::Yes;
        if !accepted {
            return Ok(None);
        }
        let owner = if detached { output::REGION_OUTPUT } else { "main" };
        let id = state.preview.lock().map_err(|_| "实时预览当前不可用。")?
            .start(rect, layout_epoch, rate, owner, Instant::now())?;
        if !detached {
            return Ok(Some(id));
        }
        let viewer = match output::create_window(&app, &window, owner, "AITSnap 区域实时预览") {
            Ok(viewer) => viewer,
            Err(error) => {
                state.preview.lock().map_err(|_| "实时预览当前不可用。")?.stop(id);
                return Err(error);
            }
        };
        let handle = app.clone();
        viewer.on_window_event(move |event| {
            if matches!(event, WindowEvent::Destroyed) {
                let app = handle.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    if let Some(state) = app.try_state::<Project>()
                        && let Ok(mut preview) = state.preview.lock()
                    {
                        preview.stop(id);
                    }
                });
            }
        });
        if viewer.show().and_then(|()| viewer.set_focus()).is_err() {
            let _ = viewer.close();
            state.preview.lock().map_err(|_| "实时预览当前不可用。")?.stop(id);
            return Err("无法显示独立区域预览。".into());
        }
        Ok(Some(id))
    })
    .await
}

#[tauri::command]
pub async fn read_live_preview(
    app: AppHandle,
    window: WebviewWindow,
    id: u32,
) -> UiResult<Response> {
    background(move || {
        let state = app.state::<Project>();
        let _capture_gate = match state.capture.try_lock() {
            Ok(gate) => gate,
            Err(TryLockError::WouldBlock) => return Ok(Response::new(Vec::<u8>::new())),
            Err(TryLockError::Poisoned(_)) => return Err("截图当前不可用。".into()),
        };
        let mut live = state.preview.lock().map_err(|_| "实时预览当前不可用。")?;
        let Some(permit) = live.step(id, window.label(), Instant::now())? else {
            return Ok(Response::new(Vec::<u8>::new()));
        };
        let result = (|| {
            verify_window(&window, permit.rect)?;
            let current = state
                .layout
                .lock()
                .map_err(|_| "显示布局当前不可用。")?
                .for_selection(permit.layout_epoch)
                .map_err(|error| error.to_string())?
                .to_vec();
            let frame =
                capture_rect_checked(permit.rect, &current).map_err(|error| error.to_string())?;
            verify_window(&window, permit.rect)?;
            Ok(Response::new(frame.rgba().to_vec()))
        })();
        if result.is_err() {
            live.stop(id);
        }
        result
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegionOutputInfo {
    id: u32,
    width: u32,
    height: u32,
    interval_ms: u64,
}

#[tauri::command]
pub async fn region_output_info(
    app: AppHandle,
    window: WebviewWindow,
) -> UiResult<RegionOutputInfo> {
    background(move || {
        if window.label() != output::REGION_OUTPUT {
            return Err("窗口无权读取此预览。".into());
        }
        let state = app.state::<Project>();
        let preview = state.preview.lock().map_err(|_| "实时预览当前不可用。")?;
        let permit = preview
            .running
            .filter(|permit| permit.owner == output::REGION_OUTPUT)
            .ok_or("区域预览已结束。")?;
        Ok(RegionOutputInfo {
            id: permit.id,
            width: permit.rect.width,
            height: permit.rect.height,
            interval_ms: permit.interval.as_millis() as u64,
        })
    })
    .await
}

#[tauri::command]
pub async fn stop_live_preview(app: AppHandle, window: WebviewWindow, id: u32) -> UiResult<()> {
    background(move || {
        let state = app.state::<Project>();
        let mut preview = state.preview.lock().map_err(|_| "实时预览当前不可用。")?;
        if preview
            .running
            .is_some_and(|permit| permit.id == id && permit.owner == window.label())
        {
            preview.stop(id);
        }
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_preview_has_one_bounded_current_authorization() {
        let mut preview = LivePreview::default();
        let now = Instant::now();
        let rect = Rect {
            x: -850,
            y: 20,
            width: 400,
            height: 80,
        };
        let interval = PreviewRate::Standard.interval();
        let first = preview
            .start(rect, 10, PreviewRate::Standard, "main", now)
            .unwrap();
        assert_eq!(
            preview.step(first, "main", now).unwrap().unwrap().rect,
            rect
        );
        assert!(
            preview
                .step(first, "main", now + interval / 2)
                .unwrap()
                .is_none()
        );
        assert!(
            preview
                .step(first, "main", now + interval)
                .unwrap()
                .is_some()
        );
        assert!(preview.step(first, "main", now + MAX_SESSION).is_err());
        let next = preview
            .start(rect, 11, PreviewRate::Low, output::REGION_OUTPUT, now)
            .unwrap();
        preview.stop(first);
        assert!(preview.step(next, "main", now).is_err());
        let permit = preview
            .step(next, output::REGION_OUTPUT, now)
            .unwrap()
            .unwrap();
        assert_eq!(permit.layout_epoch, 11);
        assert_eq!(permit.interval, Duration::from_secs(1));
        assert_eq!(PreviewRate::Smooth.interval(), Duration::from_millis(200));
        preview.stop(next);
        assert!(preview.step(next, output::REGION_OUTPUT, now).is_err());
    }

    #[test]
    fn preview_rejects_physical_overlap_with_its_own_window() {
        let window = Rect {
            x: -400,
            y: 0,
            width: 400,
            height: 200,
        };
        let outside = Rect {
            x: -800,
            y: 20,
            width: 400,
            height: 180,
        };
        assert!(!overlaps(window, outside));
        assert!(overlaps(window, Rect { x: -799, ..outside }));
    }
}
