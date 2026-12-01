// SPDX-License-Identifier: Apache-2.0

use crate::{Project, UiResult, background};
use aitsnap_project_core::Scene;
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, AtomicU32, Ordering},
    mpsc,
};
use tauri::{
    AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent, ipc::Response,
};

const SCENE_OUTPUT_ROUTE: &str = "scene-output";
const SCENE_OUTPUT_PREFIX: &str = "scene-output-";
static NEXT_SCENE_VIEWER: AtomicU32 = AtomicU32::new(1);
static OPENING_SCENE_VIEWER: AtomicBool = AtomicBool::new(false);

struct OpeningSceneViewer;

impl OpeningSceneViewer {
    fn begin() -> UiResult<Self> {
        OPENING_SCENE_VIEWER
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| "场景预览正在打开。")?;
        Ok(Self)
    }
}

impl Drop for OpeningSceneViewer {
    fn drop(&mut self) {
        OPENING_SCENE_VIEWER.store(false, Ordering::Release);
    }
}

fn next_scene_label() -> UiResult<String> {
    let sequence = NEXT_SCENE_VIEWER
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
            value.checked_add(1)
        })
        .map_err(|_| "预览窗口编号已用完。")?;
    Ok(format!("{SCENE_OUTPUT_PREFIX}{sequence}"))
}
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

struct ViewerLifetime {
    label: String,
    destroyed: AtomicBool,
    #[cfg(windows)]
    native: std::sync::OnceLock<NativeViewer>,
}

impl ViewerLifetime {
    fn new(label: String) -> Self {
        Self {
            label,
            destroyed: AtomicBool::new(false),
            #[cfg(windows)]
            native: std::sync::OnceLock::new(),
        }
    }

    #[cfg(windows)]
    fn bind_native(&self, viewer: &WebviewWindow) -> UiResult<()> {
        let native = NativeViewer::read(viewer)?;
        self.native
            .set(native)
            .map_err(|_| "预览窗口身份已绑定。".into())
    }

    fn is_live(&self) -> bool {
        if self.destroyed.load(Ordering::Acquire) {
            return false;
        }
        #[cfg(windows)]
        if self.native.get().is_some_and(|window| !window.is_live()) {
            return false;
        }
        true
    }

    fn matches_label(&self, label: &str) -> bool {
        self.label == label
    }

