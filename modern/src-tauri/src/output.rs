// SPDX-License-Identifier: Apache-2.0

use crate::{Project, UiResult, background};
use aitsnap_project_core::Scene;
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, Ordering},
};
use tauri::{
    AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent, ipc::Response,
};

pub(crate) const SCENE_OUTPUT: &str = "scene-output";
pub(crate) const REGION_OUTPUT: &str = "region-output";
const MAX_OUTPUT_PIXELS: u64 = 2_097_152;

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct NativeViewer {
    hwnd: usize,
    owner_thread: u32,
}

#[cfg(windows)]
impl NativeViewer {
    fn read(viewer: &WebviewWindow) -> UiResult<Self> {
        let hwnd = viewer.hwnd().map_err(|_| "无法核对原生预览窗口。")?.0 as usize;
        let owner_thread = Self::owner_thread(hwnd);
        if owner_thread == 0 {
            return Err("原生预览窗口已关闭。".into());
        }
        Ok(Self { hwnd, owner_thread })
    }

    fn owner_thread(hwnd: usize) -> u32 {
        use windows_sys::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow},
        };
        let hwnd = hwnd as HWND;
        let mut owner = 0;
        // These queries only inspect kernel window identity. They do not
        // dispatch WebView calls or process messages while capture is locked.
        let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
        if owner == std::process::id() && unsafe { IsWindow(hwnd) } != 0 {
            thread
        } else {
            0
        }
    }

    fn is_live(self) -> bool {
        Self::owner_thread(self.hwnd) == self.owner_thread
    }
}

#[derive(Default)]
struct ViewerLifetime {
    destroyed: AtomicBool,
    #[cfg(windows)]
    native: Option<NativeViewer>,
}

impl ViewerLifetime {
    fn bind(_viewer: &WebviewWindow) -> UiResult<Self> {
        #[cfg(windows)]
        {
            let native = NativeViewer::read(_viewer)?;
            Ok(Self {
                destroyed: AtomicBool::new(false),
                native: Some(native),
            })
        }
        #[cfg(not(windows))]
        Ok(Self::default())
    }

    fn is_live(&self) -> bool {
        if self.destroyed.load(Ordering::Acquire) {
            return false;
        }
        #[cfg(windows)]
        if self.native.is_some_and(|window| !window.is_live()) {
            return false;
        }
        true
    }

    fn matches_viewer(&self, viewer: &WebviewWindow) -> bool {
        #[cfg(windows)]
        {
            self.native
                .is_some_and(|native| NativeViewer::read(viewer).is_ok_and(|now| now == native))
        }
        #[cfg(not(windows))]
        viewer.is_visible().is_ok()
    }

    fn is_current_viewer(&self, app: &AppHandle) -> bool {
        app.get_webview_window(SCENE_OUTPUT)
            .is_some_and(|viewer| self.matches_viewer(&viewer))
    }

    fn retire(&self) {
        self.destroyed.store(true, Ordering::Release);
    }
}

#[derive(Clone)]
struct ViewerSession {
    lifetime: Arc<ViewerLifetime>,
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

    fn open(&mut self, lifetime: Arc<ViewerLifetime>, png: Vec<u8>) -> UiResult<u32> {
        if !lifetime.is_live() {
            return Err("场景预览已关闭。".into());
        }
        let epoch = self.publish(png)?;
        self.session = Some(ViewerSession { lifetime, epoch });
        Ok(epoch)
    }

    fn reopen(&mut self, observed: &ViewerSession, png: Vec<u8>) -> UiResult<u32> {
        let current = self.session.as_ref().is_some_and(|current| {
            current.epoch == observed.epoch && Arc::ptr_eq(&current.lifetime, &observed.lifetime)
        });
        if !current || !observed.lifetime.is_live() {
            return Err("场景预览已更换。请重新打开。".into());
        }
        let epoch = self.open(observed.lifetime.clone(), png)?;
        if !observed.lifetime.is_live() {
            self.clear(&observed.lifetime);
            return Err("场景预览已关闭。".into());
        }
        Ok(epoch)
    }

    fn accepts(&self, epoch: u32) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.epoch == epoch && session.lifetime.is_live())
    }

    fn update(&mut self, epoch: u32, png: Vec<u8>) -> UiResult<bool> {
        let Some(session) = self
            .session
            .as_ref()
            .filter(|session| session.epoch == epoch && session.lifetime.is_live())
        else {
            return Ok(false);
        };
        let lifetime = session.lifetime.clone();
        self.publish(png)?;
        let live = lifetime.is_live();
        if !live {
            self.clear(&lifetime);
        }
        Ok(live)
    }

    fn clear(&mut self, lifetime: &Arc<ViewerLifetime>) {
        if self
            .session
            .as_ref()
            .is_some_and(|session| Arc::ptr_eq(&session.lifetime, lifetime))
        {
            self.session = None;
            self.png = None;
        }
    }

    fn frame(&self, previous: u32) -> UiResult<Vec<u8>> {
        let live = self
            .session
            .as_ref()
            .is_some_and(|session| session.lifetime.is_live());
        let png = self
            .png
            .as_ref()
            .filter(|_| live)
            .ok_or("预览窗口已关闭。")?;
        if self.revision == previous {
            return Ok(Vec::new());
        }
        let mut data = Vec::with_capacity(png.len() + 4);
        data.extend_from_slice(&self.revision.to_le_bytes());
        data.extend_from_slice(png);
        Ok(data)
    }
}

