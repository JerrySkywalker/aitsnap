// SPDX-License-Identifier: Apache-2.0

use super::{
    ImportReceipt, InputKind, MAX_DOCUMENT_BYTES, MAX_INPUTS,
    contracts::Settings,
    export_naming::{LegacyOriginalExportPreview, project_original_export},
};
use crate::{
    ProjectError, Workspace,
    capture_profiles::{CaptureProfile, CaptureRegion, LegacySettingsSource},
    is_id, storage,
    word::ReportLayout,
};
use aitsnap_capture_core::{Display, Rect};
use serde::Serialize;
use serde_json::Value;
use std::ffi::OsStr;

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacySettingsPreview {
    pub source: LegacySettingsSource,
    pub active_profile_index: usize,
    pub start_in_tray: Option<bool>,
    pub preview_fps: Option<u8>,
    pub color_mode: Option<LegacyColorMode>,
    pub shortcuts: Vec<LegacyShortcutPreview>,
    pub capture_context: LegacyCaptureContextPreview,
    pub word_report_layout: Option<ReportLayout>,
    pub word_report_automatic_name: bool,
    pub original_export: Option<LegacyOriginalExportPreview>,
    pub profiles: Vec<LegacyProfilePreview>,
    pub archived_only: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LegacyColorMode {
    Light,
    Dark,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyShortcutPreview {
    pub route: crate::CaptureBatchRoute,
    pub primary: Option<String>,
    pub alternate: Option<String>,
    pub was_enabled: Option<bool>,
}

fn project_shortcuts(document: &Value) -> Vec<LegacyShortcutPreview> {
    use crate::CaptureBatchRoute::*;
    let valid = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| {
                !text.is_empty() && text.len() <= 40 && !text.chars().any(char::is_control)
            })
            .map(str::to_owned)
    };
    let enabled = document
        .get("hotkeysEnabled")
        .and_then(Value::as_array)
        .filter(|items| items.len() == 3 && items.iter().all(Value::is_boolean));
    [
        (Save, "saveHotkey", "save"),
        (Copy, "copyHotkey", "copy"),
        (SaveAndCopy, "bothHotkey", "both"),
    ]
    .into_iter()
    .enumerate()
    .filter_map(|(index, (route, key, alternate_key))| {
        let primary = valid(document.get(key));
        let alternate = valid(
            document
                .get("alternateHotkeys")
                .and_then(|keys| keys.get(alternate_key)),
        );
        if primary.is_none() && alternate.is_none() {
            return None;
        }
        Some(LegacyShortcutPreview {
            route,
            primary,
            alternate,
            was_enabled: enabled.and_then(|items| items[index].as_bool()),
        })
    })
    .collect()
}

