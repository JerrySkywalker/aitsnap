// SPDX-License-Identifier: Apache-2.0

use crate::{Project, UiResult, background};
use aitsnap_capture_core::{Rect, capture_rect_checked};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult};
use std::{
    sync::TryLockError,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, WebviewWindow, ipc::Response};

const MAX_PREVIEW_PIXELS: u64 = 1_048_576;
const FRAME_INTERVAL: Duration = Duration::from_millis(500);
const MAX_SESSION: Duration = Duration::from_secs(120);

#[derive(Clone, Copy)]
struct Permit {
    id: u32,
    rect: Rect,
    layout_epoch: u32,
    started: Instant,
    next_frame: Instant,
}

#[derive(Default)]
pub struct LivePreview {
    sequence: u32,
    running: Option<Permit>,
}

impl LivePreview {
    fn start(&mut self, rect: Rect, layout_epoch: u32, now: Instant) -> UiResult<u32> {
        self.sequence = self.sequence.checked_add(1).ok_or("实时预览会话已用完。")?;
        self.running = Some(Permit {
            id: self.sequence,
            rect,
            layout_epoch,
            started: now,
            next_frame: now,
        });
        Ok(self.sequence)
    }

    fn stop(&mut self, id: u32) {
        if self.running.is_some_and(|permit| permit.id == id) {
            self.running = None;
        }
    }

    fn step(&mut self, id: u32, now: Instant) -> UiResult<Option<Permit>> {
        let offset = self
            .running
            .as_mut()
            .filter(|permit| permit.id == id)
            .ok_or("实时预览已结束，请重新确认区域。")?;
        if now.duration_since(offset.started) >= MAX_SESSION {
            self.running = None;
            return Err("实时预览已到时，请重新确认区域。".into());
        }
        if now < offset.next_frame {
            return Ok(None);
        }
        offset.next_frame = now + FRAME_INTERVAL;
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
    let position = window
        .outer_position()
        .map_err(|_| "无法核对工作台坐标。")?;
    let dimensions = window.outer_size().map_err(|_| "无法核对工作台尺寸。")?;
    let bounds = Rect {
        x: position.x,
        y: position.y,
        width: dimensions.width,
        height: dimensions.height,
    };
    if overlaps(selected, bounds) {
        return Err("先将工作台移到所选预览区域外。".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn start_live_preview(
    app: AppHandle,
    window: WebviewWindow,
    rect: Rect,
    layout_epoch: u32,
) -> UiResult<Option<u32>> {
    background(move || {
        if rect.width == 0
            || rect.height == 0
            || u64::from(rect.width) * u64::from(rect.height) > MAX_PREVIEW_PIXELS
        {
            return Err("请选择不超过 1,048,576 物理像素的预览区域。".into());
        }
        let state = app.state::<Project>();
        {
            let layout = state.layout.lock().map_err(|_| "显示布局当前不可用。")?;
            layout
                .for_selection(layout_epoch)
                .map_err(|error| error.to_string())?;
        }
        verify_window(&window, rect)?;
        let accepted = MessageDialog::new()
            .set_parent(&window)
            .set_title("确认实时预览")
            .set_description(format!(
                "实时读取所选屏幕区域，最多 2 分钟。位置 ({}, {})，大小 {} × {} 物理像素。",
                rect.x, rect.y, rect.width, rect.height
            ))
            .set_buttons(MessageButtons::YesNo)
            .show()
            == MessageDialogResult::Yes;
        if !accepted {
            return Ok(None);
        }
        let mut live = state.preview.lock().map_err(|_| "实时预览当前不可用。")?;
        live.start(rect, layout_epoch, Instant::now()).map(Some)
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
        let Some(permit) = live.step(id, Instant::now())? else {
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

#[tauri::command]
pub async fn stop_live_preview(app: AppHandle, id: u32) -> UiResult<()> {
    background(move || {
        app.state::<Project>()
            .preview
            .lock()
            .map_err(|_| "实时预览当前不可用。")?
            .stop(id);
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
        let first = preview.start(rect, 10, now).unwrap();
        assert_eq!(preview.step(first, now).unwrap().unwrap().rect, rect);
        assert!(
            preview
                .step(first, now + FRAME_INTERVAL / 2)
                .unwrap()
                .is_none()
        );
        assert!(preview.step(first, now + FRAME_INTERVAL).unwrap().is_some());
        assert!(preview.step(first, now + MAX_SESSION).is_err());
        let next = preview.start(rect, 11, now).unwrap();
        preview.stop(first);
        assert_eq!(preview.step(next, now).unwrap().unwrap().layout_epoch, 11);
        preview.stop(next);
        assert!(preview.step(next, now).is_err());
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
