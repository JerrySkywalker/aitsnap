// SPDX-License-Identifier: Apache-2.0

use crate::{Project, UiResult, background, hotkey};
use aitsnap_project_core::{
    CaptureBatchRoute as Route, CaptureControlPreferenceSnapshot, Workspace, is_capture_profile_id,
    legacy::LegacySettingsSource,
};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::{
    App, AppHandle, Emitter, EventTarget, Manager, State, Window, WindowEvent,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

const CHANGE_EVENT: &str = "aitsnap-capture-controls-changed";
const TRAY_ID: &str = "aitsnap-modern";
const SCHEMA_VERSION: u8 = 1;
const FIRST_PROFILE_SLOT: usize = 2;
const SLOTS: hotkey::Slots<&str> = [
    "主热键",
    "备用热键",
    "保存主热键",
    "保存备用热键",
    "复制主热键",
    "复制备用热键",
    "保存并复制主热键",
    "保存并复制备用热键",
];

const SHORTCUT_CAPTURE_EVENT: &str = "aitsnap-shortcut-capture-result";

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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct ProfileShortcutGroup {
    enabled: bool,
    profile_id: String,
    primary: String,
    alternate: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    capture_on_press: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    copy_index: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ShortcutCapture {
    profile_id: String,
    route: Route,
    copy_index: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct ProfileShortcuts {
    save: ProfileShortcutGroup,
    copy: ProfileShortcutGroup,
    save_and_copy: ProfileShortcutGroup,
}

impl ProfileShortcuts {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    fn groups(&self) -> [(Route, &ProfileShortcutGroup); 3] {
        [
            (Route::Save, &self.save),
            (Route::Copy, &self.copy),
            (Route::SaveAndCopy, &self.save_and_copy),
        ]
    }

    fn groups_mut(&mut self) -> [&mut ProfileShortcutGroup; 3] {
        [&mut self.save, &mut self.copy, &mut self.save_and_copy]
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct LegacyPreferenceSources {
    #[serde(skip_serializing_if = "Option::is_none")]
    startup: Option<LegacySettingsSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview_rate: Option<LegacySettingsSource>,
}

impl LegacyPreferenceSources {
    fn is_empty(&self) -> bool {
        self.startup.is_none() && self.preview_rate.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LegacyPreferenceChange<T> {
    pub(crate) before: T,
    pub(crate) after: T,
    pub(crate) before_source: Option<LegacySettingsSource>,
    pub(crate) after_source: LegacySettingsSource,
}

impl<T: Copy + PartialEq> LegacyPreferenceChange<T> {
    fn apply(
        value: &mut T,
        source: &mut Option<LegacySettingsSource>,
        desired: Option<T>,
        archived: &LegacySettingsSource,
    ) -> Option<Self> {
        let after = desired?;
        if *value == after && source.as_ref() == Some(archived) {
            return None;
        }
        let before = std::mem::replace(value, after);
        let before_source = source.replace(archived.clone());
        Some(Self {
            before,
            after,
            before_source,
            after_source: archived.clone(),
        })
    }

    fn agrees_with(&self, current: T, current_source: &Option<LegacySettingsSource>) -> bool {
        self.after == current && current_source.as_ref() == Some(&self.after_source)
    }

    fn restore(&self, current: &mut T, current_source: &mut Option<LegacySettingsSource>) {
        *current = self.before;
        *current_source = self.before_source.clone();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LegacyPreferenceRollback {
    pub(crate) startup: Option<LegacyPreferenceChange<bool>>,
    pub(crate) preview_rate: Option<LegacyPreferenceChange<u8>>,
}

fn default_preview_rate(value: &u8) -> bool {
    *value == 2
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Preferences {
    schema_version: u8,
    primary: Option<Binding>,
    alternate: Option<Binding>,
    #[serde(skip_serializing_if = "ProfileShortcuts::is_empty")]
    profile_shortcuts: ProfileShortcuts,
    start_in_tray: bool,
    minimize_to_tray: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    offer_daily_report: bool,
    #[serde(skip_serializing_if = "default_preview_rate")]
    preview_fps: u8,
    #[serde(skip_serializing_if = "LegacyPreferenceSources::is_empty")]
    legacy_sources: LegacyPreferenceSources,
    #[serde(skip_serializing_if = "Option::is_none")]
    legacy_rollback: Option<LegacyPreferenceRollback>,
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
            profile_shortcuts: ProfileShortcuts::default(),
            start_in_tray: false,
            minimize_to_tray: false,
            offer_daily_report: false,
            preview_fps: 2,
            legacy_sources: LegacyPreferenceSources::default(),
            legacy_rollback: None,
        }
    }
}

impl Preferences {
    fn binding(&self, slot: usize) -> Option<Binding> {
        match slot {
            0 => return self.primary.clone(),
            1 => return self.alternate.clone(),
            _ => (),
        }

        let index = slot - FIRST_PROFILE_SLOT;
        let (route, group) = self.profile_shortcuts.groups().get(index / 2).copied()?;
        let shortcut = if index % 2 == 0 {
            &group.primary
        } else {
            &group.alternate
        };
        (group.enabled && !shortcut.is_empty()).then(|| Binding {
            shortcut: shortcut.clone(),
            action: Action::Profile {
                profile_id: group.profile_id.clone(),
                route,
            },
        })
    }

    fn bindings(&self) -> hotkey::Slots<Option<Binding>> {
        std::array::from_fn(|slot| self.binding(slot))
    }

    fn adopt_legacy_values(
        &mut self,
        source: &LegacySettingsSource,
        startup: Option<bool>,
        fps: Option<u8>,
    ) {
        let startup = LegacyPreferenceChange::apply(
            &mut self.start_in_tray,
            &mut self.legacy_sources.startup,
            startup,
            source,
        );
        let preview_rate = LegacyPreferenceChange::apply(
            &mut self.preview_fps,
            &mut self.legacy_sources.preview_rate,
            fps,
            source,
        );
        if startup.is_some() || preview_rate.is_some() {
            self.legacy_rollback = Some(LegacyPreferenceRollback {
                startup,
                preview_rate,
            });
        }
    }

    fn available_legacy_rollback(&self) -> Option<&LegacyPreferenceRollback> {
        self.legacy_rollback.as_ref().filter(|plan| {
            (plan.startup.is_some() || plan.preview_rate.is_some())
                && plan.startup.as_ref().is_none_or(|change| {
                    change.agrees_with(self.start_in_tray, &self.legacy_sources.startup)
                })
                && plan.preview_rate.as_ref().is_none_or(|change| {
                    matches!(change.before, 1 | 2 | 5)
                        && change.agrees_with(self.preview_fps, &self.legacy_sources.preview_rate)
                })
        })
    }

    fn plan_legacy_rollback(
        &self,
        expected: u64,
        current: u64,
        confirmed: bool,
    ) -> UiResult<Option<(Self, Option<bool>)>> {
        if !confirmed {
            return Ok(None);
        }
        if expected != current {
            return Err("设置已更新。请重新核对撤回内容。".into());
        }
        let plan = self
            .available_legacy_rollback()
            .ok_or("上次迁移已撤回，或相关设置已更改。")?;
        let mut settings = self.clone();
        let mut startup = None;
        if let Some(change) = &plan.startup {
            change.restore(
                &mut settings.start_in_tray,
                &mut settings.legacy_sources.startup,
            );
            startup = Some(change.before);
        }
        if let Some(change) = &plan.preview_rate {
            change.restore(
                &mut settings.preview_fps,
                &mut settings.legacy_sources.preview_rate,
            );
        }
        settings.legacy_rollback = None;
        Ok(Some((settings, startup)))
    }

    fn normalize(&mut self) -> UiResult<hotkey::Slots<Option<hotkey::Chord>>> {
        if !matches!(self.preview_fps, 1 | 2 | 5) {
            return Err("实时预览速度无效。".into());
        }
        if self.schema_version != SCHEMA_VERSION {
            return Err("工作区使用了未知版本的热键和托盘设置。".into());
        }
        let mut chords = [None; hotkey::SLOT_COUNT];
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
                    && !is_capture_profile_id(profile_id)
                {
                    return Err(format!("{}需要选择一个已保存的采集配置版本。", SLOTS[slot]));
                }
            }
        }
        if chords[0].is_some() && chords[0] == chords[1] {
            return Err("主热键和备用热键必须使用不同的按键组合。".into());
        }
        for (index, group) in self.profile_shortcuts.groups_mut().into_iter().enumerate() {
            let first_slot = FIRST_PROFILE_SLOT + index * 2;
            if index == 0 || !group.capture_on_press {
                group.copy_index = None;
            }
            if group.enabled && group.capture_on_press && index != 0 && group.copy_index.is_none() {
                return Err(format!("{}需要指定复制区域。", SLOTS[first_slot]));
            }
            if (group.enabled || !group.profile_id.is_empty())
                && !is_capture_profile_id(&group.profile_id)
            {
                return Err(format!(
                    "{}所在分组需要一个已保存的采集配置版本。",
                    SLOTS[first_slot]
                ));
            }
            for (slot, text) in
                (first_slot..first_slot + 2).zip([&mut group.primary, &mut group.alternate])
            {
                if text.trim().is_empty() {
                    text.clear();
                    continue;
                }
                let (chord, canonical) = hotkey::Chord::parse(text)
                    .map_err(|error| format!("{}：{error}", SLOTS[slot]))?;
                *text = canonical;
                if group.enabled {
                    if let Some(previous) = chords[..slot]
                        .iter()
                        .position(|value| *value == Some(chord))
                    {
                        return Err(format!(
                            "{}与{}必须使用不同的按键组合。",
                            SLOTS[slot], SLOTS[previous]
                        ));
                    }
                    chords[slot] = Some(chord);
                }
            }
            if group.enabled
                && chords[first_slot..first_slot + 2]
                    .iter()
                    .all(Option::is_none)
            {
                return Err(format!(
                    "{}所在分组至少需要一个按键组合。",
                    SLOTS[first_slot]
                ));
            }
        }
        Ok(chords)
    }

    fn verify_capture_shortcuts(&self, workspace: &Workspace) -> UiResult<()> {
        for (route, group) in self.profile_shortcuts.groups() {
            if !group.enabled || !group.capture_on_press {
                continue;
            }
            let profile = workspace
                .load_capture_profile(&group.profile_id)
                .map_err(|error| error.to_string())?;
            if route.copies()
                && !group
                    .copy_index
                    .and_then(|index| profile.regions.get(index))
                    .is_some_and(|region| region.enabled)
            {
                return Err("请为热键选择固定且已启用的复制区域。".into());
            }
        }
        Ok(())
    }

    fn profile_missing(&self, workspace: &Workspace) -> hotkey::Slots<bool> {
        self.bindings().map(|binding| {
            matches!(binding.map(|binding| binding.action), Some(Action::Profile {profile_id, ..})
                if workspace.load_capture_profile(&profile_id).is_err())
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
    registrations: hotkey::Slots<hotkey::Status>,
    missing_profiles: hotkey::Slots<bool>,
    tray_available: bool,
    load_error: Option<String>,
    notice: Option<String>,
}

#[derive(Default)]
struct PendingPresses(Mutex<hotkey::Slots<Option<hotkey::Trigger>>>);

impl PendingPresses {
    // One scheduled callback serves the newest actual press in its slot,
    // retaining the immutable revision captured by the native owner.
    fn enqueue(&self, trigger: hotkey::Trigger) -> bool {
        let Ok(mut slots) = self.0.lock() else {
            return false;
        };
        slots[trigger.slot].replace(trigger).is_none()
    }

    fn take(&self, slot: usize) -> Option<hotkey::Trigger> {
        self.0.lock().ok()?.get_mut(slot)?.take()
    }
}

struct Runtime {
    preferences: Preferences,
    revision: u64,
    paused: bool,
    chords: hotkey::Slots<Option<hotkey::Chord>>,
    missing_profiles: hotkey::Slots<bool>,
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
                [None; hotkey::SLOT_COUNT],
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

    fn start_worker(&mut self, app: &AppHandle) {
        if self.closing || self.paused || self.load_error.is_some() || self.registration.running() {
            return;
        }
        let eligible = eligible_chords(self.chords, self.missing_profiles);
        let app = app.clone();
        let queued = Arc::new(PendingPresses::default());
        self.registration =
            hotkey::Registration::start(eligible, self.generation, move |trigger| {
                let slot = trigger.slot;
                if !queued.enqueue(trigger) {
                    return;
                }
                let pending = Arc::clone(&queued);
                let target = app.clone();
                if app
                    .run_on_main_thread(move || {
                        if let Some(trigger) = pending.take(slot) {
                            ForegroundAction::Hotkey(trigger).activate(&target);
                        }
                    })
                    .is_err()
                {
                    queued.take(slot);
                }
            });
    }

    fn shortcut_capture(&self, trigger: hotkey::Trigger) -> Option<ShortcutCapture> {
        let slot = trigger.slot.checked_sub(FIRST_PROFILE_SLOT)?;
        let (route, group) = *self.preferences.profile_shortcuts.groups().get(slot / 2)?;
        if !group.capture_on_press {
            return None;
        }
        let Action::Profile {
            profile_id,
            route: active_route,
        } = self.active_action(trigger.slot, Some(trigger.revision))?
        else {
            return None;
        };
        if active_route != route || (route.copies() && group.copy_index.is_none()) {
            return None;
        }
        Some(ShortcutCapture {
            profile_id,
            route,
            copy_index: group.copy_index,
        })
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
        self.preferences.binding(slot).map(|binding| binding.action)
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

#[cfg(windows)]
pub(crate) fn offer_daily_report(app: &AppHandle) -> bool {
    app.try_state::<Chrome>().is_some_and(|state| {
        state.runtime.try_lock().is_ok_and(|runtime| {
            !runtime.closing
                && runtime.load_error.is_none()
                && runtime.preferences.offer_daily_report
        })
    })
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
        preferences.verify_capture_shortcuts(workspace)?;
        let missing = preferences.profile_missing(workspace);
        if let Some(slot) = missing.iter().position(|missing| *missing) {
            return Err(format!("{}引用的采集配置不可用。请重新选择。", SLOTS[slot]));
        }
        let mut runtime = state.runtime()?;
        runtime.ensure_editable()?;
        if expected != runtime.revision {
            return Err("设置已更新。请重新载入后再编辑。".into());
        }
        // General settings edits cannot supply legacy provenance.
        preferences.preview_fps = runtime.preferences.preview_fps;
        preferences.legacy_sources = runtime.preferences.legacy_sources.clone();
        preferences.legacy_rollback = runtime.preferences.legacy_rollback.clone();
        if preferences.start_in_tray != runtime.preferences.start_in_tray {
            preferences.legacy_sources.startup = None;
        }

        if preferences == runtime.preferences {
            return Ok(state.snapshot(&runtime));
        }
        let old_chords = runtime.chords;
        let old_statuses = runtime.registration.statuses();
        let current_revision = runtime.revision;
        let affected = preferences.bindings() != runtime.preferences.bindings()
            || preferences.profile_shortcuts != runtime.preferences.profile_shortcuts
            || missing != runtime.missing_profiles;
        let next_generation = runtime.generation.wrapping_add(1);

        // Register new chords without releasing current ones. The provisional
        // slot mapping stays invisible until the workspace record is durable.
        let prepared = if affected && !runtime.paused {
            runtime.start_worker(&app);
            let prepared = runtime
                .registration
                .prepare(eligible_chords(candidate, missing))
                .map_err(|finish| format!("设置未保存。{}", shortcut_problem(finish)))?;
            let rejected = (0..candidate.len()).find(|slot| {
                candidate[*slot].is_some()
                    && prepared.statuses[*slot] != hotkey::Status::Active
                    && (candidate[*slot] != old_chords[*slot]
                        || old_statuses[*slot] == hotkey::Status::Active)
            });
            if let Some(slot) = rejected {
                let problem = match prepared.statuses[slot] {
                    hotkey::Status::Conflict { code } => {
                        format!("按键组合已被占用（Win32 {code}）。")
                    }
                    hotkey::Status::Unavailable { code: Some(code) } => {
                        format!("注册失败（Win32 {code}）。")
                    }
                    _ => "注册失败。".into(),
                };
                let rollback = shortcut_problem(prepared.abort());
                return Err(format!(
                    "{}{}原设置已保留。{rollback}",
                    SLOTS[slot], problem
                ));
            }
            Some(prepared)
        } else {
            None
        };
        let revision = match workspace
            .save_capture_control_preferences(current_revision, &preferences)
        {
            Ok(revision) => revision,
            Err(error) => {
                let rollback = prepared.map_or("", |prepared| shortcut_problem(prepared.abort()));
                return Err(format!("设置未保存。{error}{rollback}"));
            }
        };
        let finish = prepared.map_or(hotkey::Finish::Complete, |prepared| {
            prepared.commit(next_generation)
        });
        runtime.revision = revision;
        runtime.preferences = preferences;
        runtime.chords = candidate;
        runtime.missing_profiles = missing;
        if affected {
            runtime.generation = next_generation;
            if runtime.paused {
                runtime.registration = hotkey::Registration::idle(candidate, true);
            }
        }
        runtime.notice = (finish != hotkey::Finish::Complete)
            .then(|| format!("设置已保存。{}", shortcut_problem(finish)));
        Ok(state.snapshot(&runtime))
    })
    .await
}

fn eligible_chords(
    chords: hotkey::Slots<Option<hotkey::Chord>>,
    missing: hotkey::Slots<bool>,
) -> hotkey::Slots<Option<hotkey::Chord>> {
    std::array::from_fn(|slot| chords[slot].filter(|_| !missing[slot]))
}

fn shortcut_problem(finish: hotkey::Finish) -> &'static str {
    match finish {
        hotkey::Finish::Complete => "",
        hotkey::Finish::CleanupPending => "系统未释放一个待清理的热键。请重试注册。",
        hotkey::Finish::Unconfirmed => "热键服务暂未确认操作结果。请查看注册状态。",
        hotkey::Finish::WorkerUnavailable => "热键服务已停止，原有注册可能已失效。请重试注册。",
    }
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
    if runtime.paused {
        runtime.release();
    } else {
        let generation = runtime.generation.wrapping_add(1);
        if runtime.registration.running() {
            let eligible = eligible_chords(runtime.chords, runtime.missing_profiles);
            let finish = match runtime.registration.prepare(eligible) {
                Ok(prepared) => prepared.commit(generation),
                Err(finish) => finish,
            };
            runtime.generation = generation;
            runtime.notice =
                (finish != hotkey::Finish::Complete).then(|| shortcut_problem(finish).into());
        } else {
            runtime.generation = generation;
            runtime.start_worker(app);
        }
    }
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
    Hotkey(hotkey::Trigger),
}

impl ForegroundAction {
    fn raises_workbench(&self) -> bool {
        !matches!(self, Self::Hotkey(trigger) if trigger.slot >= FIRST_PROFILE_SLOT)
    }

    fn activate(self, app: &AppHandle) {
        let raises_workbench = self.raises_workbench();
        let Some(chrome) = app.try_state::<Chrome>() else {
            return;
        };
        let Some(project) = app.try_state::<Project>() else {
            return;
        };
        // Do not reveal the workbench while an authorized capture has hidden it.
        let Ok(foreground_permission) = project.capture.try_lock() else {
            return;
        };
        if let Self::Hotkey(trigger) = &self {
            let capture = chrome
                .runtime
                .try_lock()
                .ok()
                .and_then(|runtime| runtime.shortcut_capture(*trigger));
            if let Some(capture) = capture {
                drop(foreground_permission);
                confirm_shortcut_capture(app, *trigger, capture);
                return;
            }
        }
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
            Self::Hotkey(trigger) => {
                let Ok(runtime) = chrome.runtime.try_lock() else {
                    return;
                };
                let Some(action) = runtime.active_action(trigger.slot, Some(trigger.revision))
                else {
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
        if raises_workbench && let Some(window) = app.get_webview_window("main") {
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
        changed(app);
    }
}

fn confirm_shortcut_capture(app: &AppHandle, trigger: hotkey::Trigger, capture: ShortcutCapture) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let still_authorized = || {
            app.state::<Chrome>()
                .runtime
                .try_lock()
                .ok()
                .and_then(|runtime| runtime.shortcut_capture(trigger))
                .as_ref()
                == Some(&capture)
        };
        let result = crate::batch::capture_with_shortcut(
            &app,
            &window,
            &capture.profile_id,
            capture.route,
            capture.copy_index,
            still_authorized,
        );
        let notice = match result {
            Ok(Some(result)) => result.shortcut_notice(),
            Ok(None) => "已取消热键采集。".to_owned(),
            Err(error) => error,
        };
        let _ = app.emit_to(
            EventTarget::webview_window("main"),
            SHORTCUT_CAPTURE_EVENT,
            notice,
        );
    });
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
    runtime.start_worker(app.handle());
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkbenchWindowAction {
    State,
    Drag,
    Minimize,
    ToggleMaximize,
    Close,
}

#[tauri::command]
pub fn workbench_window(window: Window, action: WorkbenchWindowAction) -> UiResult<Option<bool>> {
    if window.label() != "main" {
        return Err("仅工作台可控制自身窗口。".into());
    }

    let result = match action {
        WorkbenchWindowAction::State => window.is_maximized().map(Some),
        WorkbenchWindowAction::Drag => window.start_dragging().map(|()| None),
        WorkbenchWindowAction::Minimize => window.minimize().map(|()| None),
        WorkbenchWindowAction::ToggleMaximize => window.is_maximized().and_then(|maximized| {
            if maximized {
                window.unmaximize().map(|()| Some(false))
            } else {
                window.maximize().map(|()| Some(true))
            }
        }),
        WorkbenchWindowAction::Close => window.close().map(|()| None),
    };
    result.map_err(|_| "无法控制 AITSnap 工作台窗口。".into())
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

pub(crate) fn preview_fps(app: &AppHandle) -> u8 {
    app.try_state::<Chrome>()
        .and_then(|state| {
            state
                .runtime
                .try_lock()
                .ok()
                .map(|runtime| runtime.preferences.preview_fps)
        })
        .unwrap_or(2)
}

pub(crate) fn legacy_preference_target(app: &AppHandle) -> UiResult<LegacyPreferenceTarget> {
    let state = app.state::<Chrome>();
    let runtime = state.runtime()?;
    Ok(LegacyPreferenceTarget {
        revision: runtime.revision.to_string(),
        start_in_tray: runtime.preferences.start_in_tray,
        preview_fps: runtime.preferences.preview_fps,
        rollback: runtime.preferences.available_legacy_rollback().cloned(),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyPreferenceTarget {
    pub(crate) revision: String,
    start_in_tray: bool,
    preview_fps: u8,
    pub(crate) rollback: Option<LegacyPreferenceRollback>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyRollbackReceipt {
    revision: String,
    startup: Option<bool>,
}

pub(crate) fn prepare_legacy_rollback(
    app: &AppHandle,
    reviewed: &str,
) -> UiResult<(LegacyPreferenceRollback, CaptureControlPreferenceSnapshot)> {
    let expected = reviewed.parse::<u64>().map_err(|_| "设置版本无效。")?;
    let state = app.state::<Chrome>();
    let runtime = state.runtime()?;
    if expected != runtime.revision {
        return Err("设置已更新。请重新核对撤回内容。".into());
    }
    runtime.ensure_editable()?;
    let rollback = runtime
        .preferences
        .available_legacy_rollback()
        .cloned()
        .ok_or("上次迁移已撤回，或相关设置已更改。")?;
    let (snapshot, mut on_disk) = app
        .state::<Project>()
        .workspace
        .snapshot_capture_control_preferences::<Preferences>(expected)
        .map_err(|error| error.to_string())?;
    on_disk.normalize()?;
    if on_disk != runtime.preferences {
        return Err("磁盘设置已更改。请重新打开工作区后核对。".into());
    }
    Ok((rollback, snapshot))
}

pub(crate) fn apply_legacy_rollback(
    app: &AppHandle,
    reviewed: &str,
    snapshot: &CaptureControlPreferenceSnapshot,
    confirmed: bool,
) -> UiResult<Option<LegacyRollbackReceipt>> {
    let expected = reviewed.parse::<u64>().map_err(|_| "设置版本无效。")?;
    let state = app.state::<Chrome>();
    let mut runtime = state.runtime()?;
    let Some((preferences, startup)) =
        runtime
            .preferences
            .plan_legacy_rollback(expected, runtime.revision, confirmed)?
    else {
        return Ok(None);
    };
    runtime.ensure_editable()?;
    let revision = app
        .state::<Project>()
        .workspace
        .save_capture_control_preferences_checked(snapshot, &preferences)
        .map_err(|error| error.to_string())?;
    runtime.preferences = preferences;
    runtime.revision = revision;
    drop(runtime);
    changed(app);
    Ok(Some(LegacyRollbackReceipt {
        revision: revision.to_string(),
        startup,
    }))
}

pub(crate) fn apply_legacy_preferences(
    app: &AppHandle,
    expected_revision: &str,
    source: &LegacySettingsSource,
    startup: Option<bool>,
    fps: Option<u8>,
) -> UiResult<String> {
    let expected = expected_revision
        .parse::<u64>()
        .map_err(|_| "设置版本无效。")?;
    if startup.is_none() && fps.is_none() {
        return Err("请选择至少一项可迁移的设置。".into());
    }
    let state = app.state::<Chrome>();
    let workspace = &app.state::<Project>().workspace;
    let mut runtime = state.runtime()?;
    runtime.ensure_editable()?;
    if runtime.revision != expected {
        return Err("设置已更新。请重新预览后再迁移。".into());
    }
    let mut preferences = runtime.preferences.clone();
    preferences.adopt_legacy_values(source, startup, fps);
    if preferences != runtime.preferences {
        let revision = workspace
            .save_capture_control_preferences(expected, &preferences)
            .map_err(|error| error.to_string())?;
        runtime.preferences = preferences;
        runtime.revision = revision;
    }
    let revision = runtime.revision.to_string();
    drop(runtime);
    changed(app);
    Ok(revision)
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
    fn legacy_rollback_restores_previous_values_and_provenance_with_unaffected_edits() {
        let first = LegacySettingsSource {
            archive: "document-0001.json".into(),
            sha256: "a".repeat(64),
            schema_version: 5,
        };
        let second = LegacySettingsSource {
            archive: "document-0002.json".into(),
            sha256: "b".repeat(64),
            schema_version: 6,
        };
        let mut preferences = Preferences::default();
        preferences.adopt_legacy_values(&first, Some(false), Some(1));
        preferences.adopt_legacy_values(&second, Some(true), Some(5));
        preferences.minimize_to_tray = true;
        let installed = preferences.clone();
        assert!(
            preferences
                .plan_legacy_rollback(3, 3, false)
                .unwrap()
                .is_none()
        );
        assert_eq!(preferences, installed);
        assert!(preferences.plan_legacy_rollback(2, 3, true).is_err());
        assert_eq!(preferences, installed);
        let (restored, startup) = preferences
            .plan_legacy_rollback(3, 3, true)
            .unwrap()
            .unwrap();
        assert_eq!(startup, Some(false));
        assert!(!restored.start_in_tray);
        assert_eq!(restored.preview_fps, 1);
        assert!(restored.minimize_to_tray);
        assert_eq!(restored.bindings(), installed.bindings());
        assert_eq!(restored.legacy_sources.startup.as_ref(), Some(&first));
        assert_eq!(restored.legacy_sources.preview_rate.as_ref(), Some(&first));
        assert!(restored.legacy_rollback.is_none());

        preferences.legacy_sources.startup = None;
        assert!(preferences.plan_legacy_rollback(4, 4, true).is_err());
    }

    #[test]
    fn legacy_preference_values_preserve_existing_shortcuts_and_minimize_policy() {
        let mut preferences = Preferences::default();
        let original = preferences.clone();
        let source = LegacySettingsSource {
            archive: String::from("document-0001.json"),
            sha256: "a".repeat(64),
            schema_version: 6,
        };
        preferences.adopt_legacy_values(&source, Some(true), Some(5));
        assert!(preferences.start_in_tray);
        assert_eq!(preferences.preview_fps, 5);
        assert_eq!(preferences.minimize_to_tray, original.minimize_to_tray);
        assert_eq!(preferences.bindings(), original.bindings());
        assert_eq!(preferences.legacy_sources.startup.as_ref(), Some(&source));
        assert_eq!(
            preferences.legacy_sources.preview_rate.as_ref(),
            Some(&source)
        );
        let readback = serde_json::to_string(&preferences).unwrap();
        assert_eq!(
            serde_json::from_str::<Preferences>(&readback).unwrap(),
            preferences
        );
    }

    #[test]
    fn fresh_press_replaces_stale_slot_without_needing_another_scheduled_callback() {
        let pending = PendingPresses::default();
        let old = hotkey::Trigger {
            slot: 0,
            revision: 4,
        };
        let fresh = hotkey::Trigger {
            slot: 0,
            revision: 5,
        };
        let other = hotkey::Trigger {
            slot: 1,
            revision: 5,
        };
        assert!(pending.enqueue(old));
        assert!(!pending.enqueue(fresh));
        assert!(!pending.enqueue(fresh));
        assert!(pending.enqueue(other));
        assert_eq!(pending.take(0), Some(fresh));
        assert_eq!(pending.take(0), None);
        assert_eq!(pending.take(1), Some(other));
        assert!(pending.enqueue(fresh));
    }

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
    fn saved_two_slot_settings_keep_their_serialized_shape() {
        let old = r#"{"schemaVersion":1,"primary":{"shortcut":"Ctrl+Shift+F8","action":{"kind":"workbench"}},"alternate":null,"startInTray":false,"minimizeToTray":false}"#;
        let mut settings: Preferences = serde_json::from_str(old).unwrap();
        assert_eq!(
            serde_json::to_value(&settings).unwrap(),
            serde_json::from_str::<serde_json::Value>(old).unwrap()
        );
        assert!(
            settings.normalize().unwrap()[FIRST_PROFILE_SLOT..]
                .iter()
                .all(Option::is_none)
        );

        settings.profile_shortcuts.copy.primary = "Alt+F16".into();
        assert!(
            settings.normalize().unwrap()[FIRST_PROFILE_SLOT..]
                .iter()
                .all(Option::is_none)
        );
        let restored: Preferences =
            serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
        assert_eq!(restored.profile_shortcuts.copy.primary, "Alt+F16");
        assert!(!restored.profile_shortcuts.copy.enabled);
    }

    #[test]
    fn enabled_groups_reject_conflicts_missing_profile_id_and_empty_pairs() {
        let mut settings = Preferences::default();
        settings.profile_shortcuts.save.enabled = true;
        assert!(settings.normalize().is_err());
        settings.profile_shortcuts.save.profile_id = "a".repeat(64);
        assert!(settings.normalize().is_err());
        settings.profile_shortcuts.save.primary = "shift + ctrl + f8".into();
        assert!(settings.normalize().is_err());
        settings.profile_shortcuts.save.primary = "Alt+F14".into();
        settings.profile_shortcuts.copy = settings.profile_shortcuts.save.clone();
        assert!(settings.normalize().is_err());
        settings.profile_shortcuts.copy.enabled = false;
        let chords = settings.normalize().unwrap();
        assert!(chords[2].is_some());
        assert!(chords[3..].iter().all(Option::is_none));
    }

    #[test]
    fn automatic_daily_report_is_off_for_old_preferences_and_reopens_after_explicit_save() {
        let temporary = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(temporary.path()).unwrap();
        let defaults = Runtime::load(&workspace).preferences;
        assert!(!defaults.offer_daily_report);
        assert!(
            !serde_json::to_value(&defaults)
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("offerDailyReport")
        );
        let enabled = Preferences {
            offer_daily_report: true,
            ..defaults
        };
        let revision = workspace
            .save_capture_control_preferences(0, &enabled)
            .unwrap();
        let reopened = Runtime::load(&workspace);
        assert!(reopened.preferences.offer_daily_report);
        assert_eq!(reopened.revision, revision);
        let cleared = Preferences {
            offer_daily_report: false,
            ..reopened.preferences
        };
        workspace
            .save_capture_control_preferences(revision, &cleared)
            .unwrap();
        assert!(!Runtime::load(&workspace).preferences.offer_daily_report);
    }

    #[test]
    fn grouped_shortcuts_do_not_raise_or_focus_the_workbench() {
        for slot in FIRST_PROFILE_SLOT..hotkey::SLOT_COUNT {
            let pressed = ForegroundAction::Hotkey(hotkey::Trigger { slot, revision: 0 });
            assert!(!pressed.raises_workbench());
        }
        assert!(ForegroundAction::Show.raises_workbench());
        assert!(
            ForegroundAction::Hotkey(hotkey::Trigger {
                slot: 0,
                revision: 0
            })
            .raises_workbench()
        );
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
        let missing: hotkey::Slots<bool> = std::array::from_fn(|slot| slot == 0);
        assert_eq!(runtime.missing_profiles, missing);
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
            profile_id: saved.id.clone(),
            route: Route::SaveAndCopy,
        };
        let mut preferences = Preferences::default();
        preferences.primary.as_mut().unwrap().action = action.clone();
        for (index, group) in preferences
            .profile_shortcuts
            .groups_mut()
            .into_iter()
            .enumerate()
        {
            *group = ProfileShortcutGroup {
                enabled: true,
                profile_id: saved.id.clone(),
                primary: format!("Ctrl+Alt+F{}", 13 + index * 2),
                alternate: format!("Ctrl+Alt+F{}", 14 + index * 2),
                ..ProfileShortcutGroup::default()
            };
        }
        workspace
            .save_capture_control_preferences(0, &preferences)
            .unwrap();
        let mut runtime = Runtime::load(&workspace);
        assert_eq!(runtime.active_action(0, None), Some(action));
        for (index, route) in [Route::Save, Route::Copy, Route::SaveAndCopy]
            .into_iter()
            .enumerate()
        {
            let first = FIRST_PROFILE_SLOT + index * 2;
            for slot in first..first + 2 {
                let intent = Selection::from(runtime.active_action(slot, None).unwrap());
                assert_eq!(intent.profile_id.as_deref(), Some(saved.id.as_str()));
                assert_eq!(intent.route, Some(route));
                // A real press also needs an active worker registration.
                assert!(
                    runtime
                        .active_action(slot, Some(runtime.generation))
                        .is_none()
                );
            }
        }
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
