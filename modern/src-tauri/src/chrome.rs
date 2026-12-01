// SPDX-License-Identifier: Apache-2.0

use crate::{Project, UiResult, background, hotkey};
use aitsnap_project_core::Workspace;
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, Ordering},
};
use tauri::{
    App, AppHandle, Emitter, EventTarget, Manager, State, Window, WindowEvent,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

const CHANGE_EVENT: &str = "aitsnap-capture-controls-changed";
const TRAY_ID: &str = "aitsnap-modern";
const SCHEMA_VERSION: u8 = 1;
const SLOTS: [&str; 2] = ["主热键", "备用热键"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Route {
    Save,
    Copy,
    SaveAndCopy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Action {
    Workbench,
    Profile { profile_id: String, route: Route },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Binding {
    shortcut: String,
    action: Action,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Preferences {
    schema_version: u8,
    primary: Option<Binding>,
    alternate: Option<Binding>,
    start_in_tray: bool,
    minimize_to_tray: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            primary: Some(Binding {
                shortcut: "Ctrl+Shift+F8".into(),
                action: Action::Workbench,
            }),
            alternate: None,
            start_in_tray: false,
            minimize_to_tray: false,
        }
    }
}

impl Preferences {
    fn bindings(&self) -> [Option<&Binding>; 2] {
        [self.primary.as_ref(), self.alternate.as_ref()]
    }

    fn normalize(&mut self) -> UiResult<[Option<hotkey::Chord>; 2]> {
        if self.schema_version != SCHEMA_VERSION {
            return Err("工作区使用了未知版本的热键和托盘设置。".into());
        }
        let mut chords = [None; 2];
        for (slot, binding) in [&mut self.primary, &mut self.alternate]
            .iter_mut()
            .enumerate()
        {
            if let Some(binding) = binding {
                let (chord, shortcut) = hotkey::Chord::parse(&binding.shortcut)
                    .map_err(|error| format!("{}：{error}", SLOTS[slot]))?;
                binding.shortcut = shortcut;
                chords[slot] = Some(chord);
                if let Action::Profile { profile_id, .. } = &binding.action
                    && (profile_id.len() != 64
                        || !profile_id
                            .bytes()
                            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
                {
                    return Err(format!("{}需要选择一个已保存的采集配置版本。", SLOTS[slot]));
                }
            }
        }
        if chords[0].is_some() && chords[0] == chords[1] {
            return Err("主热键和备用热键必须使用不同的按键组合。".into());
        }
        Ok(chords)
    }

    fn profile_missing(&self, workspace: &Workspace) -> [bool; 2] {
        self.bindings().map(|binding| {
            matches!(binding.map(|binding| &binding.action), Some(Action::Profile {profile_id, ..})
                if workspace.load_capture_profile(profile_id).is_err())
        })
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    profile_id: Option<String>,
    route: Option<Route>,
}

impl From<Action> for Selection {
    fn from(action: Action) -> Self {
        match action {
            Action::Workbench => Self {
                profile_id: None,
                route: None,
            },
            Action::Profile { profile_id, route } => Self {
                profile_id: Some(profile_id),
                route: Some(route),
            },
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Controls {
    preferences: Preferences,
    revision: String,
    paused: bool,
    registrations: [hotkey::Status; 2],
    missing_profiles: [bool; 2],
    tray_available: bool,
    load_error: Option<String>,
    notice: Option<String>,
}

struct Runtime {
    preferences: Preferences,
    revision: u64,
    paused: bool,
    chords: [Option<hotkey::Chord>; 2],
    missing_profiles: [bool; 2],
    registration: hotkey::Registration,
    closing: bool,
    generation: u64,
    load_error: Option<String>,
    notice: Option<String>,
}

impl Runtime {
    fn load(workspace: &Workspace) -> Self {
        let loaded = workspace
            .load_capture_control_preferences::<Preferences>()
            .map_err(|error| error.to_string())
            .and_then(|record| {
                let (revision, preferences) = record.unwrap_or_default();
                let mut preferences: Preferences = preferences;
                let chords = preferences.normalize()?;
                Ok((revision, preferences, chords))
            });
        let (revision, preferences, chords, load_error) = match loaded {
            Ok((revision, preferences, chords)) => (revision, preferences, chords, None),
            Err(error) => (
                0,
                Preferences {
                    primary: None,
                    ..Preferences::default()
                },
                [None; 2],
                Some(format!("无法读取热键和托盘设置。已保留原记录。{error}")),
            ),
        };
        let missing_profiles = preferences.profile_missing(workspace);
        Self {
            preferences,
            revision,
            paused: false,
            chords,
            missing_profiles,
            registration: hotkey::Registration::idle(chords, false),
            closing: false,
            generation: 0,
            load_error,
            notice: None,
        }
    }

    fn ensure_editable(&self) -> UiResult<()> {
        if self.closing {
            return Err("工作台正在退出。".into());
        }
        match &self.load_error {
            Some(reason) => Err(reason.clone()),
            None => Ok(()),
        }
    }

    fn release(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.registration = hotkey::Registration::idle(self.chords, self.paused);
    }

    fn shutdown(&mut self) {
        self.closing = true;
        self.release();
    }

    fn bind(&mut self, app: &AppHandle) {
        self.release();
        if self.closing || self.paused || self.load_error.is_some() {
            return;
        }
        let eligible =
            std::array::from_fn(|slot| self.chords[slot].filter(|_| !self.missing_profiles[slot]));
        let generation = self.generation;
        let app = app.clone();
        // A stream of messages can queue at most one action for each slot.
        let queued = [
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        ];
        self.registration = hotkey::Registration::start(eligible, move |slot| {
            if queued[slot].swap(true, Ordering::AcqRel) {
                return;
            }
            let flag = Arc::clone(&queued[slot]);
            let target = app.clone();
            if app
                .run_on_main_thread(move || {
                    ForegroundAction::Hotkey { slot, generation }.activate(&target);
                    flag.store(false, Ordering::Release);
                })
                .is_err()
            {
                queued[slot].store(false, Ordering::Release);
            }
        });
    }

    fn active_action(&self, slot: usize, generation: Option<u64>) -> Option<Action> {
        if self.closing {
            return None;
        }
        if let Some(generation) = generation
            && (generation != self.generation
                || self.paused
                || self.registration.statuses().get(slot) != Some(&hotkey::Status::Active))
        {
            return None;
        }
        if *self.missing_profiles.get(slot)? {
            return None;
        }
        self.preferences
            .bindings()
            .get(slot)?
            .map(|binding| binding.action.clone())
    }
}

pub struct Chrome {
    runtime: Mutex<Runtime>,
    pending: Mutex<Option<Selection>>,
    tray_available: bool,
}

impl Chrome {
    fn runtime(&self) -> UiResult<MutexGuard<'_, Runtime>> {
        self.runtime
            .lock()
            .map_err(|_| "热键和托盘设置当前不可用。".into())
    }

    fn snapshot(&self, runtime: &Runtime) -> Controls {
        Controls {
            preferences: runtime.preferences.clone(),
            revision: runtime.revision.to_string(),
            paused: runtime.paused,
            registrations: runtime.registration.statuses(),
            missing_profiles: runtime.missing_profiles,
            tray_available: self.tray_available,
            load_error: runtime.load_error.clone(),
            notice: runtime.notice.clone(),
        }
    }
}

fn changed(app: &AppHandle) {
    let _ = app.emit_to(EventTarget::webview_window("main"), CHANGE_EVENT, ());
}

#[tauri::command]
pub async fn capture_controls(app: AppHandle) -> UiResult<Controls> {
    background(move || {
        let state = app.state::<Chrome>();
        let runtime = state.runtime()?;
        Ok(state.snapshot(&runtime))
    })
    .await
}

#[tauri::command]
pub fn take_capture_control_selection(state: State<'_, Chrome>) -> UiResult<Option<Selection>> {
    state
        .pending
        .lock()
        .map(|mut pending| pending.take())
        .map_err(|_| "采集配置选择当前不可用。".into())
}

#[tauri::command]
pub async fn update_capture_controls(
    app: AppHandle,
    revision: String,
    mut preferences: Preferences,
) -> UiResult<Controls> {
    let expected = revision.parse::<u64>().map_err(|_| "设置版本无效。")?;
    let candidate = preferences.normalize()?;
    background(move || {
        let state = app.state::<Chrome>();
        let workspace = &app.state::<Project>().workspace;
        let missing = preferences.profile_missing(workspace);
        if let Some(slot) = missing.iter().position(|missing| *missing) {
            return Err(format!("{}引用的采集配置不可用。请重新选择。", SLOTS[slot]));
        }
        let mut runtime = state.runtime()?;
        runtime.ensure_editable()?;
        if expected != runtime.revision {
            return Err("设置已更新。请重新载入后再编辑。".into());
        }
        if preferences == runtime.preferences {
            return Ok(state.snapshot(&runtime));
        }
        // Retain the old configuration if a new chord conflicts while enabled.
        let old_chords = runtime.chords;
        let old_missing = runtime.missing_profiles;
        let old_statuses = runtime.registration.statuses();
        let rebind = candidate != old_chords || missing != old_missing;
        if rebind {
            runtime.chords = candidate;
            runtime.missing_profiles = missing;
            runtime.bind(&app);
            let statuses = runtime.registration.statuses();
            let rejected = (0..candidate.len()).find(|slot| {
                !runtime.paused
                    && candidate[*slot].is_some()
                    && statuses[*slot] != hotkey::Status::Active
                    && (candidate[*slot] != old_chords[*slot]
                        || old_statuses[*slot] == hotkey::Status::Active)
            });
            if let Some(slot) = rejected {
                let problem = match statuses[slot] {
                    hotkey::Status::Conflict { code } => {
                        format!("按键组合已被占用（Win32 {code}）。")
                    }
                    hotkey::Status::Unavailable { code: Some(code) } => {
                        format!("注册失败（Win32 {code}）。")
                    }
                    _ => "注册失败。".into(),
                };
                runtime.chords = old_chords;
                runtime.missing_profiles = old_missing;
                runtime.bind(&app);
                return Err(format!("{}{}原设置已保留。", SLOTS[slot], problem));
            }
        }
        match workspace.save_capture_control_preferences(runtime.revision, &preferences) {
            Ok(revision) => runtime.revision = revision,
            Err(error) => {
                if rebind {
                    runtime.chords = old_chords;
                    runtime.missing_profiles = old_missing;
                    runtime.bind(&app);
                }
                return Err(format!("设置未保存。{error}"));
            }
        }
        runtime.preferences = preferences;
        runtime.notice = None;
        Ok(state.snapshot(&runtime))
    })
    .await
}

fn synchronize_shortcuts(app: &AppHandle, pause: Option<bool>, toggle: bool) -> UiResult<Controls> {
    let state = app.state::<Chrome>();
    let workspace = &app.state::<Project>().workspace;
    let mut runtime = state.runtime()?;
    runtime.ensure_editable()?;
    runtime.notice = None;
    runtime.paused = if toggle {
        !runtime.paused
    } else {
        pause.unwrap_or(runtime.paused)
    };
    runtime.missing_profiles = runtime.preferences.profile_missing(workspace);
    runtime.bind(app);
    Ok(state.snapshot(&runtime))
}

#[tauri::command]
pub async fn set_capture_shortcuts_paused(app: AppHandle, paused: bool) -> UiResult<Controls> {
    background(move || synchronize_shortcuts(&app, Some(paused), false)).await
}

#[tauri::command]
pub async fn retry_global_shortcut(app: AppHandle) -> UiResult<Controls> {
    background(move || synchronize_shortcuts(&app, None, false)).await
}

enum ForegroundAction {
    Show,
    Profiles,
    TraySlot(usize),
    Hotkey { slot: usize, generation: u64 },
}

impl ForegroundAction {
    fn activate(self, app: &AppHandle) {
        let Some(chrome) = app.try_state::<Chrome>() else {
            return;
        };
        let Some(project) = app.try_state::<Project>() else {
            return;
        };
        // Do not reveal the workbench while an authorized capture has hidden it.
        let Ok(_foreground_permission) = project.capture.try_lock() else {
            return;
        };
        let selection = match self {
            Self::Show => None,
            Self::Profiles => Some(Selection::from(Action::Workbench)),
            Self::TraySlot(slot) => {
                let Ok(runtime) = chrome.runtime.try_lock() else {
                    return;
                };
                Some(Selection::from(
                    runtime
                        .active_action(slot, None)
                        .unwrap_or(Action::Workbench),
                ))
            }
            Self::Hotkey { slot, generation } => {
                let Ok(runtime) = chrome.runtime.try_lock() else {
                    return;
                };
                let Some(action) = runtime.active_action(slot, Some(generation)) else {
                    return;
                };
                match action {
                    Action::Workbench => None,
                    action => Some(Selection::from(action)),
                }
            }
        };
        if let Some(selection) = selection
            && let Ok(mut pending) = chrome.pending.lock()
        {
            *pending = Some(selection);
        }
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
        changed(app);
    }
}

fn install_tray(app: &App) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "snap-show", "打开 AITSnap Modern", true, None::<&str>)?;
    let profiles = MenuItem::with_id(
        app,
        "snap-profiles",
        "选择已保存的采集配置",
        true,
        None::<&str>,
    )?;
    let primary = MenuItem::with_id(
        app,
        "snap-primary",
        "打开主热键的采集配置",
        true,
        None::<&str>,
    )?;
    let alternate = MenuItem::with_id(
        app,
        "snap-alternate",
        "打开备用热键的采集配置",
        true,
        None::<&str>,
    )?;
    let pause = MenuItem::with_id(app, "snap-pause", "切换热键暂停状态", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "snap-quit", "退出 AITSnap Modern", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[&show, &profiles, &primary, &alternate, &pause, &quit],
    )?;
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip("AITSnap Modern")
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                ForegroundAction::Show.activate(tray.app_handle());
            }
        })
        .on_menu_event(|app, event| match event.id.as_ref() {
            "snap-show" => ForegroundAction::Show.activate(app),
            "snap-profiles" => ForegroundAction::Profiles.activate(app),
            "snap-primary" => ForegroundAction::TraySlot(0).activate(app),
            "snap-alternate" => ForegroundAction::TraySlot(1).activate(app),
            "snap-pause" => {
                let app = app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    if let Err(error) = synchronize_shortcuts(&app, None, true)
                        && let Some(chrome) = app.try_state::<Chrome>()
                        && let Ok(mut runtime) = chrome.runtime()
                    {
                        runtime.notice = Some(error);
                    }
                    changed(&app);
                });
            }
            "snap-quit" => app.exit(0),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    // The pinned tray backend recreates the notification icon on TaskbarCreated.
    tray.build(app)?;
    Ok(())
}

fn tray_reachable(app: &AppHandle) -> bool {
    app.tray_by_id(TRAY_ID)
        .is_some_and(|tray| tray.rect().is_ok_and(|rect| rect.is_some()))
}

fn start_visible(preferences: &Preferences, tray_available: bool) -> bool {
    !tray_available || !preferences.start_in_tray
}

pub fn initialize(app: &App, workspace: &Workspace) -> tauri::Result<()> {
    let tray_available = match install_tray(app) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("AITSnap notification area unavailable: {error}");
            false
        }
    };
    let mut runtime = Runtime::load(workspace);
    // A tray backend can initialize before Explorer has accepted the icon.
    let show = start_visible(
        &runtime.preferences,
        tray_available && tray_reachable(app.handle()),
    );
    runtime.bind(app.handle());
    app.manage(Chrome {
        runtime: Mutex::new(runtime),
        pending: Mutex::default(),
        tray_available,
    });
    if show && let Some(window) = app.get_webview_window("main") {
        window.show()?;
    }
    Ok(())
}