const CONTEXT_FIELDS: [&str; 5] = ["testId", "device", "station", "operator", "sequence"];
const MAX_CONTEXT_DRAFT_UNITS: usize = 256;
const MAX_EXACT_LEGACY_SEQUENCE: u64 = (1 << 53) - 1;

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyCaptureContextPreview {
    pub text: Option<String>,
    pub fields: Vec<LegacyContextField>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyContextField {
    name: &'static str,
    state: LegacyContextState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum LegacyContextState {
    Missing,
    Empty,
    Ready,
    Unsupported,
    TooLong,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyProfilePreview {
    pub index: usize,
    pub name: String,
    pub regions: Vec<CaptureRegion>,
    pub eligibility_issue: Option<&'static str>,
    #[serde(skip)]
    calibration: Vec<LegacyDisplay>,
}

#[derive(Debug, PartialEq, Eq)]
struct LegacyDisplay {
    id: String,
    rect: Rect,
    rotation: i64,
}

impl LegacyProfilePreview {
    pub fn calibrated_profile(
        &self,
        displays: Vec<Display>,
    ) -> Result<CaptureProfile, ProjectError> {
        if let Some(issue) = self.eligibility_issue {
            return Err(ProjectError::Invalid(issue));
        }
        if displays.len() != self.calibration.len()
            || self.calibration.iter().any(|old| {
                old.rotation != 0
                    || !displays
                        .iter()
                        .any(|now| now.id == old.id && now.bounds == old.rect)
            })
        {
            return Err(ProjectError::Conflict(
                "legacy calibration does not match the current display layout",
            ));
        }
        let profile = CaptureProfile {
            regions: self.regions.clone(),
            displays,
        };
        crate::capture_profiles::validate(&profile)?;
        Ok(profile)
    }
}

fn settings_sources(receipt: &ImportReceipt) -> Result<Vec<LegacySettingsSource>, ProjectError> {
    if receipt.schema_version != 1 || !(1..=MAX_INPUTS).contains(&receipt.sources.len()) {
        return Err(ProjectError::Integrity(
            "legacy receipt schema or size changed",
        ));
    }
    let mut result = Vec::new();
    for (index, row) in receipt.sources.iter().enumerate() {
        if row.archive != format!("document-{:04}.json", index + 1) || !is_id(&row.sha256) {
            return Err(ProjectError::Integrity(
                "legacy receipt source identity changed",
            ));
        }
        if matches!(row.kind, InputKind::Settings) {
            result.push(LegacySettingsSource {
                archive: row.archive.clone(),
                sha256: row.sha256.clone(),
                schema_version: row.legacy_schema,
            });
        }
    }
    Ok(result)
}

impl Workspace {
    pub fn legacy_settings_sources(&self) -> Result<Vec<LegacySettingsSource>, ProjectError> {
        match self.root.child(OsStr::new("legacy"), false) {
            Ok(archive) => {
                settings_sources(&archive.read_json("receipt.json", MAX_DOCUMENT_BYTES)?)
            }
            Err(ProjectError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(Vec::new())
            }
            Err(error) => Err(error),
        }
    }

    pub fn preview_legacy_settings(
        &self,
        source: &LegacySettingsSource,
    ) -> Result<LegacySettingsPreview, ProjectError> {
        let archive = self.root.child(OsStr::new("legacy"), false)?;
        let receipt = archive.read_json("receipt.json", MAX_DOCUMENT_BYTES)?;
        verified_settings(&archive, &receipt, source)
    }
}

pub(super) fn verified_settings(
    archive: &storage::Directory,
    receipt: &ImportReceipt,
    source: &LegacySettingsSource,
) -> Result<LegacySettingsPreview, ProjectError> {
    if !settings_sources(receipt)?.contains(source) {
        return Err(ProjectError::Conflict(
            "selected legacy settings source changed",
        ));
    }
    let bytes = archive.read_bounded(&source.archive, MAX_DOCUMENT_BYTES)?;
    if storage::sha256(&bytes) != source.sha256 {
        return Err(ProjectError::Integrity(
            "archived legacy settings digest changed",
        ));
    }
    project(&bytes, source.clone())
}

fn project(
    bytes: &[u8],
    source: LegacySettingsSource,
) -> Result<LegacySettingsPreview, ProjectError> {
    let unsupported = || ProjectError::Integrity("invalid archived legacy settings");
    let settings: Settings = serde_json::from_slice(bytes).map_err(|_| unsupported())?;
    settings.validate()?;
    if settings.schema_version != source.schema_version {
        return Err(ProjectError::Integrity(
            "archived legacy settings schema changed",
        ));
    }
    let document: Value = serde_json::from_slice(bytes).map_err(|_| unsupported())?;
    let profiles = document
        .get("profiles")
        .and_then(Value::as_array)
        .ok_or_else(unsupported)?;
    let profiles = profiles
        .iter()
        .enumerate()
        .map(|(index, value)| preview_profile(index, value))
        .collect();

    let start_in_tray = document.get("startInTray").and_then(Value::as_bool);
    let live = document.get("livePreview");
    let preview_fps = live
        .filter(|setting| {
            setting
                .get("followScreen")
                .is_none_or(|value| value.as_bool() == Some(false))
        })
        .and_then(|setting| setting.get("fps"))
        .and_then(Value::as_u64)
        .filter(|rate| matches!(*rate, 1 | 2 | 5))
        .map(|rate| rate as u8);
    let color_mode = match document["appearance"]["colorMode"].as_str() {
        Some("light") => Some(LegacyColorMode::Light),
        Some("dark") => Some(LegacyColorMode::Dark),
        _ => None,
    };
    let shortcuts = project_shortcuts(&document);
    let capture_context = project_capture_context(&document)?;
    let report = document.get("wordReport");
    let word_report_layout = match report
        .and_then(|setting| setting.get("layout"))
        .and_then(Value::as_str)
    {
        Some("inline") => Some(ReportLayout::Inline),
        Some("table") => Some(ReportLayout::Table),
        _ => None,
    };
    let word_report_automatic_name = report
        .and_then(|value| value.get("targetMode"))
        .and_then(Value::as_str)
        == Some("automatic");
    let original_export = project_original_export(&document);
    let mut archived_only: Vec<_> = settings
        .preferences
        .keys()
        .filter(|key| match key.as_str() {
            "startInTray" => start_in_tray.is_none(),
            "livePreview" => preview_fps.is_none(),
            "wordReport" => word_report_layout.is_none(),
            "appearance" => color_mode.is_none(),
            "saveHotkey" => !shortcuts.iter().any(|group| {
                group.route == crate::CaptureBatchRoute::Save && group.primary.is_some()
            }),
            "copyHotkey" => !shortcuts.iter().any(|group| {
                group.route == crate::CaptureBatchRoute::Copy && group.primary.is_some()
            }),
            "bothHotkey" => !shortcuts.iter().any(|group| {
                group.route == crate::CaptureBatchRoute::SaveAndCopy && group.primary.is_some()
            }),
            "format" => original_export.is_none(),
            "filenameTemplate" => original_export
                .as_ref()
                .is_none_or(|export| export.name_issue.is_some()),
            name if CONTEXT_FIELDS.contains(&name) => {
                capture_context.text.is_none()
                    || capture_context
                        .fields
                        .iter()
                        .any(|field| field.name == name && field.state != LegacyContextState::Ready)
            }
            _ => true,
        })
        .cloned()
        .collect();
    if let Some(live) = live
        .and_then(Value::as_object)
        .filter(|_| preview_fps.is_some())
    {
        archived_only.extend(live.keys().filter_map(|key| match key.as_str() {
            "enabled" => Some("livePreview.enabled".to_owned()),
            "followScreen" => Some("livePreview.followScreen".to_owned()),
            "fps" => None,
            _ => Some("livePreview.otherFields".to_owned()),
        }));
    }
    if let Some(appearance) = document["appearance"]
        .as_object()
        .filter(|_| color_mode.is_some())
    {
        archived_only.extend(
            appearance
                .keys()
                .filter(|key| *key != "colorMode")
                .map(|key| format!("appearance.{key}")),
        );
    }
    if let Some(report) = report
        .and_then(Value::as_object)
        .filter(|_| word_report_layout.is_some())
    {
        archived_only.extend(report.keys().filter_map(|key| match key.as_str() {
            "enabled" => Some("wordReport.enabled".to_owned()),
            "documentPath" => Some("wordReport.documentPath".to_owned()),
            "targetMode" => Some("wordReport.targetMode".to_owned()),
            "itemMode" => Some("wordReport.itemMode".to_owned()),
            "text" => Some("wordReport.text".to_owned()),
            "layout" => None,
            _ => Some("wordReport.otherFields".to_owned()),
        }));
    }
    for field in [
        "sceneIds",
        "outputMode",
        "clipboardSelection",
        "nextRegionNumber",
        "revision",
    ] {
        if document["profiles"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row.get(field).is_some()))
        {
            archived_only.push(format!("profiles.{field}"));
        }
    }
    if document["profiles"].as_array().is_some_and(|rows| {
        rows.iter()
            .filter_map(|row| row["regions"].as_array())
            .flatten()
            .any(|region| region.get("displayNumber").is_some())
    }) {
        archived_only.push("profiles.regions.displayNumber".into());
    }
    for field in ["scenes", "selectedSceneIds"] {
        if document.get(field).is_some() {
            archived_only.push(field.to_owned());
        }
    }
    archived_only.sort_unstable();
    archived_only.dedup();
    Ok(LegacySettingsPreview {
        source,
        active_profile_index: settings.active_profile,
        start_in_tray,
        preview_fps,
        color_mode,
        shortcuts,
        capture_context,
        word_report_layout,
        word_report_automatic_name,
        original_export,
        profiles,
        archived_only,
    })
}

fn context_state(name: &str, value: Option<&Value>) -> LegacyContextState {
    let Some(value) = value else {
        return LegacyContextState::Missing;
    };
    if name == "sequence" {
        return if value
            .as_u64()
            .is_some_and(|sequence| sequence <= MAX_EXACT_LEGACY_SEQUENCE)
        {
            LegacyContextState::Ready
        } else {
            LegacyContextState::Unsupported
        };
    }
    let Some(text) = value.as_str() else {
        return LegacyContextState::Unsupported;
    };
    if text.chars().any(|character| character.is_control()
        || matches!(character, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) {
        return LegacyContextState::Unsupported;
    }
    if text.trim().is_empty() {
        return LegacyContextState::Empty;
    }
    if text
        .encode_utf16()
        .take(MAX_CONTEXT_DRAFT_UNITS + 1)
        .count()
        > MAX_CONTEXT_DRAFT_UNITS
    {
        return LegacyContextState::TooLong;
    }
    LegacyContextState::Ready
}

fn project_capture_context(document: &Value) -> Result<LegacyCaptureContextPreview, ProjectError> {
    let mut fields: Vec<_> = CONTEXT_FIELDS
        .into_iter()
        .map(|name| LegacyContextField {
            name,
            state: context_state(name, document.get(name)),
        })
        .collect();
    let mut text = None;
    if !fields.iter().any(|field| {
        matches!(
            field.state,
            LegacyContextState::Unsupported | LegacyContextState::TooLong
        )
    }) {
        let entries = fields
            .iter()
            .filter(|field| field.state == LegacyContextState::Ready)
            .map(|field| {
                serde_json::to_string(&document[field.name])
                    .map(|value| format!("\"{}\":{value}", field.name))
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| ProjectError::Integrity("legacy capture context cannot be represented"))?;
        if !entries.is_empty() {
            let draft = format!("{{{}}}", entries.join(","));
            if draft.encode_utf16().count() <= MAX_CONTEXT_DRAFT_UNITS
                && crate::check_context(&draft).is_ok()
            {
                text = Some(draft);
            } else {
                for field in &mut fields {
                    if field.state == LegacyContextState::Ready {
                        field.state = LegacyContextState::TooLong;
                    }
                }
            }
        }
    }
    Ok(LegacyCaptureContextPreview { text, fields })
}

fn preview_profile(index: usize, field: &Value) -> LegacyProfilePreview {
    let name = field
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let name = if valid_name(name, 128) {
        name.to_owned()
    } else {
        format!("旧版配置 {}", index + 1)
    };
    let mut profile = LegacyProfilePreview {
        index,
        name,
        regions: Vec::new(),
        eligibility_issue: None,
        calibration: Vec::new(),
    };
    match profile_data(field) {
        Ok((regions, calibration)) => {
            profile.regions = regions;
            profile.calibration = calibration;
        }
        Err(issue) => profile.eligibility_issue = Some(issue),
    }
    profile
}

fn profile_data(field: &Value) -> Result<(Vec<CaptureRegion>, Vec<LegacyDisplay>), &'static str> {
    let regions = field
        .get("regions")
        .and_then(Value::as_array)
        .filter(|regions| (1..=16).contains(&regions.len()))
        .ok_or("legacy profile requires 1 through 16 representable regions")?;
    let displays = field
        .get("displays")
        .and_then(Value::as_array)
        .filter(|displays| (1..=32).contains(&displays.len()))
        .ok_or("legacy profile has no supported calibrated display layout")?;
    let mut names = std::collections::HashSet::new();
    let regions = regions
        .iter()
        .map(|entry| {
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| valid_name(name, 60))
                .ok_or("legacy region has no supported name")?;
            if !names.insert(name) {
                return Err("legacy region names are not unique");
            }
            let enabled = match entry.get("enabled") {
                None => true,
                Some(value) => value
                    .as_bool()
                    .ok_or("legacy region enable state is not Boolean")?,
            };
            Ok(CaptureRegion {
                name: name.into(),
                enabled,
                rect: rect(entry)?,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let displays = displays
        .iter()
        .map(|entry| {
            let rotation = match entry.get("rotation") {
                None => 0,
                Some(value) => value
                    .as_i64()
                    .ok_or("legacy display rotation is not an integer")?,
            };
            if rotation != 0 {
                return Err("rotated legacy display calibration requires manual review");
            }
            let id = entry
                .get("id")
                .and_then(Value::as_str)
                .ok_or("legacy display has no stable identity")?;
            Ok(LegacyDisplay {
                id: id.into(),
                rect: rect(entry)?,
                rotation,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((regions, displays))
}

fn rect(value: &Value) -> Result<Rect, &'static str> {
    let raw: [i32; 4] = serde_json::from_value(value.get("rect").cloned().unwrap_or(Value::Null))
        .map_err(|_| "legacy physical rectangle is invalid")?;
    let [x, y, width, height] = raw;
    let width = u32::try_from(width).map_err(|_| "legacy physical rectangle is invalid")?;
    let height = u32::try_from(height).map_err(|_| "legacy physical rectangle is invalid")?;
    Ok(Rect {
        x,
        y,
        width,
        height,
    })
}

fn valid_name(name: &str, maximum: usize) -> bool {
    !name.is_empty() && name.len() <= maximum && !name.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(version: u32) -> Value {
        json!({
            "schemaVersion": version,
            "profiles": [{"id":"legacy-profile","name":"Calibrated",
                "regions":[{"id":"region","name":"Left","rect":[-40,3,15,14],"enabled":false}],
                "displays":[{"id":"owned-display","rect":[-80,0,80,50],"rotation":0}],
                "clipboardSelection":"region","outputMode":"both"}],
            "activeProfile":0,
            "startInTray":true,
            "livePreview":{"enabled":true,"fps":5,"followScreen":false},
            "outputDirectory":"C:/outside",
            "saveHotkey":"Ctrl+Alt+S",
            "wordReport":{"enabled":true,"documentPath":"C:/outside/report.docx"}
        })
    }

    #[test]
    fn only_plain_legacy_theme_and_bounded_shortcut_fields_are_projected() {
        let mut settings = fixture(6);
        settings["appearance"] = json!({"colorMode":"dark","language":"zh-CN"});
        settings["alternateHotkeys"] = json!({"copy":" Ctrl+F11 ", "both":"no\ncontrol"});
        settings["hotkeysEnabled"] = json!([true, false, true]);
        let preview = projected(settings.clone(), 6);
        assert_eq!(preview.color_mode, Some(LegacyColorMode::Dark));
        assert!(
            preview
                .archived_only
                .iter()
                .any(|field| field == "appearance.language")
        );
        assert_eq!(preview.shortcuts.len(), 2);
        let copy = &preview.shortcuts[1];
        assert_eq!(copy.route, crate::CaptureBatchRoute::Copy);
        assert_eq!(copy.alternate.as_deref(), Some("Ctrl+F11"));
        assert_eq!(copy.primary, None);
        assert_eq!(copy.was_enabled, Some(false));

        settings["appearance"]["colorMode"] = json!("oled");
        settings["hotkeysEnabled"] = json!([true, "unexpected", false]);
        let unsupported = projected(settings, 6);
        assert_eq!(unsupported.color_mode, None);
        assert!(
            unsupported
                .shortcuts
                .iter()
                .all(|group| group.was_enabled.is_none())
        );
    }

    fn projected(value: Value, version: u32) -> LegacySettingsPreview {
        let bytes = serde_json::to_vec(&value).unwrap();
        let source = LegacySettingsSource {
            archive: "document-0001.json".into(),
            sha256: storage::sha256(&bytes),
            schema_version: version,
        };
        project(&bytes, source).unwrap()
    }

    fn displays() -> Vec<Display> {
        vec![Display {
            id: "owned-display".into(),
            bounds: Rect {
                x: -80,
                y: 0,
                width: 80,
                height: 50,
            },
            dpi_x: Some(144),
            dpi_y: Some(144),
            primary: true,
        }]
    }

    #[test]
    fn legacy_capture_context_projects_exact_named_values_across_all_versions() {
        for version in 1..=6 {
            let mut input = fixture(version);
            input["testId"] = json!("SYN-08");
            input["device"] = json!(" 设备 \"仿真\" ");
            input["station"] = json!("test-lab");
            input["operator"] = json!("synthetic");
            input["sequence"] = json!(0);
            let preview = projected(input, version);
            let draft = preview.capture_context.text.unwrap();
            let value: Value = serde_json::from_str(&draft).unwrap();
            assert_eq!(
                value,
                json!({
                    "testId":"SYN-08", "device":" 设备 \"仿真\" ", "station":"test-lab",
                    "operator":"synthetic", "sequence":0
                })
            );
            assert!(draft.starts_with("{\"testId\":"));
            assert!(
                preview
                    .capture_context
                    .fields
                    .iter()
                    .all(|field| field.state == LegacyContextState::Ready)
            );
            assert!(
                !preview
                    .archived_only
                    .iter()
                    .any(|name| CONTEXT_FIELDS.contains(&name.as_str()))
            );
        }
    }

    #[test]
    fn legacy_capture_context_distinguishes_missing_empty_and_unrepresentable_fields() {
        let mut input = fixture(6);
        input["testId"] = json!("");
        input["device"] = json!("fixture");
        input["station"] = json!(" \t hidden");
        input["sequence"] = json!(1.25);
        let preview = projected(input, 6);
        assert_eq!(preview.capture_context.text, None);
        assert_eq!(
            preview
                .capture_context
                .fields
                .iter()
                .map(|field| (field.name, field.state))
                .collect::<Vec<_>>(),
            vec![
                ("testId", LegacyContextState::Empty),
                ("device", LegacyContextState::Ready),
                ("station", LegacyContextState::Unsupported),
                ("operator", LegacyContextState::Missing),
                ("sequence", LegacyContextState::Unsupported),
            ],
        );
        assert!(preview.archived_only.iter().any(|name| name == "sequence"));
        assert!(preview.archived_only.iter().any(|name| name == "device"));
        assert_eq!(
            context_state("operator", Some(&json!("spoof\u{202e}"))),
            LegacyContextState::Unsupported
        );
        assert_eq!(
            context_state("sequence", Some(&json!(-1))),
            LegacyContextState::Unsupported
        );
        assert_eq!(
            context_state("sequence", Some(&json!(9_007_199_254_740_992u64))),
            LegacyContextState::Unsupported
        );
        assert_eq!(
            context_state("sequence", Some(&json!(MAX_EXACT_LEGACY_SEQUENCE))),
            LegacyContextState::Ready
        );
    }

    #[test]
    fn legacy_capture_context_refuses_overlong_draft_without_truncation() {
        let mut input = fixture(6);
        input["testId"] = json!("🛰".repeat(92));
        input["device"] = json!("x".repeat(72));
        let preview = projected(input, 6);
        assert!(preview.capture_context.text.is_none());
        assert_eq!(
            preview.capture_context.fields[0].state,
            LegacyContextState::TooLong
        );
        assert_eq!(
            preview.capture_context.fields[1].state,
            LegacyContextState::TooLong
        );
        let mut empty = fixture(6);
        empty["device"] = json!("  ");
        let preview = projected(empty, 6);
        assert!(preview.capture_context.text.is_none());
        assert_eq!(
            preview.capture_context.fields[0].state,
            LegacyContextState::Missing
        );
        assert_eq!(
            preview.capture_context.fields[1].state,
            LegacyContextState::Empty
        );
    }

    #[test]
    fn legacy_active_profile_index_keeps_the_reviewed_second_profile() {
        let mut input = fixture(6);
        let mut second = input["profiles"][0].clone();
        second["id"] = json!("legacy-profile-2");
        second["name"] = json!("Chosen old profile");
        second["regions"][0]["name"] = json!("Chosen old region");
        input["profiles"].as_array_mut().unwrap().push(second);
        input["activeProfile"] = json!(1);

        let preview = projected(input, 6);
        assert_eq!(preview.active_profile_index, 1);
        assert_eq!(preview.profiles[0].name, "Calibrated");
        let chosen = &preview.profiles[preview.active_profile_index];
        assert_eq!(chosen.index, 1);
        assert_eq!(chosen.name, "Chosen old profile");
        let calibrated = chosen.calibrated_profile(displays()).unwrap();
        assert_eq!(calibrated.regions[0].name, "Chosen old region");
        assert!(!calibrated.regions[0].enabled);
        assert_eq!(
            serde_json::to_value(&preview).unwrap()["activeProfileIndex"],
            1
        );
    }

    #[test]
    fn explicit_original_export_suggestion_projects_across_legacy_schemas() {
        for version in 1..=6 {
            let mut input = fixture(version);
            input["format"] = json!("JPEG");
            input["filenameTemplate"] = json!("Readback 2");
            let preview = projected(input.clone(), version);
            assert_eq!(preview.source.schema_version, version);
            assert_eq!(
                preview.original_export.unwrap().suggested_name,
                "Readback 2.jpeg"
            );
            assert!(
                !preview
                    .archived_only
                    .iter()
                    .any(|field| field == "filenameTemplate" || field == "format")
            );
            input["filenameTemplate"] = json!("{datetime}-{region}");
            let partial = projected(input, version);
            assert_eq!(
                partial.original_export.unwrap().suggested_name,
                "capture.jpeg"
            );
            assert!(
                partial
                    .archived_only
                    .iter()
                    .any(|field| field == "filenameTemplate")
            );
        }
    }

    #[test]
    fn only_explicit_automatic_mode_offers_a_word_report_name() {
        for version in 1..=6 {
            let base = fixture(version);
            for (target, supported) in [
                (json!("automatic"), true),
                (json!("specified"), false),
                (json!("AUTO"), false),
                (json!(3), false),
                (Value::Null, false),
            ] {
                let mut input = base.clone();
                input["wordReport"] = json!({
                    "targetMode": target,
                    "documentPath": "C:/ignored/legacy.docx",
                });
                let encoded = serde_json::to_value(projected(input, version)).unwrap();
                assert_eq!(encoded["wordReportAutomaticName"], supported);
                assert!(!encoded.to_string().contains("C:/ignored/"));
            }
            let mut absent = base;
            absent.as_object_mut().unwrap().remove("wordReport");
            assert!(!projected(absent, version).word_report_automatic_name);
        }
    }

    #[test]
    fn only_explicit_word_report_layout_values_project_across_legacy_schemas() {
        for version in 1..=6 {
            let base = fixture(version);
            let missing = projected(base.clone(), version);
            assert_eq!(missing.word_report_layout, None);
            assert!(
                missing
                    .archived_only
                    .iter()
                    .any(|name| name == "wordReport")
            );
            let mut without_report = base.clone();
            without_report.as_object_mut().unwrap().remove("wordReport");
            assert_eq!(projected(without_report, version).word_report_layout, None);
            for (value, expected) in [
                ("inline", ReportLayout::Inline),
                ("table", ReportLayout::Table),
            ] {
                let mut input = base.clone();
                input["wordReport"] = json!({
                    "layout": value,
                    "enabled": true,
                    "documentPath": "C:/outside/report.docx",
                    "targetMode": "specified",
                    "itemMode": "composites",
                    "text": {"titleTemplate": "archive only"},
                    "other": "archive only",
                });
                let preview = projected(input, version);
                assert_eq!(preview.word_report_layout, Some(expected));
                assert_eq!(
                    serde_json::to_value(&preview).unwrap()["wordReportLayout"],
                    value
                );
                assert_eq!(
                    preview
                        .archived_only
                        .iter()
                        .filter(|name| name.starts_with("wordReport"))
                        .map(String::as_str)
                        .collect::<Vec<_>>(),
                    [
                        "wordReport.documentPath",
                        "wordReport.enabled",
                        "wordReport.itemMode",
                        "wordReport.otherFields",
                        "wordReport.targetMode",
                        "wordReport.text",
                    ]
                );
            }
            for invalid in [
                json!(null),
                json!(false),
                json!("TABLE"),
                json!("table "),
                json!("columns"),
            ] {
                let mut input = base.clone();
                input["wordReport"]["layout"] = invalid;
                let preview = projected(input, version);
                assert_eq!(preview.word_report_layout, None);
                assert!(
                    preview
                        .archived_only
                        .iter()
                        .any(|name| name == "wordReport")
                );
            }
        }
    }

    #[test]
    fn all_schemas_project_only_explicit_safe_values() {
        for version in 1..=6 {
            let preview = projected(fixture(version), version);
            assert_eq!(preview.start_in_tray, Some(true));
            assert_eq!(preview.preview_fps, Some(5));
            assert_eq!(preview.active_profile_index, 0);
            for field in [
                "livePreview.enabled",
                "livePreview.followScreen",
                "outputDirectory",
                "wordReport",
            ] {
                assert!(preview.archived_only.iter().any(|name| name == field));
            }
            let serialized = serde_json::to_string(&preview).unwrap();
            assert!(!serialized.contains("C:/outside"));
            assert_eq!(preview.shortcuts.len(), 1);
            assert_eq!(preview.shortcuts[0].primary.as_deref(), Some("Ctrl+Alt+S"));
            assert_eq!(preview.shortcuts[0].was_enabled, None);
            let profile = preview.profiles[0].calibrated_profile(displays()).unwrap();
            assert_eq!(profile.regions[0].rect.x, -40);
            assert!(!profile.regions[0].enabled);
            assert_eq!(profile.displays[0].dpi_x, Some(144));
        }
    }

    #[cfg(windows)]
    #[test]
    fn explicit_apply_reuses_the_same_profile_and_refuses_archive_changes() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().join("owned-workspace");
        let workspace = Workspace::ensure_root(path.clone(), true).unwrap();
        let archive = workspace.root.child(OsStr::new("legacy"), true).unwrap();
        let mut settings = fixture(6);
        settings["wordReport"]["layout"] = json!("table");
        settings["format"] = json!("BMP");
        settings["filenameTemplate"] = json!("Owned fixture");
        let old = serde_json::to_vec(&settings).unwrap();
        let sha256 = storage::sha256(&old);
        let manifest = json!({"schema_version":1,"artifacts":[],
            "sources":[{"kind":"settings","archive":"document-0001.json",
                "sha256":sha256,"legacy_schema":6,"details":null}]});
        archive
            .publish(OsStr::new("document-0001.json"), &old)
            .unwrap();
        archive
            .publish(
                OsStr::new("receipt.json"),
                &serde_json::to_vec(&manifest).unwrap(),
            )
            .unwrap();

        let selection = workspace.legacy_settings_sources().unwrap().remove(0);
        let export = workspace
            .preview_legacy_settings(&selection)
            .unwrap()
            .original_export
            .unwrap();
        assert_eq!(export.suggested_name, "Owned fixture.bmp");
        let wrong_schema = LegacySettingsSource {
            schema_version: 5,
            ..selection.clone()
        };
        assert!(workspace.preview_legacy_settings(&wrong_schema).is_err());
        assert_eq!(
            workspace
                .preview_legacy_settings(&selection)
                .unwrap()
                .word_report_layout,
            Some(ReportLayout::Table)
        );
        assert!(workspace.list_capture_profiles().unwrap().is_empty());
        let saved = workspace
            .save_legacy_capture_profile(&selection, 0, displays())
            .unwrap();
        assert_eq!(
            saved,
            workspace
                .save_legacy_capture_profile(&selection, 0, displays())
                .unwrap()
        );
        assert_eq!(
            workspace.list_capture_profiles().unwrap(),
            vec![saved.clone()]
        );
        let record: Value = serde_json::from_slice(
            &std::fs::read(
                path.join("capture-profiles")
                    .join(format!("{}.json", saved.id)),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(record["legacyOrigin"]["source"]["sha256"], selection.sha256);
        assert_eq!(record["legacyOrigin"]["profileIndex"], 0);
        let archived = path.join("legacy").join(&selection.archive);
        assert_eq!(std::fs::read(&archived).unwrap(), old);
        settings["wordReport"]["layout"] = json!("inline");
        settings["filenameTemplate"] = json!("Changed after selection");
        std::fs::write(&archived, serde_json::to_vec(&settings).unwrap()).unwrap();
        assert!(workspace.preview_legacy_settings(&selection).is_err());
        assert!(
            workspace
                .save_legacy_capture_profile(&selection, 0, displays())
                .is_err()
        );
        assert_eq!(workspace.list_capture_profiles().unwrap(), vec![saved]);
    }

    #[test]
    fn obsolete_refresh_and_invalid_calibration_remain_archived() {
        let mut source = fixture(6);
        source["livePreview"]["followScreen"] = json!(true);
        let preview = projected(source.clone(), 6);
        assert_eq!(preview.preview_fps, None);
        let mut moved = displays();
        moved[0].bounds.x -= 1;
        assert!(preview.profiles[0].calibrated_profile(moved).is_err());
        source["profiles"][0]["displays"][0]["rotation"] = json!(90);
        let preview = projected(source, 6);
        assert!(preview.profiles[0].eligibility_issue.is_some());
        assert!(preview.profiles[0].calibrated_profile(displays()).is_err());
    }
}
