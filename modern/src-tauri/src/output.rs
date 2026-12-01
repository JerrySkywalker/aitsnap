// SPDX-License-Identifier: Apache-2.0

use crate::{Project, UiResult, background};
use aitsnap_project_core::Scene;
use tauri::{
    AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent, ipc::Response,
};

pub(crate) const SCENE_OUTPUT: &str = "scene-output";
pub(crate) const REGION_OUTPUT: &str = "region-output";
const MAX_OUTPUT_PIXELS: u64 = 2_097_152;

#[derive(Clone, Copy)]
struct ViewerSession {
    lifetime: u32,
    epoch: u32,
}

#[derive(Default)]
pub(crate) struct SceneOutput {
    revision: u32,
    session: Option<ViewerSession>,
    png: Option<Vec<u8>>,
}

impl SceneOutput {
    fn publish(&mut self, png: Vec<u8>) -> UiResult<u32> {
        self.revision = self.revision.checked_add(1).ok_or("预览窗口版本已用完。")?;
        self.png = Some(png);
        Ok(self.revision)
    }

    fn open(&mut self, png: Vec<u8>) -> UiResult<ViewerSession> {
        let revision = self.publish(png)?;
        let session = ViewerSession {
            lifetime: revision,
            epoch: revision,
        };
        self.session = Some(session);
        Ok(session)
    }

    fn reopen(&mut self, png: Vec<u8>) -> UiResult<u32> {
        let mut session = self.session.ok_or("场景预览正在关闭。")?;
        session.epoch = self.publish(png)?;
        self.session = Some(session);
        Ok(session.epoch)
    }

    fn accepts(&self, epoch: u32) -> bool {
        self.session.is_some_and(|session| session.epoch == epoch)
    }

    fn update(&mut self, epoch: u32, png: Vec<u8>) -> UiResult<bool> {
        if !self.accepts(epoch) {
            return Ok(false);
        }
        self.publish(png)?;
        Ok(true)
    }

    fn clear(&mut self, lifetime: u32) {
        if self
            .session
            .is_some_and(|session| session.lifetime == lifetime)
        {
            self.session = None;
            self.png = None;
        }
    }

    fn frame(&self, previous: u32) -> UiResult<Vec<u8>> {
        let png = self.png.as_ref().ok_or("预览窗口已关闭。")?;
        if self.revision == previous {
            return Ok(Vec::new());
        }
        let mut data = Vec::with_capacity(png.len() + 4);
        data.extend_from_slice(&self.revision.to_le_bytes());
        data.extend_from_slice(png);
        Ok(data)
    }
}

pub(crate) fn create_window(
    app: &AppHandle,
    owner: &WebviewWindow,
    label: &'static str,
    title: &'static str,
) -> UiResult<WebviewWindow> {
    let position = owner.outer_position().map_err(|_| "无法核对工作台位置。")?;
    let url = WebviewUrl::App(format!("index.html?output={label}").into());
    let viewer = WebviewWindowBuilder::new(app, label, url)
        .title(title)
        .inner_size(480.0, 360.0)
        .min_inner_size(280.0, 180.0)
        .visible(false)
        .build()
        .map_err(|_| "无法创建独立预览窗口。")?;
    if viewer.set_position(position).is_err() {
        let _ = viewer.close();
        return Err("无法定位独立预览窗口。".into());
    }
    Ok(viewer)
}

fn accepts_pending_update(output: &std::sync::Mutex<SceneOutput>, epoch: u32) -> UiResult<bool> {
    Ok(output
        .lock()
        .map_err(|_| "场景预览不可用。")?
        .accepts(epoch))
}

fn render(state: &Project, scene: &Scene) -> UiResult<Vec<u8>> {
    if u64::from(scene.width) * u64::from(scene.height) > MAX_OUTPUT_PIXELS {
        return Err("独立场景预览限 2,097,152 像素。可另行导出大图。".into());
    }
    state
        .workspace
        .render_png(scene)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn open_scene_output(
    app: AppHandle,
    window: WebviewWindow,
    scene: Scene,
) -> UiResult<u32> {
    background(move || {
        if window.label() != "main" {
            return Err("仅工作台可打开预览窗口。".into());
        }
        let state = app.state::<Project>();
        let _capture = state
            .capture
            .try_lock()
            .map_err(|_| "已有截图操作正在进行。")?;
        let png = render(&state, &scene)?;
        if let Some(viewer) = app.get_webview_window(SCENE_OUTPUT) {
            let epoch = state
                .scene_output
                .lock()
                .map_err(|_| "场景预览不可用。")?
                .reopen(png)?;
            viewer.show().map_err(|_| "无法显示场景预览。")?;
            viewer.set_focus().map_err(|_| "无法激活场景预览。")?;
            return Ok(epoch);
        }
        let viewer = create_window(&app, &window, SCENE_OUTPUT, "AITSnap 场景预览")?;
        let session = match state.scene_output.lock() {
            Ok(mut output) => output.open(png),
            Err(_) => Err("场景预览不可用。".into()),
        };
        let session = match session {
            Ok(session) => session,
            Err(error) => {
                let _ = viewer.close();
                return Err(error);
            }
        };
        let owner = app.clone();
        viewer.on_window_event(move |event| {
            if matches!(event, WindowEvent::Destroyed) {
                let handle = owner.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    if let Some(state) = handle.try_state::<Project>()
                        && let Ok(mut output) = state.scene_output.lock()
                    {
                        output.clear(session.lifetime);
                    }
                });
            }
        });
        if viewer.show().and_then(|()| viewer.set_focus()).is_err() {
            let _ = viewer.close();
            return Err("无法显示场景预览。".into());
        }
        Ok(session.epoch)
    })
    .await
}

