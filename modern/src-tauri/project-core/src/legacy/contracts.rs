// SPDX-License-Identifier: Apache-2.0

use crate::ProjectError;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Settings {
    pub schema_version: u32,
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub active_profile: usize,
    #[serde(default)]
    pub scenes: Vec<Scene>,
    #[serde(default)]
    pub selected_scene_ids: Vec<String>,
    #[serde(flatten)]
    pub preferences: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Profile {
    pub id: String,
    #[serde(default)]
    regions: Vec<Region>,
    #[serde(default)]
    displays: Vec<Display>,
}

#[derive(Deserialize)]
struct Region {
    id: String,
    rect: [i32; 4],
}

#[derive(Deserialize)]
struct Display {
    id: String,
    rect: [i32; 4],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Scene {
    pub schema_version: u32,
    pub scene_id: String,
    pub revision: u32,
    pub name: String,
    pub canvas: Canvas,
    pub layers: Vec<Layer>,
    #[serde(default)]
    revision_created_at_utc: Option<String>,
    #[serde(default)]
    extensions: Option<BTreeMap<String, Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Canvas {
    pub width_px: u32,
    pub height_px: u32,
    pub background: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Layer {
    pub layer_id: String,
    pub source_region_id: String,
    #[serde(default)]
    pub source_artifact_id: Option<String>,
    pub z_index: i32,
    pub visible: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default = "yes")]
    pub preserve_aspect: bool,
    pub missing_source_policy: String,
    #[serde(default)]
    pub group_id: Option<String>,
    #[serde(default)]
    pub source_crop_px: Option<[i32; 4]>,
    pub destination: Destination,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Destination {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub rotation_deg: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Batch {
    pub schema_version: u32,
    pub batch_id: String,
    request_id: String,
    profile_id: String,
    pub profile_revision: u32,
    pub created_at_utc: String,
    captures: Vec<Value>,
    pub artifacts: Vec<Artifact>,
    status: String,
    #[serde(default)]
    pub extensions: BatchExtensions,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BatchExtensions {
    #[serde(default)]
    pub storage_layout: Option<String>,
    #[serde(default)]
    pub profile_snapshot: Option<Profile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Artifact {
    pub artifact_id: String,
    pub kind: String,
    pub save_status: String,
    #[serde(default)]
    pub relative_path: Option<String>,
    #[serde(default)]
    pub region_id: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
}

fn identity(value: &str) -> bool {
    !value.is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
}

fn physical_rect([x, y, width, height]: [i32; 4]) -> bool {
    width > 0 && height > 0 && x.checked_add(width).is_some() && y.checked_add(height).is_some()
}

impl Profile {
    fn validate(&self) -> Result<(), ProjectError> {
        if !identity(&self.id) || self.regions.len() > 256 || self.displays.len() > 64 {
            return Err(ProjectError::Integrity(
                "invalid legacy profile identity or size",
            ));
        }
        let mut regions = HashSet::new();
        for region in &self.regions {
            if !identity(&region.id) || !regions.insert(&region.id) || !physical_rect(region.rect) {
                return Err(ProjectError::Integrity("invalid legacy capture region"));
            }
        }
        let mut displays = HashSet::new();
        for display in &self.displays {
            if !identity(&display.id)
                || !displays.insert(&display.id)
                || !physical_rect(display.rect)
            {
                return Err(ProjectError::Integrity("invalid legacy calibrated display"));
            }
        }
        Ok(())
    }
}

impl Settings {
    pub(super) fn validate(&self) -> Result<(), ProjectError> {
        if !(1..=6).contains(&self.schema_version)
            || !(1..=128).contains(&self.profiles.len())
            || self.active_profile >= self.profiles.len()
            || self.scenes.len() > 128
            || self.selected_scene_ids.len() > 128
        {
            return Err(ProjectError::Integrity(
                "unsupported legacy settings or selected profile",
            ));
        }
        let known = [
            "outputDirectory",
            "format",
            "filenameTemplate",
            "saveHotkey",
            "copyHotkey",
            "bothHotkey",
            "clipboardRegion",
            "testId",
            "device",
            "station",
            "operator",
            "sequence",
            "startInTray",
            "outputMode",
            "wordReport",
            "appearance",
            "imagePathMode",
            "alternateHotkeys",
            "hotkeysEnabled",
            "livePreview",
        ];
        if self
            .preferences
            .keys()
            .any(|key| !known.contains(&key.as_str()))
        {
            return Err(ProjectError::Integrity("unknown legacy settings field"));
        }
        let mut profiles = HashSet::new();
        for profile in &self.profiles {
            profile.validate()?;
            if !profiles.insert(&profile.id) {
                return Err(ProjectError::Integrity("duplicate legacy profile identity"));
            }
        }
        let mut scenes = HashSet::new();
        for scene in &self.scenes {
            scene.validate()?;
            if !scenes.insert(&scene.scene_id) {
                return Err(ProjectError::Integrity("duplicate legacy scene identity"));
            }
        }
        if self
            .selected_scene_ids
            .iter()
            .any(|id| !scenes.contains(id))
        {
            return Err(ProjectError::Integrity(
                "selected legacy scene does not exist",
            ));
        }
        Ok(())
    }
}

impl Scene {
    pub(super) fn validate(&self) -> Result<(), ProjectError> {
        let color = self.canvas.background.as_bytes();
        if self.schema_version != 1
            || self.revision == 0
            || !identity(&self.scene_id)
            || !identity(&self.name)
            || self.canvas.width_px == 0
            || self.canvas.height_px == 0
            || u64::from(self.canvas.width_px) * u64::from(self.canvas.height_px) > 100_000_000
            || !matches!(color.len(), 7 | 9)
            || color.first() != Some(&b'#')
            || !color[1..].iter().all(u8::is_ascii_hexdigit)
            || self.layers.len() > 512
            || self
                .revision_created_at_utc
                .as_ref()
                .is_some_and(|text| !identity(text))
            || self.extensions.as_ref().is_some_and(|ext| ext.len() > 256)
        {
            return Err(ProjectError::Integrity(
                "unsupported legacy scene definition",
            ));
        }
        let mut layers = HashSet::new();
        for layer in &self.layers {
            let d = &layer.destination;
            if !identity(&layer.layer_id)
                || !layers.insert(&layer.layer_id)
                || !identity(&layer.source_region_id)
                || layer
                    .source_artifact_id
                    .as_ref()
                    .is_some_and(|id| !identity(id))
                || layer.group_id.as_ref().is_some_and(|id| !identity(id))
                || !d.rotation_deg.is_finite()
                || !(-1_000_000.0..=1_000_000.0).contains(&d.x)
                || !(-1_000_000.0..=1_000_000.0).contains(&d.y)
                || !(d.width > 0.0 && d.width <= 1_000_000.0)
                || !(d.height > 0.0 && d.height <= 1_000_000.0)
                || !matches!(
                    layer.missing_source_policy.as_str(),
                    "fail" | "skip" | "placeholder"
                )
                || layer
                    .source_crop_px
                    .is_some_and(|rect| !physical_rect(rect) || rect[0] < 0 || rect[1] < 0)
            {
                return Err(ProjectError::Integrity("invalid legacy scene layer"));
            }
        }
        Ok(())
    }

    pub(super) fn geometry_summary(&self) -> (usize, usize, usize) {
        let visible = self.layers.iter().filter(|layer| layer.visible).count();
        let locked = self.layers.iter().filter(|layer| layer.locked).count();
        let cropped = self
            .layers
            .iter()
            .filter(|layer| layer.source_crop_px.is_some())
            .count();
        (visible, locked, cropped)
    }
}

impl Batch {
    pub(super) fn validate(&self) -> Result<(), ProjectError> {
        if self.schema_version != 1
            || !identity(&self.batch_id)
            || !identity(&self.request_id)
            || !identity(&self.profile_id)
            || self.profile_revision == 0
            || !identity(&self.created_at_utc)
            || !matches!(self.status.as_str(), "CAPTURED" | "PARTIAL" | "FAILED")
            || self.captures.len() > 256
            || self.artifacts.len() > 512
            || !matches!(
                self.extensions.storage_layout.as_deref(),
                None | Some("batch" | "flat")
            )
        {
            return Err(ProjectError::Integrity("unsupported legacy capture batch"));
        }
        if let Some(profile) = &self.extensions.profile_snapshot {
            profile.validate()?;
            if profile.id != self.profile_id {
                return Err(ProjectError::Integrity(
                    "legacy profile snapshot does not match the batch",
                ));
            }
        }
        let mut identities = HashSet::new();
        let mut original_regions = HashSet::new();
        for artifact in &self.artifacts {
            if !identity(&artifact.artifact_id)
                || !identities.insert(&artifact.artifact_id)
                || !matches!(
                    artifact.kind.as_str(),
                    "ORIGINAL" | "COMPOSITE" | "WORD_DISPLAY_COPY"
                )
                || !matches!(
                    artifact.save_status.as_str(),
                    "PENDING" | "SAVED" | "FAILED"
                )
                || artifact.sha256.as_ref().is_some_and(|sha| {
                    sha.len() != 64 || !sha.bytes().all(|c| c.is_ascii_hexdigit())
                })
            {
                return Err(ProjectError::Integrity("invalid legacy batch artifact"));
            }
            if artifact.save_status == "SAVED" {
                if artifact
                    .relative_path
                    .as_ref()
                    .is_none_or(|path| !identity(path))
                {
                    return Err(ProjectError::Integrity(
                        "saved legacy artifact has no relative path",
                    ));
                }
                if artifact.kind == "ORIGINAL" {
                    let region = artifact.region_id.as_ref().filter(|id| identity(id));
                    if !region.is_some_and(|id| original_regions.insert(id)) {
                        return Err(ProjectError::Integrity(
                            "duplicate or missing original region",
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}
