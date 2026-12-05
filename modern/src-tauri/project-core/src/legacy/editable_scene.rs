// SPDX-License-Identifier: Apache-2.0

use super::{
    ImportReceipt, InputKind, MAX_DOCUMENT_BYTES, contracts, from_json, renderer,
    verify_migrated_original, verify_receipt_bindings,
};
use crate::{
    Layer, LayerOptions, MissingSource, ProjectError, Scene, SourceCrop, Workspace, storage,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
};

const MAX_CHOICES: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LegacySceneChoice {
    pub archive: String,
    pub source_sha256: String,
    pub scene_id: String,
    pub revision: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacySceneTemplate {
    pub choice: LegacySceneChoice,
    pub name: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacySceneSources {
    pub templates: Vec<LegacySceneTemplate>,
    pub batches: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacySceneDraft {
    pub name: String,
    pub scene: Scene,
}

fn read_scenes(
    archive: &storage::Directory,
    source: &super::SourceReceipt,
) -> Result<Vec<contracts::Scene>, ProjectError> {
    let raw = archive.read_bounded(&source.archive, MAX_DOCUMENT_BYTES)?;
    if storage::sha256(&raw) != source.sha256 {
        return Err(ProjectError::Integrity(
            "archived legacy scene source changed",
        ));
    }
    match source.kind {
        InputKind::Scene => Ok(vec![from_json(&raw)?]),
        InputKind::Settings => {
            let settings: contracts::Settings = from_json(&raw)?;
            settings.validate()?;
            Ok(settings.scenes)
        }
        _ => Err(ProjectError::Invalid(
            "choose an archived scene or settings document",
        )),
    }
}

impl Workspace {
    pub fn legacy_scene_sources(&self) -> Result<LegacySceneSources, ProjectError> {
        let archive = match self.root.child(OsStr::new("legacy"), false) {
            Ok(archive) => archive,
            Err(ProjectError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LegacySceneSources {
                    templates: Vec::new(),
                    batches: Vec::new(),
                });
            }
            Err(error) => return Err(error),
        };
        let receipt: ImportReceipt = archive.read_json("receipt.json", MAX_DOCUMENT_BYTES)?;
        verify_receipt_bindings(&archive, &receipt)?;
        let mut templates = Vec::new();
        for source in receipt
            .sources
            .iter()
            .filter(|source| matches!(source.kind, InputKind::Scene | InputKind::Settings))
        {
            for scene in read_scenes(&archive, source)? {
                if templates.len() == MAX_CHOICES {
                    return Err(ProjectError::Invalid(
                        "legacy scene list exceeds the review limit",
                    ));
                }
                scene.validate()?;
                templates.push(LegacySceneTemplate {
                    choice: LegacySceneChoice {
                        archive: source.archive.clone(),
                        source_sha256: source.sha256.clone(),
                        scene_id: scene.scene_id,
                        revision: scene.revision,
                    },
                    name: scene.name,
                });
            }
        }
        let batches = receipt
            .artifacts
            .into_iter()
            .filter(|artifact| artifact.kind == "ORIGINAL")
            .map(|artifact| artifact.batch_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        Ok(LegacySceneSources { templates, batches })
    }

    pub fn draft_legacy_scene(
        &self,
        choice: &LegacySceneChoice,
        batch_id: &str,
    ) -> Result<LegacySceneDraft, ProjectError> {
        let archive = self.root.child(OsStr::new("legacy"), false)?;
        let receipt: ImportReceipt = archive.read_json("receipt.json", MAX_DOCUMENT_BYTES)?;
        verify_receipt_bindings(&archive, &receipt)?;
        let source = receipt
            .sources
            .iter()
            .find(|row| row.archive == choice.archive && row.sha256 == choice.source_sha256)
            .ok_or(ProjectError::Conflict(
                "selected legacy scene source changed",
            ))?;
        let saved = read_scenes(&archive, source)?
            .into_iter()
            .find(|scene| scene.scene_id == choice.scene_id && scene.revision == choice.revision)
            .ok_or(ProjectError::Conflict(
                "selected legacy scene revision changed",
            ))?;
        saved.validate()?;
        if !(1..=crate::MAX_LAYERS).contains(&saved.layers.len()) {
            return Err(ProjectError::Invalid(
                "legacy scene exceeds the editable layer limit",
            ));
        }
        let mut ordered: Vec<_> = saved.layers.iter().collect();
        ordered
            .sort_unstable_by(|a, b| a.z_index.cmp(&b.z_index).then(a.layer_id.cmp(&b.layer_id)));
        let mut groups = BTreeMap::new();
        let mut layers = Vec::with_capacity(ordered.len());
        for (layer_position, layer) in ordered.into_iter().enumerate() {
            let artifact = receipt.artifacts.iter().find(|item| {
                item.batch_id == batch_id
                    && item.kind == "ORIGINAL"
                    && item.region_id.as_deref() == Some(layer.source_region_id.as_str())
                    && layer.source_artifact_id.as_ref().is_none_or(|id| id == &item.artifact_id)
            }).ok_or(ProjectError::Invalid(
                "a layer lacks an archived original; use the exact archived renderer for this template",
            ))?;
            let id = artifact
                .modern_asset_id
                .as_deref()
                .ok_or(ProjectError::Integrity(
                    "missing Modern original in archive receipt",
                ))?;
            let digest = artifact
                .modern_sha256
                .as_deref()
                .ok_or(ProjectError::Integrity(
                    "missing Modern original digest in archive receipt",
                ))?;
            let asset = verify_migrated_original(&archive, artifact, self, id, digest)?;
            let crop = layer
                .source_crop_px
                .map(|[x, y, width, height]| SourceCrop {
                    x: x as u32,
                    y: y as u32,
                    width: width as u32,
                    height: height as u32,
                });
            if let Some(crop) = crop {
                crop.check(asset.width, asset.height)?;
            }
            let d = &layer.destination;
            if [d.x, d.y, d.width, d.height, d.rotation_deg]
                .iter()
                .any(|value| value.fract() != 0.0)
            {
                return Err(ProjectError::Invalid(
                    "fractional legacy geometry requires the exact archived renderer",
                ));
            }
            let rotate = d.rotation_deg % 360.0;
            let group_id = layer
                .group_id
                .as_deref()
                .map(|key| *groups.entry(key).or_insert((layer_position + 1) as u8));
            let missing_source = match layer.missing_source_policy.as_str() {
                "skip" => MissingSource::Skip,
                "placeholder" => MissingSource::Placeholder,
                _ => MissingSource::Fail,
            };
            layers.push(Layer {
                asset_id: id.to_owned(),
                x: d.x as i32,
                y: d.y as i32,
                width: d.width as u32,
                height: d.height as u32,
                options: LayerOptions {
                    crop,
                    rotate_degrees: rotate as i16,
                    preserve_aspect: layer.preserve_aspect,
                    visible: layer.visible,
                    locked: layer.locked,
                    missing_source,
                    group_id,
                },
            });
        }
        let scene = Scene {
            width: saved.canvas.width_px,
            height: saved.canvas.height_px,
            background: Some(renderer::color(&saved.canvas.background)?),
            layers,
        };
        crate::check_scene(&scene)?;
        Ok(LegacySceneDraft {
            name: saved.name,
            scene,
        })
    }
}
