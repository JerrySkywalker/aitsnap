// SPDX-License-Identifier: Apache-2.0

//! Immutable Modern capture profiles in signed physical desktop coordinates.

use crate::{ProjectError, Workspace, is_id, new_id, storage, timestamp};
use aitsnap_capture_core::{Display, MAX_PIXELS, Rect};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, ffi::OsStr, io, path::Path};

const DIRECTORY: &str = "capture-profiles";
const RECORD_BYTES: u64 = 64 * 1024;
const HISTORY_ENTRIES: usize = 2_000;
const MAX_REGIONS: usize = 32;
const MAX_DISPLAYS: usize = 32;
const MAX_NAME_BYTES: usize = 256;
const SCHEMA_VERSION: u8 = 1;
const LEGACY_PROFILE_PREFIX: &str = "legacy-";

pub fn is_capture_profile_id(id: &str) -> bool {
    is_id(id) || id.strip_prefix(LEGACY_PROFILE_PREFIX).is_some_and(is_id)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureRegion {
    pub name: String,
    pub enabled: bool,
    pub rect: Rect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureProfile {
    pub regions: Vec<CaptureRegion>,
    pub displays: Vec<Display>,
}

impl CaptureProfile {
    /// Compare the full ordered calibration snapshot, including DPI and primary state.
    /// A match alone does not authorize capture.
    pub fn matches_displays(&self, current: &[Display]) -> bool {
        self.displays.as_slice() == current
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CaptureProfileRevision {
    pub id: String,
    pub name: String,
    pub saved_at_unix_ms: u64,
}

/// Original settings identity stored with an imported immutable capture profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LegacySettingsSource {
    pub archive: String,
    pub sha256: String,
    pub schema_version: u32,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LegacyProfileOrigin {
    source: LegacySettingsSource,
    profile_index: usize,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProfileRecord {
    schema_version: u8,
    revision: CaptureProfileRevision,
    profile: CaptureProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_origin: Option<LegacyProfileOrigin>,
}

fn legacy_profile_id(
    name: &str,
    profile: &CaptureProfile,
    origin: &LegacyProfileOrigin,
) -> Result<String, ProjectError> {
    let identity = serde_json::to_vec(&("legacy-capture-profile", name, profile, origin))
        .map_err(|_| ProjectError::Integrity("legacy capture profile origin cannot be encoded"))?;
    Ok(format!(
        "{LEGACY_PROFILE_PREFIX}{}",
        storage::sha256(&identity)
    ))
}

fn valid_name(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_NAME_BYTES
        && !value.chars().any(char::is_control)
}

#[derive(Clone, Copy)]
struct Edges {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

impl Edges {
    fn checked(rect: Rect) -> Option<Self> {
        let left = i64::from(rect.x);
        let top = i64::from(rect.y);
        let right = left + i64::from(rect.width);
        let bottom = top + i64::from(rect.height);
        let limit = i64::from(i32::MAX);
        (left < right && top < bottom && right <= limit && bottom <= limit).then_some(Self {
            left,
            top,
            right,
            bottom,
        })
    }
}

// Coverage must hold over the monitor union. A virtual bounding box can
// include gaps between real monitors arranged at different offsets.
fn covered(region: Edges, displays: &[Edges]) -> bool {
    let mut y_edges = vec![region.top, region.bottom];
    for display in displays {
        let top = display.top.max(region.top);
        let bottom = display.bottom.min(region.bottom);
        if top < bottom {
            y_edges.extend([top, bottom]);
        }
    }
    y_edges.sort_unstable();
    y_edges.dedup();

    // Callers sort displays by their left edge. For each horizontal band,
    // expand the covered prefix only across touching or overlapping displays.
    y_edges.windows(2).all(|band| {
        let mut right = region.left;
        for display in displays {
            if display.left > right {
                break;
            }
            if display.top <= band[0] && display.bottom >= band[1] {
                right = right.max(display.right);
            }
            if right >= region.right {
                return true;
            }
        }
        false
    })
}

pub(super) fn validate(profile: &CaptureProfile) -> Result<(), ProjectError> {
    if !(1..=MAX_DISPLAYS).contains(&profile.displays.len()) {
        return Err(ProjectError::Invalid(
            "capture profile display count is invalid",
        ));
    }
    let mut displays = Vec::with_capacity(profile.displays.len());
    let mut display_ids = HashSet::new();
    let mut has_primary = false;
    for display in &profile.displays {
        if !valid_name(&display.id) || !display_ids.insert(display.id.to_ascii_lowercase()) {
            return Err(ProjectError::Invalid(
                "capture profile display ID is invalid or duplicated",
            ));
        }
        if display.dpi_x == Some(0) || display.dpi_y == Some(0) {
            return Err(ProjectError::Invalid(
                "capture profile display DPI must be positive when known",
            ));
        }
        if display.primary && std::mem::replace(&mut has_primary, true) {
            return Err(ProjectError::Invalid(
                "capture profile has duplicate primary displays",
            ));
        }
        let bounds = Edges::checked(display.bounds).ok_or(ProjectError::Invalid(
            "capture profile contains invalid display bounds",
        ))?;
        displays.push(bounds);
    }
    displays.sort_unstable_by_key(|edges| edges.left);

    validate_regions(&profile.regions, Some(&displays))
}

pub(super) fn validate_region_geometry(regions: &[CaptureRegion]) -> Result<(), ProjectError> {
    validate_regions(regions, None)
}

fn validate_regions(
    regions: &[CaptureRegion],
    displays: Option<&[Edges]>,
) -> Result<(), ProjectError> {
    if !(1..=MAX_REGIONS).contains(&regions.len()) {
        return Err(ProjectError::Invalid(
            "capture profile region count is invalid",
        ));
    }
    let mut region_names = HashSet::new();
    for region in regions {
        if !valid_name(&region.name) || !region_names.insert(region.name.trim().to_lowercase()) {
            return Err(ProjectError::Invalid(
                "capture profile region name is invalid or duplicated",
            ));
        }
        let geometry = Edges::checked(region.rect).ok_or(ProjectError::Invalid(
            "capture profile contains an invalid physical rectangle",
        ))?;
        if u64::from(region.rect.width) * u64::from(region.rect.height) > MAX_PIXELS as u64 {
            return Err(ProjectError::Invalid(
                "capture profile region exceeds the capture pixel limit",
            ));
        }
        if displays.is_some_and(|layout| !covered(geometry, layout)) {
            return Err(ProjectError::Invalid(
                "capture profile region is outside its saved display layout",
            ));
        }
    }
    Ok(())
}

fn read_record(directory: &storage::Directory, id: &str) -> Result<ProfileRecord, ProjectError> {
    let record: ProfileRecord = directory.read_json(format!("{id}.json"), RECORD_BYTES)?;
    if record.schema_version != SCHEMA_VERSION
        || record.revision.id != id
        || !valid_name(&record.revision.name)
    {
        return Err(ProjectError::Integrity(
            "capture profile revision identity is invalid",
        ));
    }
    validate(&record.profile)
        .map_err(|_| ProjectError::Integrity("saved capture profile contents are invalid"))?;
    match (id.starts_with(LEGACY_PROFILE_PREFIX), &record.legacy_origin) {
        (true, Some(origin))
            if legacy_profile_id(&record.revision.name, &record.profile, origin)? == id => {}
        (false, None) => {}
        _ => {
            return Err(ProjectError::Integrity(
                "legacy capture profile provenance is missing or changed",
            ));
        }
    }
    Ok(record)
}

impl Workspace {
    /// Save a new immutable revision using the supplied physical coordinates and calibration.
    pub fn save_capture_profile(
        &self,
        name: &str,
        profile: CaptureProfile,
    ) -> Result<CaptureProfileRevision, ProjectError> {
        self.save_profile_record(name, profile, None)
    }

    /// Materialize a reviewed legacy profile as an inactive Modern revision.
    #[cfg(feature = "legacy-import")]
    pub fn save_legacy_capture_profile(
        &self,
        source: &LegacySettingsSource,
        index: usize,
        displays: Vec<Display>,
    ) -> Result<CaptureProfileRevision, ProjectError> {
        let preview = self.preview_legacy_settings(source)?;
        let selected = preview
            .profiles
            .get(index)
            .ok_or(ProjectError::Invalid("unknown legacy capture profile"))?;
        let profile = selected.calibrated_profile(displays)?;
        self.save_profile_record(
            &selected.name,
            profile,
            Some(LegacyProfileOrigin {
                source: source.clone(),
                profile_index: index,
            }),
        )
    }

    fn save_profile_record(
        &self,
        name: &str,
        profile: CaptureProfile,
        legacy_origin: Option<LegacyProfileOrigin>,
    ) -> Result<CaptureProfileRevision, ProjectError> {
        let name = name.trim();
        if !valid_name(name) {
            return Err(ProjectError::Invalid("capture profile name is invalid"));
        }
        validate(&profile)?;
        let saved_at_unix_ms = timestamp()?;
        let id = match &legacy_origin {
            Some(origin) => legacy_profile_id(name, &profile, origin)?,
            None => new_id("capture-profile", saved_at_unix_ms),
        };
        let revision = CaptureProfileRevision {
            id,
            name: name.to_owned(),
            saved_at_unix_ms,
        };
        let record = ProfileRecord {
            schema_version: SCHEMA_VERSION,
            revision: revision.clone(),
            profile,
            legacy_origin,
        };
        let bytes = serde_json::to_vec(&record)
            .map_err(|_| ProjectError::Integrity("capture profile could not be encoded"))?;
        if bytes.len() as u64 > RECORD_BYTES {
            return Err(ProjectError::Invalid(
                "capture profile record exceeds its size limit",
            ));
        }

        let directory = self.root.child(OsStr::new(DIRECTORY), true)?;
        let lease = directory.lock_file(OsStr::new("history.lock"))?;
        lease
            .try_lock()
            .map_err(|_| ProjectError::Conflict("capture profile history is busy"))?;
        let file = format!("{}.json", revision.id);
        if record.legacy_origin.is_some() && directory.exists(OsStr::new(&file))? {
            let saved = read_record(&directory, &revision.id)?;
            if saved.legacy_origin != record.legacy_origin
                || saved.profile != record.profile
                || saved.revision.name != name
            {
                return Err(ProjectError::Integrity(
                    "existing migrated capture profile does not match",
                ));
            }
            return Ok(saved.revision);
        }
        if directory.names(HISTORY_ENTRIES)?.len() >= HISTORY_ENTRIES {
            return Err(ProjectError::Invalid(
                "capture profile history limit reached",
            ));
        }
        directory.publish(OsStr::new(&file), &bytes)?;
        Ok(revision)
    }

    /// List the saved revisions from newest to oldest without creating profile storage.
    pub fn list_capture_profiles(&self) -> Result<Vec<CaptureProfileRevision>, ProjectError> {
        let directory = match self.root.child(OsStr::new(DIRECTORY), false) {
            Ok(directory) => directory,
            Err(ProjectError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error),
        };
        let mut revisions = Vec::new();
        for name in directory.names(HISTORY_ENTRIES)? {
            let path = Path::new(&name);
            if path.extension() == Some(OsStr::new("json"))
                && let Some(id) = path.file_stem().and_then(OsStr::to_str)
                && is_capture_profile_id(id)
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

    /// Load a saved snapshot for review. Reading never enumerates or activates displays.
    pub fn load_capture_profile(&self, id: &str) -> Result<CaptureProfile, ProjectError> {
        if !is_capture_profile_id(id) {
            return Err(ProjectError::Invalid(
                "capture profile revision ID is invalid",
            ));
        }
        let directory = self.root.child(OsStr::new(DIRECTORY), false)?;
        Ok(read_record(&directory, id)?.profile)
    }
}

#[cfg(all(test, windows))]
mod provenance_tests {
    use super::*;

    #[test]
    fn legacy_capture_profile_identity_requires_provenance_without_importer() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().join("owned-profile-workspace");
        let workspace = Workspace::ensure_root(path.clone(), true).unwrap();
        let profile = CaptureProfile {
            regions: vec![CaptureRegion {
                name: "Owned rectangle".into(),
                enabled: true,
                rect: Rect {
                    x: -10,
                    y: 2,
                    width: 8,
                    height: 3,
                },
            }],
            displays: vec![Display {
                id: "owned-display".into(),
                bounds: Rect {
                    x: -20,
                    y: 0,
                    width: 20,
                    height: 20,
                },
                dpi_x: Some(96),
                dpi_y: Some(96),
                primary: true,
            }],
        };
        let historical = workspace
            .save_capture_profile("Ordinary", profile.clone())
            .unwrap();
        assert!(is_id(&historical.id));
        assert_eq!(
            workspace.load_capture_profile(&historical.id).unwrap(),
            profile
        );
        let migrated = workspace
            .save_profile_record(
                "Migrated",
                profile.clone(),
                Some(LegacyProfileOrigin {
                    source: LegacySettingsSource {
                        archive: "document-0001.json".into(),
                        sha256: "a".repeat(64),
                        schema_version: 6,
                    },
                    profile_index: 0,
                }),
            )
            .unwrap();
        assert!(migrated.id.starts_with(LEGACY_PROFILE_PREFIX));
        assert!(is_capture_profile_id(&migrated.id));
        assert!(!is_id(&migrated.id));
        assert_eq!(
            workspace.load_capture_profile(&migrated.id).unwrap(),
            profile
        );
        let record = path
            .join("capture-profiles")
            .join(format!("{}.json", migrated.id));
        let mut data: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
        assert!(
            data.as_object_mut()
                .unwrap()
                .remove("legacyOrigin")
                .is_some()
        );
        std::fs::write(&record, serde_json::to_vec(&data).unwrap()).unwrap();
        assert!(matches!(
            workspace.load_capture_profile(&migrated.id),
            Err(ProjectError::Integrity(_))
        ));
        assert_eq!(
            workspace.load_capture_profile(&historical.id).unwrap(),
            profile
        );
    }
}
