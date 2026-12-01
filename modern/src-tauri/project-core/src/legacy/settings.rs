// SPDX-License-Identifier: Apache-2.0

use super::{ImportReceipt, InputKind, MAX_DOCUMENT_BYTES, MAX_INPUTS, contracts::Settings};
use crate::{
    ProjectError, Workspace,
    capture_profiles::{CaptureProfile, CaptureRegion},
    is_id, storage,
};
use aitsnap_capture_core::{Display, Rect};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ffi::OsStr;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LegacySettingsSource {
    pub archive: String,
    pub sha256: String,
    pub schema_version: u32,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacySettingsPreview {
    pub source: LegacySettingsSource,
    pub start_in_tray: Option<bool>,
    pub preview_fps: Option<u8>,
    pub profiles: Vec<LegacyProfilePreview>,
    pub archived_only: Vec<String>,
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

fn settings_sources(
    archive: &storage::Directory,
) -> Result<Vec<LegacySettingsSource>, ProjectError> {
    let receipt: ImportReceipt = archive.read_json("receipt.json", MAX_DOCUMENT_BYTES)?;
    if receipt.schema_version != 1 || !(1..=MAX_INPUTS).contains(&receipt.sources.len()) {
        return Err(ProjectError::Integrity(
            "legacy receipt schema or size changed",
        ));
    }
    let mut result = Vec::new();
    for (index, row) in receipt.sources.into_iter().enumerate() {
        if row.archive != format!("document-{:04}.json", index + 1) || !is_id(&row.sha256) {
            return Err(ProjectError::Integrity(
                "legacy receipt source identity changed",
            ));
        }
        if matches!(row.kind, InputKind::Settings) {
            result.push(LegacySettingsSource {
                archive: row.archive,
                sha256: row.sha256,
                schema_version: row.legacy_schema,
            });
        }
    }
    Ok(result)
}

impl Workspace {
    pub fn legacy_settings_sources(&self) -> Result<Vec<LegacySettingsSource>, ProjectError> {
        match self.root.child(OsStr::new("legacy"), false) {
            Ok(archive) => settings_sources(&archive),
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
        if !settings_sources(&archive)?.contains(source) {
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
    let mut archived_only: Vec<_> = settings
        .preferences
        .keys()
        .filter(|key| match key.as_str() {
            "startInTray" => start_in_tray.is_none(),
            "livePreview" => preview_fps.is_none(),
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
    for field in ["activeProfile", "scenes", "selectedSceneIds"] {
        if document.get(field).is_some() {
            archived_only.push(field.to_owned());
        }
    }
    archived_only.sort_unstable();
    archived_only.dedup();
    Ok(LegacySettingsPreview {
        source,
        start_in_tray,
        preview_fps,
        profiles,
        archived_only,
    })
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
    fn all_schemas_project_only_explicit_safe_values() {
        for version in 1..=6 {
            let preview = projected(fixture(version), version);
            assert_eq!(preview.start_in_tray, Some(true));
            assert_eq!(preview.preview_fps, Some(5));
            for field in [
                "activeProfile",
                "livePreview.enabled",
                "livePreview.followScreen",
                "outputDirectory",
                "saveHotkey",
                "wordReport",
            ] {
                assert!(preview.archived_only.iter().any(|name| name == field));
            }
            let serialized = serde_json::to_string(&preview).unwrap();
            assert!(!serialized.contains("C:/outside"));
            assert!(!serialized.contains("Ctrl+Alt+S"));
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
        let old = serde_json::to_vec(&fixture(6)).unwrap();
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
        workspace.preview_legacy_settings(&selection).unwrap();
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
        std::fs::write(&archived, b"changed synthetic archive").unwrap();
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