#[tauri::command]
pub async fn update_scene_output(
    app: AppHandle,
    window: WebviewWindow,
    epoch: u32,
    scene: Scene,
) -> UiResult<bool> {
    background(move || {
        if window.label() != "main" {
            return Err("仅工作台可更新场景预览。".into());
        }
        let state = app.state::<Project>();
        if !accepts_pending_update(&state.scene_output, epoch)?
            || app.get_webview_window(SCENE_OUTPUT).is_none()
        {
            return Ok(false);
        }
        let _capture = state
            .capture
            .try_lock()
            .map_err(|_| "已有截图操作正在进行。")?;
        let png = render(&state, &scene)?;
        let mut output = state.scene_output.lock().map_err(|_| "场景预览不可用。")?;
        output.update(epoch, png)
    })
    .await
}

#[tauri::command]
pub async fn read_scene_output(
    app: AppHandle,
    window: WebviewWindow,
    previous: u32,
) -> UiResult<Response> {
    background(move || {
        if window.label() != SCENE_OUTPUT {
            return Err("窗口无权读取此预览。".into());
        }
        let state = app.state::<Project>();
        let output = state.scene_output.lock().map_err(|_| "场景预览不可用。")?;
        Ok(Response::new(output.frame(previous)?))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuse_rejects_queued_and_in_flight_updates_under_the_old_epoch() {
        let output = std::sync::Mutex::new(SceneOutput::default());
        let first = output.lock().unwrap().open(vec![1]).unwrap();
        assert!(accepts_pending_update(&output, first.epoch).unwrap());

        // Before or during rendering an old update, the workbench opens the
        // same viewer explicitly and publishes a new scene to it.
        let reopened_epoch = output.lock().unwrap().reopen(vec![2]).unwrap();
        assert_ne!(first.epoch, reopened_epoch);
        assert!(!accepts_pending_update(&output, first.epoch).unwrap());
        assert!(accepts_pending_update(&output, reopened_epoch).unwrap());
        let mut state = output.lock().unwrap();
        assert!(!state.update(first.epoch, vec![3]).unwrap());
        assert_eq!(state.frame(0).unwrap(), vec![2, 0, 0, 0, 2]);
        assert!(state.update(reopened_epoch, vec![4]).unwrap());
        assert_eq!(state.frame(0).unwrap(), vec![3, 0, 0, 0, 4]);

        // The original Destroyed callback still owns closure of this viewer.
        state.clear(first.lifetime);
        assert!(state.frame(0).is_err());
        assert!(!state.accepts(reopened_epoch));
    }

    #[test]
    fn queued_update_keeps_its_submitted_generation_through_worker_entry() {
        let output = std::sync::Mutex::new(SceneOutput::default());
        let submitted = output.lock().unwrap().open(vec![1]).unwrap();
        assert!(accepts_pending_update(&output, submitted.epoch).unwrap());

        // Submit for the first viewer, but allow close and reopen before its
        // blocking worker starts. The submitted token must remain unchanged.
        output.lock().unwrap().clear(submitted.lifetime);
        assert!(!accepts_pending_update(&output, submitted.epoch).unwrap());
        let replacement = output.lock().unwrap().open(vec![2]).unwrap();
        assert_ne!(submitted.epoch, replacement.epoch);
        assert!(!accepts_pending_update(&output, submitted.epoch).unwrap());
        assert!(accepts_pending_update(&output, replacement.epoch).unwrap());
        assert_eq!(
            output.lock().unwrap().frame(0).unwrap(),
            vec![2, 0, 0, 0, 2]
        );
    }

    #[test]
    fn frames_are_generation_bound_and_returned_only_when_changed() {
        let mut output = SceneOutput::default();
        let first = output.open(vec![1, 2, 3]).unwrap();
        assert_eq!(output.frame(0).unwrap(), vec![1, 0, 0, 0, 1, 2, 3]);
        assert!(output.frame(1).unwrap().is_empty());
        assert!(output.update(first.epoch, vec![4, 5]).unwrap());
        assert_eq!(output.frame(1).unwrap(), vec![2, 0, 0, 0, 4, 5]);
        // Destruction and an older render can complete after replacement.
        let second = output.open(vec![6]).unwrap();
        assert_ne!(first.lifetime, second.lifetime);
        output.clear(first.lifetime);
        assert!(!output.update(first.epoch, vec![7]).unwrap());
        assert_eq!(output.frame(0).unwrap(), vec![3, 0, 0, 0, 6]);
        output.clear(second.lifetime);
        assert!(output.frame(0).is_err());
    }
}
