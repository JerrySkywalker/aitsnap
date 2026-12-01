// SPDX-License-Identifier: Apache-2.0

use crate::{
    ProjectError, Scene, Workspace, check_scene, is_id, new_id, storage, timestamp, validate_id,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, ffi::OsStr, path::Path};

const SCENE_RECORD_BYTES: u64 = 16 * 1024;
const SCENE_RECORD_COUNT: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SceneRevision {
    pub id: String,
    pub name: String,
    pub saved_at_unix_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SceneRecord {
    schema_version: u8,
    revision: SceneRevision,
    scene: Scene,
    originals: BTreeMap<String, String>,
}

fn validate_name(name: &str) -> Result<(), ProjectError> {
    if name.is_empty() || name.len() > 512 || name.chars().any(char::is_control) {
        return Err(ProjectError::Invalid("scene name is invalid or too long"));
    }
    Ok(())
}

fn read_record(directory: &storage::Directory, id: &str) -> Result<SceneRecord, ProjectError> {
    validate_id(id)?;
    let record: SceneRecord = directory.read_json(format!("{id}.json"), SCENE_RECORD_BYTES)?;
    if record.schema_version != 1 || record.revision.id != id {
        return Err(ProjectError::Integrity(
            "scene revision identity is invalid",
        ));
    }
    validate_name(&record.revision.name)?;
    check_scene(&record.scene)?;
    if record.originals.keys().any(|id| {
        !record
            .scene
            .layers
            .iter()
            .any(|layer| &layer.asset_id == id)
    }) || record.scene.layers.iter().any(|layer| {
        !record
            .originals
            .get(&layer.asset_id)
            .is_some_and(|sha256| is_id(sha256))
    }) {
        return Err(ProjectError::Integrity(
            "scene revision original digests are invalid",
        ));
    }
    Ok(record)
}

impl Workspace {
    /// Publish an immutable, editable recipe bound to the current original image digests.
    pub fn save_scene(&self, name: &str, scene: Scene) -> Result<SceneRevision, ProjectError> {
        let name = name.trim();
        validate_name(name)?;
        check_scene(&scene)?;
        let mut verified = BTreeMap::new();
        for layer in &scene.layers {
            let asset = match verified.entry(layer.asset_id.clone()) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(self.read_original(&layer.asset_id)?.0)
                }
            };
            if let Some(crop) = layer.options.crop {
                crop.check(asset.width, asset.height)?;
            }
        }
        let originals = verified
            .into_iter()
            .map(|(id, asset)| (id, asset.sha256))
            .collect();
        let saved_at_unix_ms = timestamp()?;
        let revision = SceneRevision {
            id: new_id("modern-scene", saved_at_unix_ms),
            name: name.to_owned(),
            saved_at_unix_ms,
        };
        let directory = self.root.child(OsStr::new("scenes"), true)?;
        let lease = directory.lock_file(OsStr::new("history.lock"))?;
        lease
            .try_lock()
            .map_err(|_| ProjectError::Conflict("scene history is busy"))?;
        // Use the same bounded listing limit before adding another immutable record.
        if directory.names(SCENE_RECORD_COUNT)?.len() >= SCENE_RECORD_COUNT {
            return Err(ProjectError::Invalid("scene history limit reached"));
        }
        directory.publish_json(
            format!("{}.json", revision.id),
            &SceneRecord {
                schema_version: 1,
                revision: revision.clone(),
                scene,
                originals,
            },
        )?;
        Ok(revision)
    }

    pub fn list_scenes(&self) -> Result<Vec<SceneRevision>, ProjectError> {
        let directory = self.root.child(OsStr::new("scenes"), true)?;
        let mut revisions = Vec::new();
        for entry in directory.names(SCENE_RECORD_COUNT)? {
            let path = Path::new(&entry);
            if path.extension().and_then(OsStr::to_str) == Some("json")
                && let Some(id) = path.file_stem().and_then(OsStr::to_str)
                && is_id(id)
            {
                revisions.push(read_record(&directory, id)?.revision);
            }
        }
        revisions.sort_unstable_by(|left, right| {
            right
                .saved_at_unix_ms
                .cmp(&left.saved_at_unix_ms)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(revisions)
    }

    pub fn load_scene(&self, id: &str) -> Result<Scene, ProjectError> {
        let directory = self.root.child(OsStr::new("scenes"), false)?;
        let record = read_record(&directory, id)?;
        for (id, digest) in record.originals {
            let (asset, _) = self.read_original(&id)?;
            if asset.sha256 != digest {
                return Err(ProjectError::Integrity(
                    "scene revision original has changed",
                ));
            }
        }
        Ok(record.scene)
    }
}