fn lock_output(output: &Mutex<SceneOutput>) -> UiResult<MutexGuard<'_, SceneOutput>> {
    output.lock().map_err(|_| "场景预览不可用。".into())
}

fn reopen_presented_viewer(
    output: &Mutex<SceneOutput>,
    observed: &ViewerSession,
    png: Vec<u8>,
    present: impl FnOnce() -> UiResult<()>,
) -> UiResult<u32> {
    if !observed.lifetime.is_live() {
        return Err("场景预览已关闭。".into());
    }
    present()?;
    lock_output(output)?.reopen(observed, png)
}

fn publish_new_viewer(
    output: &Mutex<SceneOutput>,
    lifetime: &Arc<ViewerLifetime>,
    png: Vec<u8>,
    is_current_viewer: impl FnOnce() -> bool,
) -> UiResult<u32> {
    if !is_current_viewer() || !lifetime.is_live() {
        return Err("原生预览窗口已关闭或更换。".into());
    }
    let mut output = lock_output(output)?;
    let epoch = output.open(lifetime.clone(), png)?;
    if !lifetime.is_live() {
        output.clear(lifetime);
        return Err("原生预览窗口已关闭。".into());
    }
    Ok(epoch)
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

fn accepts_pending_update(output: &Mutex<SceneOutput>, epoch: u32) -> UiResult<bool> {
    Ok(lock_output(output)?.accepts(epoch))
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
        let png = {
            let _capture = state
                .capture
                .try_lock()
                .map_err(|_| "已有截图操作正在进行。")?;
            render(&state, &scene)?
        };
        let prior = lock_output(&state.scene_output)?.session.clone();
        if let Some(viewer) = app.get_webview_window(SCENE_OUTPUT) {
            let prior = prior.as_ref().ok_or("场景预览正在关闭。")?;
            if !prior.lifetime.matches_viewer(&viewer) {
                return Err("场景预览已更换。请重新打开。".into());
            }
            return reopen_presented_viewer(&state.scene_output, prior, png, || {
                viewer.show().map_err(|_| "无法显示场景预览。")?;
                viewer.set_focus().map_err(|_| "无法激活场景预览。".into())
            });
        }

        let viewer = create_window(&app, &window, SCENE_OUTPUT, "AITSnap 场景预览")?;
        let lifetime = match ViewerLifetime::bind(&viewer) {
            Ok(bound) => Arc::new(bound),
            Err(error) => {
                let _ = viewer.close();
                return Err(error);
            }
        };
        let bound_lifetime = lifetime.clone();
        let owner = app.clone();
        viewer.on_window_event(move |event| {
            if matches!(event, WindowEvent::Destroyed) {
                bound_lifetime.retire();
                let handle = owner.clone();
                let exact = bound_lifetime.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    if let Some(state) = handle.try_state::<Project>()
                        && let Ok(mut output) = lock_output(&state.scene_output)
                    {
                        output.clear(&exact);
                    }
                });
            }
        });

        let opened = publish_new_viewer(&state.scene_output, &lifetime, png, || {
            lifetime.is_current_viewer(&app)
        });
        let epoch = match opened {
            Ok(epoch) => epoch,
            Err(error) => {
                let _ = viewer.close();
                return Err(error);
            }
        };
        if viewer.show().is_ok() {
            // A visible new viewer can still be updated if Windows declines
            // its focus request. Return the installed epoch in that case.
            let _ = viewer.set_focus();
        } else if viewer.close().is_ok() {
            lifetime.retire();
            lock_output(&state.scene_output)?.clear(&lifetime);
            return Err("无法显示场景预览。".into());
        }
        // If both presentation and automatic close failed, the surviving
        // viewer keeps a usable token so an explicit open can recover it.
        if !accepts_pending_update(&state.scene_output, epoch)? {
            return Err("场景预览已关闭。".into());
        }
        Ok(epoch)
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
        lock_output(&state.scene_output)?.update(epoch, png)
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
        Ok(Response::new(
            lock_output(&state.scene_output)?.frame(previous)?,
        ))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(output: &Mutex<SceneOutput>, pixels: u8) -> ViewerSession {
        let lifetime = Arc::new(ViewerLifetime::default());
        let epoch = output
            .lock()
            .unwrap()
            .open(lifetime.clone(), vec![pixels])
            .unwrap();
        ViewerSession { lifetime, epoch }
    }

    #[test]
    fn missing_or_destroyed_native_new_viewer_cannot_publish_before_cleanup() {
        let output = Mutex::new(SceneOutput::default());
        let original = open(&output, 1);
        let missing = Arc::new(ViewerLifetime::default());
        assert!(publish_new_viewer(&output, &missing, vec![2], || false).is_err());
        assert!(accepts_pending_update(&output, original.epoch).unwrap());
        assert!(
            publish_new_viewer(&output, &missing, vec![3], || {
                missing.retire();
                true
            })
            .is_err()
        );
        assert_eq!(
            output.lock().unwrap().frame(0).unwrap(),
            vec![1, 0, 0, 0, 1]
        );

        let replacement = Arc::new(ViewerLifetime::default());
        let epoch = publish_new_viewer(&output, &replacement, vec![4], || true).unwrap();
        let mut state = output.lock().unwrap();
        original.lifetime.retire();
        state.clear(&original.lifetime);
        assert!(state.accepts(epoch));
        assert_eq!(state.frame(0).unwrap(), vec![2, 0, 0, 0, 4]);
    }

    #[test]
    fn failed_reopen_keeps_a_surviving_viewer_on_its_existing_epoch() {
        let output = Mutex::new(SceneOutput::default());
        let original = open(&output, 1);
        let failed = reopen_presented_viewer(&output, &original, vec![2], || {
            assert!(output.try_lock().is_ok());
            Err("simulated focus failure".into())
        });
        assert_eq!(failed.unwrap_err(), "simulated focus failure");
        assert!(accepts_pending_update(&output, original.epoch).unwrap());
        let mut state = output.lock().unwrap();
        assert_eq!(state.frame(0).unwrap(), vec![1, 0, 0, 0, 1]);
        assert!(state.update(original.epoch, vec![3]).unwrap());
        assert_eq!(state.frame(0).unwrap(), vec![2, 0, 0, 0, 3]);
    }

    #[test]
    fn destroyed_viewer_rejects_in_flight_update_before_cleanup() {
        let output = Mutex::new(SceneOutput::default());
        let original = open(&output, 1);
        assert!(accepts_pending_update(&output, original.epoch).unwrap());
        original.lifetime.retire();
        assert!(!accepts_pending_update(&output, original.epoch).unwrap());
        {
            let mut state = output.lock().unwrap();
            assert!(state.session.is_some(), "async cleanup has not run");
            assert!(state.frame(0).is_err());
            assert!(!state.update(original.epoch, vec![2]).unwrap());
            assert_eq!(state.revision, 1);
        }
        let replacement = open(&output, 3);
        let mut state = output.lock().unwrap();
        state.clear(&original.lifetime);
        assert!(!state.update(original.epoch, vec![4]).unwrap());
        assert!(state.update(replacement.epoch, vec![5]).unwrap());
        assert_eq!(state.frame(0).unwrap(), vec![3, 0, 0, 0, 5]);
    }

    #[test]
    fn replacement_during_native_presentation_rejects_old_reopen_commit() {
        let output = Mutex::new(SceneOutput::default());
        let original = open(&output, 1);
        let result = reopen_presented_viewer(&output, &original, vec![2], || {
            original.lifetime.retire();
            let _replacement = open(&output, 3);
            Ok(())
        });
        assert!(result.is_err());
        let mut state = output.lock().unwrap();
        state.clear(&original.lifetime);
        assert!(!state.update(original.epoch, vec![4]).unwrap());
        assert_eq!(state.frame(0).unwrap(), vec![2, 0, 0, 0, 3]);
    }

    #[test]
    fn reuse_rejects_queued_and_in_flight_updates_under_the_old_epoch() {
        let output = Mutex::new(SceneOutput::default());
        let first = open(&output, 1);
        assert!(accepts_pending_update(&output, first.epoch).unwrap());
        let reopened_epoch = reopen_presented_viewer(&output, &first, vec![2], || Ok(())).unwrap();
        assert_ne!(first.epoch, reopened_epoch);
        assert!(!accepts_pending_update(&output, first.epoch).unwrap());
        assert!(accepts_pending_update(&output, reopened_epoch).unwrap());
        let mut state = output.lock().unwrap();
        assert!(!state.update(first.epoch, vec![3]).unwrap());
        assert_eq!(state.frame(0).unwrap(), vec![2, 0, 0, 0, 2]);
        assert!(state.update(reopened_epoch, vec![4]).unwrap());
        assert_eq!(state.frame(0).unwrap(), vec![3, 0, 0, 0, 4]);
        first.lifetime.retire();
        state.clear(&first.lifetime);
        assert!(state.frame(0).is_err());
        assert!(!state.accepts(reopened_epoch));
    }

    #[test]
    fn frames_are_generation_bound_and_returned_only_when_changed() {
        let output = Mutex::new(SceneOutput::default());
        let first = open(&output, 1);
        let mut state = output.lock().unwrap();
        assert_eq!(state.frame(0).unwrap(), vec![1, 0, 0, 0, 1]);
        assert!(state.frame(1).unwrap().is_empty());
        assert!(state.update(first.epoch, vec![4, 5]).unwrap());
        assert_eq!(state.frame(1).unwrap(), vec![2, 0, 0, 0, 4, 5]);
    }
}