pub fn window_event(window: &Window, event: &WindowEvent) {
    if window.label() != "main"
        || !matches!(event, WindowEvent::Resized(_) | WindowEvent::Focused(false))
        || !window.is_minimized().unwrap_or(false)
    {
        return;
    }
    if let Some(chrome) = window.try_state::<Chrome>()
        && chrome.tray_available
        && let Ok(runtime) = chrome.runtime.try_lock()
        && runtime.preferences.minimize_to_tray
    {
        drop(runtime);
        if tray_reachable(window.app_handle()) {
            let _ = window.hide();
        }
    }
}

pub fn shortcut_active(app: &AppHandle) -> bool {
    app.try_state::<Chrome>().is_some_and(|chrome| {
        chrome.runtime.try_lock().is_ok_and(|runtime| {
            runtime
                .registration
                .statuses()
                .contains(&hotkey::Status::Active)
        })
    })
}

pub fn release(app: &AppHandle) {
    if let Some(chrome) = app.try_state::<Chrome>()
        && let Ok(mut runtime) = chrome.runtime()
    {
        runtime.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_preserves_the_existing_shortcut_and_visible_startup() {
        let mut settings = Preferences::default();
        assert!(settings.normalize().unwrap()[0].is_some());
        let primary = settings.primary.as_ref().unwrap();
        assert_eq!(primary.shortcut, "Ctrl+Shift+F8");
        assert_eq!(primary.action, Action::Workbench);
        assert!(!settings.minimize_to_tray);
        assert!(start_visible(&settings, true));
        settings.start_in_tray = true;
        assert!(!start_visible(&settings, true));
        assert!(start_visible(&settings, false));
    }

    #[test]
    fn duplicate_chords_and_invalid_profile_id_are_rejected() {
        let mut settings = Preferences {
            alternate: Some(Binding {
                shortcut: "shift + ctrl + f8".into(),
                action: Action::Workbench,
            }),
            ..Preferences::default()
        };
        assert!(settings.normalize().is_err());
        settings.alternate.as_mut().unwrap().shortcut = "Ctrl+F9".into();
        settings.alternate.as_mut().unwrap().action = Action::Profile {
            profile_id: "../settings.json".into(),
            route: Route::SaveAndCopy,
        };
        assert!(settings.normalize().is_err());
    }

    #[cfg(windows)]
    #[test]
    fn missing_profile_does_not_admit_action_and_stale_generation_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(dir.path()).unwrap();
        let mut preferences = Preferences::default();
        preferences.primary.as_mut().unwrap().action = Action::Profile {
            profile_id: "a".repeat(64),
            route: Route::Copy,
        };
        workspace
            .save_capture_control_preferences(0, &preferences)
            .unwrap();
        let mut runtime = Runtime::load(&workspace);
        assert!(runtime.load_error.is_none());
        assert_eq!(runtime.missing_profiles, [true, false]);
        assert!(runtime.active_action(0, None).is_none());
        let previous_generation = runtime.generation;
        runtime.release();
        assert_ne!(runtime.generation, previous_generation);
        assert!(
            runtime
                .active_action(0, Some(previous_generation))
                .is_none()
        );
    }

    #[cfg(windows)]
    #[test]
    fn approved_profile_route_is_preserved_and_shutdown_closes_admission() {
        use aitsnap_capture_core::{Display, Rect};
        use aitsnap_project_core::{CaptureProfile, CaptureRegion};

        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(dir.path()).unwrap();
        let rect = Rect {
            x: -2,
            y: 0,
            width: 2,
            height: 2,
        };
        let saved = workspace
            .save_capture_profile(
                "owned test profile",
                CaptureProfile {
                    regions: vec![CaptureRegion {
                        name: "selection".into(),
                        enabled: true,
                        rect,
                    }],
                    displays: vec![Display {
                        id: "synthetic".into(),
                        bounds: rect,
                        dpi_x: Some(96),
                        dpi_y: Some(96),
                        primary: true,
                    }],
                },
            )
            .unwrap();
        let action = Action::Profile {
            profile_id: saved.id,
            route: Route::SaveAndCopy,
        };
        let mut preferences = Preferences::default();
        preferences.primary.as_mut().unwrap().action = action.clone();
        workspace
            .save_capture_control_preferences(0, &preferences)
            .unwrap();
        let mut runtime = Runtime::load(&workspace);
        assert_eq!(runtime.active_action(0, None), Some(action));
        assert!(runtime.ensure_editable().is_ok());
        runtime.shutdown();
        assert!(runtime.active_action(0, None).is_none());
        assert!(runtime.ensure_editable().is_err());
        assert!(
            !runtime
                .registration
                .statuses()
                .contains(&hotkey::Status::Active)
        );
    }

    #[cfg(windows)]
    #[test]
    fn sparse_saved_preferences_keep_defaults_and_unknown_versions_are_rejected() {
        let mut old: Preferences =
            serde_json::from_str(r#"{"schemaVersion":1,"startInTray":true}"#).unwrap();
        assert!(old.start_in_tray);
        assert!(!old.minimize_to_tray);
        assert_eq!(old.primary.as_ref().unwrap().shortcut, "Ctrl+Shift+F8");
        old.schema_version = 9;
        assert!(old.normalize().is_err());
    }
}