    fn current_viewer(&self, app: &AppHandle) -> Option<WebviewWindow> {
        // Labels are allocated once in this process. An HWND recycled on the
        // same thread cannot reappear under this lifetime's name in Tauri.
        app.get_webview_window(&self.label)
            .filter(|viewer| self.matches_label(viewer.label()) && self.is_live())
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

    #[cfg(test)]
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

/// Call from a background worker after dropping capture/output guards. The
/// callback shares Tauri's owner event loop with the Destroyed listener, so
/// live lookup and publication cannot straddle a queued native teardown.
fn on_scene_owner<T: Send + 'static>(
    app: &AppHandle,
    publication: impl FnOnce(&AppHandle) -> UiResult<T> + Send + 'static,
) -> UiResult<T> {
    let (reply, wait) = mpsc::sync_channel(1);
    let owner = app.clone();
    app.run_on_main_thread(move || {
        let _ = reply.send(publication(&owner));
    })
    .map_err(|_| "场景预览窗口正在关闭。")?;
    wait.recv()
        .map_err(|_| "场景预览窗口正在关闭。".to_owned())?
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
    is_registered: impl FnOnce(&ViewerLifetime) -> bool,
) -> UiResult<u32> {
    if !is_registered(lifetime) || !lifetime.is_live() {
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
    let viewer = build_hidden_output(app, label, label, title)?;
    position_output(owner, &viewer)?;
    Ok(viewer)
}

fn build_hidden_output(
    app: &AppHandle,
    label: &str,
    route: &'static str,
    title: &'static str,
) -> UiResult<WebviewWindow> {
    let url = WebviewUrl::App(format!("index.html?output={route}").into());
    WebviewWindowBuilder::new(app, label, url)
        .title(title)
        .inner_size(480.0, 360.0)
        .min_inner_size(280.0, 180.0)
        .visible(false)
        .build()
        .map_err(|_| "无法创建独立预览窗口。".into())
}

fn position_output(owner: &WebviewWindow, viewer: &WebviewWindow) -> UiResult<()> {
    let result = owner
        .outer_position()
        .and_then(|position| viewer.set_position(position));
    if result.is_err() {
        let _ = viewer.close();
        return Err("无法定位独立预览窗口。".into());
    }
    Ok(())
}

fn current_session_viewer(
    app: &AppHandle,
    output: &Mutex<SceneOutput>,
    epoch: u32,
) -> UiResult<Option<WebviewWindow>> {
    let lifetime = {
        let state = lock_output(output)?;
        state
            .session
            .as_ref()
            .filter(|session| session.epoch == epoch)
            .map(|session| session.lifetime.clone())
    };
    Ok(lifetime.and_then(|lifetime| lifetime.current_viewer(app)))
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
        let _opening = OpeningSceneViewer::begin()?;
        let prior = lock_output(&state.scene_output)?.session.clone();
        if let Some(prior) = prior
            .as_ref()
            .filter(|prior| prior.lifetime.current_viewer(&app).is_some())
        {
            let prior = prior.clone();
            return on_scene_owner(&app, move |app| {
                let state = app.state::<Project>();
                let viewer = prior
                    .lifetime
                    .current_viewer(app)
                    .ok_or("场景预览已关闭。")?;
                reopen_presented_viewer(&state.scene_output, &prior, png, || {
                    viewer.show().map_err(|_| "无法显示场景预览。")?;
                    viewer.set_focus().map_err(|_| "无法激活场景预览。")?;
                    if prior.lifetime.current_viewer(app).is_none() {
                        return Err("场景预览已关闭。".into());
                    }
                    Ok(())
                })
            });
        }

        if let Some(prior) = prior {
            prior.lifetime.retire();
            lock_output(&state.scene_output)?.clear(&prior.lifetime);
        }
        let lifetime = Arc::new(ViewerLifetime::new(next_scene_label()?));
        let viewer = build_hidden_output(
            &app,
            &lifetime.label,
            SCENE_OUTPUT_ROUTE,
            "AITSnap 场景预览",
        )?;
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

        #[cfg(windows)]
        if let Err(error) = lifetime.bind_native(&viewer) {
            let _ = viewer.close();
            return Err(error);
        }
        position_output(&window, &viewer)?;
        let publishing = lifetime.clone();
        let opened = on_scene_owner(&app, move |app| {
            let state = app.state::<Project>();
            publish_new_viewer(&state.scene_output, &publishing, png, |expected| {
                expected.current_viewer(app).is_some()
            })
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
        if current_session_viewer(&app, &state.scene_output, epoch)?.is_none() {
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
        if current_session_viewer(&app, &state.scene_output, epoch)?.is_none() {
            return Ok(false);
        }
        let png = {
            let _capture = state
                .capture
                .try_lock()
                .map_err(|_| "已有截图操作正在进行。")?;
            render(&state, &scene)?
        };
        on_scene_owner(&app, move |app| {
            let state = app.state::<Project>();
            if current_session_viewer(app, &state.scene_output, epoch)?.is_none() {
                return Ok(false);
            }
            lock_output(&state.scene_output)?.update(epoch, png)
        })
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
        let state = app.state::<Project>();
        let output = lock_output(&state.scene_output)?;
        if !output
            .session
            .as_ref()
            .is_some_and(|session| session.lifetime.matches_label(window.label()))
        {
            return Err("窗口无权读取此预览。".into());
        }
        Ok(Response::new(output.frame(previous)?))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(output: &Mutex<SceneOutput>, pixels: u8) -> ViewerSession {
        let lifetime = Arc::new(ViewerLifetime::new(next_scene_label().unwrap()));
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
        let missing = Arc::new(ViewerLifetime::new(next_scene_label().unwrap()));
        assert!(publish_new_viewer(&output, &missing, vec![2], |_| false).is_err());
        assert!(accepts(&output, original.epoch));
        missing.retire();
        assert!(publish_new_viewer(&output, &missing, vec![3], |_| true).is_err());
        assert_eq!(
            output.lock().unwrap().frame(0).unwrap(),
            vec![1, 0, 0, 0, 1]
        );

        let replacement = Arc::new(ViewerLifetime::new(next_scene_label().unwrap()));
        let epoch = publish_new_viewer(&output, &replacement, vec![4], |expected| {
            expected.matches_label(&replacement.label)
        })
        .unwrap();
        let mut state = output.lock().unwrap();
        original.lifetime.retire();
        state.clear(&original.lifetime);
        assert!(state.accepts(epoch));
        assert_eq!(state.frame(0).unwrap(), vec![2, 0, 0, 0, 4]);
    }

    #[test]
    fn queued_publication_rechecks_a_registration_that_disappeared_before_dispatch() {
        use std::cell::Cell;

        let output = Mutex::new(SceneOutput::default());
        let lifetime = Arc::new(ViewerLifetime::new(next_scene_label().unwrap()));
        let active = Cell::new(Some(lifetime.label.as_str()));
        let publish_on_owner = || {
            publish_new_viewer(&output, &lifetime, vec![1], |expected| {
                assert!(
                    output.try_lock().is_ok(),
                    "lookup must not hold output lock"
                );
                active
                    .get()
                    .is_some_and(|label| expected.matches_label(label))
            })
        };
        assert_eq!(active.get(), Some(lifetime.label.as_str()));
        // The original was seen when publication was queued. At its actual
        // boundary the platform has already removed it, before cleanup.
        active.set(None);
        assert!(publish_on_owner().is_err());
        let state = output.lock().unwrap();
        assert_eq!(state.revision, 0);
        assert!(state.session.is_none());
        assert!(state.png.is_none());
    }

    #[test]
    fn a_recycled_native_handle_never_registers_the_old_viewer() {
        let output = Mutex::new(SceneOutput::default());
        let original = open(&output, 1);
        let replacement = Arc::new(ViewerLifetime::new(next_scene_label().unwrap()));
        assert_ne!(original.lifetime.label, replacement.label);
        // The platform can report the same numeric HWND under a replacement
        // registration even before the old lifecycle event arrives.
        let recycled_hwnd = 0x10240;
        let registration = (replacement.label.as_str(), recycled_hwnd);
        let former_registration = (original.lifetime.label.as_str(), recycled_hwnd);
        assert_eq!(registration.1, former_registration.1);
        assert!(
            publish_new_viewer(&output, &original.lifetime, vec![2], |expected| expected
                .matches_label(registration.0))
            .is_err()
        );
        let epoch = publish_new_viewer(&output, &replacement, vec![3], |expected| {
            expected.matches_label(registration.0)
        })
        .unwrap();
        let mut state = output.lock().unwrap();
        assert!(!state.update(original.epoch, vec![4]).unwrap());
        original.lifetime.retire();
        state.clear(&original.lifetime);
        assert!(state.accepts(epoch));
        assert_eq!(state.frame(0).unwrap(), vec![2, 0, 0, 0, 3]);
    }

    fn accepts(output: &Mutex<SceneOutput>, epoch: u32) -> bool {
        lock_output(output).unwrap().accepts(epoch)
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
        assert!(accepts(&output, original.epoch));
        let mut state = output.lock().unwrap();
        assert_eq!(state.frame(0).unwrap(), vec![1, 0, 0, 0, 1]);
        assert!(state.update(original.epoch, vec![3]).unwrap());
        assert_eq!(state.frame(0).unwrap(), vec![2, 0, 0, 0, 3]);
    }

    #[test]
    fn destroyed_viewer_rejects_in_flight_update_before_cleanup() {
        let output = Mutex::new(SceneOutput::default());
        let original = open(&output, 1);
        assert!(accepts(&output, original.epoch));
        original.lifetime.retire();
        assert!(!accepts(&output, original.epoch));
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
        assert!(accepts(&output, first.epoch));
        let reopened_epoch = reopen_presented_viewer(&output, &first, vec![2], || Ok(())).unwrap();
        assert_ne!(first.epoch, reopened_epoch);
        assert!(!accepts(&output, first.epoch));
        assert!(accepts(&output, reopened_epoch));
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
