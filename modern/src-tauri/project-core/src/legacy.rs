// SPDX-License-Identifier: Apache-2.0

//! Imports explicitly selected public Qt-era formats into a fresh Modern workspace.
#[cfg(windows)]
mod context;
mod contracts;
mod daily_target_index;
#[cfg(windows)]
pub(crate) use daily_target_index::basename_is_valid as valid_legacy_report_name;
mod editable_scene;
mod export_naming;
mod renderer;
mod settings;
pub use crate::capture_profiles::LegacySettingsSource;
pub use daily_target_index::LegacyDailyTargetIndexReceipt;
pub use editable_scene::{
    LegacySceneChoice, LegacySceneDraft, LegacySceneSources, LegacySceneTemplate,
};
pub use export_naming::{
    LegacyOriginalExportPreview, LegacyOriginalFormat, LegacyOriginalNameIssue,
};
pub use renderer::{LegacyRenderReceipt, render_legacy_scene};
pub use settings::{LegacyProfilePreview, LegacySettingsPreview};

use crate::{MAX_EDGE, MAX_PNG_BYTES, ProjectError, Workspace, image, new_id, storage, timestamp};
use contracts::{Artifact, Batch, Scene, Settings};
use image_codec::{ImageFormat, ImageReader, Limits};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
};

const MAX_DOCUMENT_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CONTEXT_DOCUMENT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_INPUTS: usize = 64;
const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
    Settings,
    Scene,
    Batch,
    Context,
    ReportHistory,
}

pub struct Input {
    pub kind: InputKind,
    pub path: PathBuf,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ImportReceipt {
    pub schema_version: u32,
    pub sources: Vec<SourceReceipt>,
    pub artifacts: Vec<ArtifactReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_target_index: Option<LegacyDailyTargetIndexReceipt>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct SourceReceipt {
    pub kind: InputKind,
    pub archive: String,
    pub sha256: String,
    pub legacy_schema: u32,
    pub details: Value,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ArtifactReceipt {
    pub batch_id: String,
    pub artifact_id: String,
    pub region_id: Option<String>,
    pub kind: String,
    pub archive: String,
    pub source_sha256: String,
    pub source_digest_was_declared: bool,
    pub modern_asset_id: Option<String>,
    pub modern_sha256: Option<String>,
}

#[cfg(windows)]
struct ImportStage {
    root: Arc<storage::Directory>,
    children: Vec<Arc<storage::Directory>>,
    files: Vec<std::fs::File>,
}

#[cfg(windows)]
impl ImportStage {
    fn create_child(&mut self, name: &str) -> Result<Arc<storage::Directory>, ProjectError> {
        let directory = self.root.create_import_stage(OsStr::new(name))?;
        self.children.push(directory.clone());
        Ok(directory)
    }

    fn publish(
        &mut self,
        directory: &storage::Directory,
        name: &str,
        bytes: &[u8],
    ) -> Result<(), ProjectError> {
        self.files
            .push(directory.publish_tracked(OsStr::new(name), bytes)?);
        Ok(())
    }

    fn rollback(self) -> Result<(), ProjectError> {
        let mut first_error = None;
        for file in self.files.into_iter().rev() {
            if let Err(error) = storage::Directory::discard_import_file(&file) {
                first_error.get_or_insert(error);
            }
        }
        for child in self.children.into_iter().rev() {
            if let Err(error) = child.discard_import_directory() {
                first_error.get_or_insert(error);
            }
        }
        if let Err(error) = self.root.discard_import_directory() {
            first_error.get_or_insert(error);
        }
        first_error.map_or(Ok(()), Err)
    }
}

#[cfg(windows)]
struct Staging<'a> {
    staging: &'a mut ImportStage,
    workspace: Workspace,
    archive: Arc<storage::Directory>,
    receipt: ImportReceipt,
    bytes: u64,
    batches: HashSet<String>,
}

#[cfg(windows)]
impl Staging<'_> {
    fn add_size(&mut self, bytes: usize) -> Result<(), ProjectError> {
        self.bytes = self
            .bytes
            .checked_add(bytes as u64)
            .filter(|used| *used <= MAX_ARCHIVE_BYTES)
            .ok_or(ProjectError::Invalid(
                "legacy import exceeds the archive size limit",
            ))?;
        Ok(())
    }

    fn import_source(&mut self, input: &Input) -> Result<(), ProjectError> {
        let (directory, filename) = selected_legacy_document(&input.path)?;
        let limit = if matches!(input.kind, InputKind::Context) {
            MAX_CONTEXT_DOCUMENT_BYTES
        } else {
            MAX_DOCUMENT_BYTES
        };
        let raw = directory.read_bounded(filename, limit)?;
        self.add_size(raw.len())?;
        let (version, details) = match input.kind {
            InputKind::Settings => {
                let old: Settings = from_json(&raw)?;
                old.validate()?;
                let scenes: Vec<_> = old.scenes.iter().map(scene_details).collect();
                (
                    old.schema_version,
                    serde_json::json!({
                        "old_active_profile": old.profiles[old.active_profile].id,
                        "profile_count": old.profiles.len(),
                        "scenes": scenes,
                        "old_selected_scenes": old.selected_scene_ids,
                        "preferences_restored_as_data": old.preferences.keys().collect::<Vec<_>>(),
                        "automatic_actions_enabled": false,
                    }),
                )
            }
            InputKind::Scene => {
                let old: Scene = from_json(&raw)?;
                old.validate()?;
                (old.schema_version, scene_details(&old))
            }
            InputKind::Batch => self.import_batch(&input.path, &directory, &raw)?,
            InputKind::Context => context::describe(&from_json(&raw)?)?,
            InputKind::ReportHistory => report_details(&raw)?,
        };
        let name = format!("document-{:04}.json", self.receipt.sources.len() + 1);
        self.staging.publish(&self.archive, &name, &raw)?;
        self.receipt.sources.push(SourceReceipt {
            kind: input.kind,
            archive: name,
            sha256: storage::sha256(&raw),
            legacy_schema: version,
            details,
        });
        Ok(())
    }

    fn import_daily_target_index(&mut self, index: &Path) -> Result<(), ProjectError> {
        let (directory, filename) = selected_legacy_document(index)?;
        let raw = directory.read_bounded(filename, daily_target_index::MAX_BYTES)?;
        let details = daily_target_index::describe(&raw)?;
        self.add_size(raw.len())?;
        self.staging
            .publish(&self.archive, daily_target_index::ARCHIVE_NAME, &raw)?;
        self.receipt.daily_target_index = Some(details);
        Ok(())
    }

    fn import_batch(
        &mut self,
        manifest: &Path,
        manifest_root: &Arc<storage::Directory>,
        raw: &[u8],
    ) -> Result<(u32, Value), ProjectError> {
        let batch: Batch = from_json(raw)?;
        batch.validate()?;
        if !self.batches.insert(batch.batch_id.clone()) {
            return Err(ProjectError::Conflict(
                "legacy capture batch was selected more than once",
            ));
        }
        let image_root = if batch.extensions.storage_layout.as_deref() == Some("flat") {
            flat_image_root(manifest)?
        } else {
            Arc::clone(manifest_root)
        };
        let before = self.receipt.artifacts.len();
        for artifact in &batch.artifacts {
            if artifact.save_status == "SAVED" {
                self.import_artifact(&image_root, &batch.batch_id, artifact)?;
            }
        }
        Ok((
            batch.schema_version,
            serde_json::json!({
                "batch_id": batch.batch_id,
                "old_created_at_utc": batch.created_at_utc,
                "profile_revision": batch.profile_revision,
                "layout": batch.extensions.storage_layout.as_deref().unwrap_or("batch"),
                "saved_artifacts": self.receipt.artifacts.len() - before,
                "recorded_artifacts": batch.artifacts.len(),
            }),
        ))
    }

    fn import_artifact(
        &mut self,
        image_root: &Arc<storage::Directory>,
        batch_id: &str,
        artifact: &Artifact,
    ) -> Result<(), ProjectError> {
        let path = artifact
            .relative_path
            .as_deref()
            .ok_or(ProjectError::Integrity(
                "saved artifact has no relative path",
            ))?;
        let image_bytes = read_relative(image_root, path)?;
        self.add_size(image_bytes.len())?;
        let original_digest = storage::sha256(&image_bytes);
        if artifact
            .sha256
            .as_ref()
            .is_some_and(|old| !old.eq_ignore_ascii_case(&original_digest))
        {
            return Err(ProjectError::Integrity("legacy artifact digest changed"));
        }
        let codec = format_of(&image_bytes)?;
        let original_name = format!(
            "artifact-{:06}.{}",
            self.receipt.artifacts.len() + 1,
            codec.extensions_str()[0]
        );
        let modern = if artifact.kind == "ORIGINAL" {
            let image = decode_legacy(&image_bytes, codec)?;
            let context = format!(
                "Legacy batch {} / {}",
                batch_id,
                artifact.region_id.as_deref().unwrap_or_default()
            );
            let (asset, png) =
                crate::prepare_rgba(image.width(), image.height(), image.as_raw(), &context)?;
            let record = serde_json::to_vec(&asset)
                .map_err(|_| ProjectError::Invalid("capture receipt cannot be encoded"))?;
            self.staging
                .publish(&self.workspace.assets, &format!("{}.png", asset.id), &png)?;
            self.staging.publish(
                &self.workspace.assets,
                &format!("{}.json", asset.id),
                &record,
            )?;
            Some(asset)
        } else {
            None
        };
        self.staging
            .publish(&self.archive, &original_name, &image_bytes)?;
        self.receipt.artifacts.push(ArtifactReceipt {
            batch_id: batch_id.to_owned(),
            artifact_id: artifact.artifact_id.clone(),
            region_id: artifact.region_id.clone(),
            kind: artifact.kind.clone(),
            archive: original_name,
            source_sha256: original_digest,
            source_digest_was_declared: artifact.sha256.is_some(),
            modern_asset_id: modern.as_ref().map(|asset| asset.id.clone()),
            modern_sha256: modern.map(|asset| asset.sha256),
        });
        Ok(())
    }
}

fn from_json<T: serde::de::DeserializeOwned>(raw: &[u8]) -> Result<T, ProjectError> {
    serde_json::from_slice(raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(raw))
        .map_err(|_| ProjectError::Integrity("legacy source does not match the selected format"))
}

fn scene_details(scene: &Scene) -> Value {
    let mut visible: Vec<_> = scene.layers.iter().filter(|layer| layer.visible).collect();
    visible.sort_unstable_by(|a, b| a.z_index.cmp(&b.z_index).then(a.layer_id.cmp(&b.layer_id)));
    serde_json::json!({
        "scene_id": scene.scene_id,
        "revision": scene.revision,
        "width": scene.canvas.width_px,
        "height": scene.canvas.height_px,
        "visible_layer_ids": visible.iter().map(|layer| &layer.layer_id).collect::<Vec<_>>(),
        "visible_aspect_preserved": visible.iter().filter(|layer| layer.preserve_aspect).count(),
        "authoring": scene.geometry_summary(),
        "legacy_geometry_preserved_in_archive": true,
    })
}

fn report_details(raw: &[u8]) -> Result<(u32, Value), ProjectError> {
    let old: Value = from_json(raw)?;
    if old["schemaVersion"].as_u64() != Some(1)
        || !old["jobId"].is_string()
        || !old["batchId"].is_string()
        || !matches!(
            old["state"].as_str(),
            Some(
                "QUEUED"
                    | "RUNNING"
                    | "COMMITTED"
                    | "RETRYABLE"
                    | "FAILED"
                    | "UNCERTAIN"
                    | "CANCELLED"
            )
        )
        || !old["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
        || !old["target"]["documentPath"]
            .as_str()
            .is_some_and(|path| !path.is_empty())
    {
        return Err(ProjectError::Integrity("unsupported legacy report history"));
    }
    Ok((
        1,
        serde_json::json!({
            "old_job_id": old["jobId"],
            "old_batch_id": old["batchId"],
            "old_state": old["state"],
            "dispatch_enabled": false,
        }),
    ))
}

fn flat_image_root(manifest: &Path) -> Result<Arc<storage::Directory>, ProjectError> {
    let invalid = || ProjectError::Integrity("flat batch manifest is outside its legacy hierarchy");
    let batch = manifest
        .parent()
        .filter(|dir| dir.file_name().is_some())
        .ok_or_else(invalid)?;
    let batches = batch
        .parent()
        .filter(|dir| dir.file_name() == Some(OsStr::new("batches")))
        .ok_or_else(invalid)?;
    let hidden = batches
        .parent()
        .filter(|dir| dir.file_name() == Some(OsStr::new(".aitsnap")))
        .ok_or_else(invalid)?;
    if manifest.file_name() != Some(OsStr::new("batch.json")) {
        return Err(invalid());
    }
    storage::Directory::open(hidden.parent().ok_or_else(invalid)?, false)
}

fn read_relative(root: &Arc<storage::Directory>, relative: &str) -> Result<Vec<u8>, ProjectError> {
    let mut names = relative.split(['/', '\\']).peekable();
    let mut current = Arc::clone(root);
    while let Some(name) = names.next() {
        if name.is_empty() || name == "." || name == ".." {
            return Err(ProjectError::Integrity(
                "legacy artifact escapes its capture root",
            ));
        }
        if names.peek().is_some() {
            current = current.child(OsStr::new(name), false)?;
        } else {
            return current.read_bounded(name, MAX_PNG_BYTES);
        }
    }
    Err(ProjectError::Integrity(
        "legacy artifact has no relative path",
    ))
}

fn format_of(bytes: &[u8]) -> Result<ImageFormat, ProjectError> {
    let invalid = || ProjectError::Integrity("legacy artifact is not a supported bounded image");
    match image_codec::guess_format(bytes).map_err(|_| invalid())? {
        format @ (ImageFormat::Png | ImageFormat::Bmp | ImageFormat::Jpeg) => Ok(format),
        _ => Err(invalid()),
    }
}

fn decode_legacy(bytes: &[u8], codec: ImageFormat) -> Result<image_codec::RgbaImage, ProjectError> {
    let make_reader = || {
        let mut reader = ImageReader::with_format(Cursor::new(bytes), codec);
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_EDGE);
        limits.max_image_height = Some(MAX_EDGE);
        limits.max_alloc = Some(192 * 1024 * 1024);
        reader.limits(limits);
        reader
    };
    let failure = || ProjectError::Integrity("could not decode retained legacy image");
    let (width, height) = make_reader().into_dimensions().map_err(|_| failure())?;
    image::pixel_bytes(width, height)?;
    let decoded = make_reader().decode().map_err(|_| failure())?.into_rgba8();
    if decoded.dimensions() != (width, height) {
        return Err(failure());
    }
    Ok(decoded)
}

/// Build a complete workspace under a staging name and publish it without replacing another directory.
/// Input failure rolls back the importer-owned handles. A publication collision preserves the completed stage.
#[cfg(windows)]
fn selected_legacy_document(
    path: &Path,
) -> Result<(Arc<storage::Directory>, &OsStr), ProjectError> {
    let filename = path
        .file_name()
        .ok_or(ProjectError::Invalid("choose one explicit legacy file"))?;
    let directory = storage::Directory::open(
        path.parent()
            .ok_or(ProjectError::Invalid("choose an absolute legacy path"))?,
        false,
    )?;
    Ok((directory, filename))
}

pub fn import_new(inputs: &[Input], destination: &Path) -> Result<ImportReceipt, ProjectError> {
    import_new_transaction(inputs, None, destination)
}

/// Archive one explicitly selected Qt index alongside an ordinary legacy import.
pub fn import_new_with_daily_target_index(
    inputs: &[Input],
    index: &Path,
    destination: &Path,
) -> Result<ImportReceipt, ProjectError> {
    import_new_transaction(inputs, Some(index), destination)
}

#[cfg(windows)]
fn import_new_transaction(
    inputs: &[Input],
    index: Option<&Path>,
    destination: &Path,
) -> Result<ImportReceipt, ProjectError> {
    if !(1..=MAX_INPUTS).contains(&inputs.len()) {
        return Err(ProjectError::Invalid(
            "select between 1 and 64 legacy files",
        ));
    }
    if index.is_some() && inputs.len() == MAX_INPUTS {
        return Err(ProjectError::Invalid(
            "legacy input limit includes the daily target index",
        ));
    }
    let name = destination
        .file_name()
        .ok_or(ProjectError::Invalid("choose a new workspace name"))?;
    let parent = storage::Directory::open(
        destination
            .parent()
            .ok_or(ProjectError::Invalid("choose an existing local parent"))?,
        false,
    )?;
    if parent.exists(name)? {
        return Err(ProjectError::Conflict("choose a new workspace directory"));
    }
    let temporary = OsString::from(format!(
        ".aitsnap-import-pending-{}",
        new_id("legacy", timestamp()?)
    ));
    let mut staging = ImportStage {
        root: parent.create_import_stage(&temporary)?,
        children: Vec::new(),
        files: Vec::new(),
    };
    let staged = (|| {
        let workspace = Workspace {
            root: Arc::clone(&staging.root),
            assets: staging.create_child("assets")?,
        };
        let archive = staging.create_child("legacy")?;
        let mut transaction = Staging {
            staging: &mut staging,
            workspace,
            archive,
            receipt: ImportReceipt {
                schema_version: 1,
                sources: Vec::new(),
                artifacts: Vec::new(),
                daily_target_index: None,
            },
            bytes: 0,
            batches: HashSet::new(),
        };
        for input in inputs {
            transaction.import_source(input)?;
        }
        if let Some(index) = index {
            transaction.import_daily_target_index(index)?;
        }
        let bytes = serde_json::to_vec(&transaction.receipt)
            .map_err(|_| ProjectError::Invalid("legacy receipt cannot be encoded"))?;
        if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
            return Err(ProjectError::Invalid(
                "legacy receipt exceeds the supported size",
            ));
        }
        transaction
            .staging
            .publish(&transaction.archive, "receipt.json", &bytes)?;
        Ok(transaction.receipt)
    })();
    let receipt = match staged {
        Ok(receipt) => receipt,
        Err(error) => {
            if let Err(cleanup) = staging.rollback() {
                return Err(ProjectError::Io(std::io::Error::other(format!(
                    "legacy import failed ({error}); inspect retained stage ({cleanup})"
                ))));
            }
            return Err(error);
        }
    };
    let ImportStage {
        root,
        children,
        files,
    } = staging;
    drop(files);
    drop(children);
    // The no-clobber rename remains relative to the retained parent. If publication
    // fails here, preserve the complete, separately named stage for inspection.
    parent.publish_import_stage(&root, name)?;
    Ok(receipt)
}

#[cfg(not(windows))]
fn import_new_transaction(
    _inputs: &[Input],
    _index: Option<&Path>,
    _destination: &Path,
) -> Result<ImportReceipt, ProjectError> {
    Err(ProjectError::Invalid(
        "legacy migration requires the Windows handle-relative backend",
    ))
}

#[derive(Debug, PartialEq, Eq)]
pub struct LegacyOriginalBatchDate {
    pub created_at_utc: String,
    pub asset_sha256: String,
    manifest_sha256: String,
    original_sha256: String,
    relative_path: String,
}

struct VerifiedOriginalManifest {
    relative_path: String,
    batch_date: Option<LegacyOriginalBatchDate>,
}

impl Workspace {
    #[cfg(windows)]
    pub(crate) fn selected_legacy_capture_root(
        &self,
        asset_id: &str,
        selected_manifest: &Path,
        expected: &LegacyOriginalBatchDate,
        day: &str,
    ) -> Result<(Arc<storage::Directory>, Option<String>), ProjectError> {
        if self.legacy_original_batch_date(asset_id)?.as_ref() != Some(expected) {
            return Err(ProjectError::Conflict(
                "archived capture provenance changed",
            ));
        }
        let (manifest_dir, filename) = selected_legacy_document(selected_manifest)?;
        let bytes = manifest_dir.read_bounded(filename, MAX_DOCUMENT_BYTES)?;
        if storage::sha256(&bytes) != expected.manifest_sha256 {
            return Err(ProjectError::Conflict(
                "select the exact legacy capture manifest used during import",
            ));
        }
        let batch: Batch = from_json(&bytes)?;
        let (image_dir, root) = if batch.extensions.storage_layout.as_deref() == Some("flat") {
            let root = flat_image_root(selected_manifest)?;
            (Arc::clone(&root), root)
        } else {
            let parent = manifest_dir.path().parent().ok_or(ProjectError::Invalid(
                "select a batch directory inside the original capture root",
            ))?;
            let root = storage::Directory::open(parent, false)?;
            (manifest_dir, root)
        };
        let original = read_relative(&image_dir, &expected.relative_path)?;
        if storage::sha256(&original) != expected.original_sha256 {
            return Err(ProjectError::Conflict(
                "selected capture root has a changed original",
            ));
        }
        let archive = self.root.child(OsStr::new("legacy"), false)?;
        let receipt: ImportReceipt = archive.read_json("receipt.json", MAX_DOCUMENT_BYTES)?;
        let target = if let Some(index) = receipt.daily_target_index {
            let raw = archive.read_bounded(
                daily_target_index::ARCHIVE_NAME,
                daily_target_index::MAX_BYTES,
            )?;
            if daily_target_index::describe(&raw)? != index {
                return Err(ProjectError::Integrity(
                    "legacy daily target index provenance changed",
                ));
            }
            let root_text = root.path().to_str().ok_or(ProjectError::Invalid(
                "selected capture root is not valid Unicode",
            ))?;
            daily_target_index::target_for_selected_root(&raw, root_text, day)?
        } else {
            if archive.exists(OsStr::new(daily_target_index::ARCHIVE_NAME))? {
                return Err(ProjectError::Integrity(
                    "legacy daily target receipt is missing",
                ));
            }
            None
        };
        Ok((root, target))
    }

    /// Look up the capture time for one original linked by a verified legacy import.
    pub fn legacy_original_batch_date(
        &self,
        id: &str,
    ) -> Result<Option<LegacyOriginalBatchDate>, ProjectError> {
        let original = self.read_asset(id)?;
        let archive = match self.root.child(OsStr::new("legacy"), false) {
            Ok(archive) => archive,
            Err(ProjectError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let receipt: ImportReceipt = archive.read_json("receipt.json", MAX_DOCUMENT_BYTES)?;
        Ok(
            verified_imported_original(self, &archive, &receipt, id, &original.sha256)?
                .and_then(|source| source.batch_date),
        )
    }
}

fn verify_receipt_bindings(
    archive: &storage::Directory,
    receipt: &ImportReceipt,
) -> Result<(), ProjectError> {
    verified_artifact_manifest(archive, receipt, None).map(drop)
}

fn verified_artifact_manifest(
    archive: &storage::Directory,
    receipt: &ImportReceipt,
    select: Option<usize>,
) -> Result<Option<VerifiedOriginalManifest>, ProjectError> {
    let invalid = || ProjectError::Integrity("legacy artifact does not match its capture manifest");
    if receipt.schema_version != 1 || !(1..=MAX_INPUTS).contains(&receipt.sources.len()) {
        return Err(invalid());
    }

    let mut rows = receipt.artifacts.iter().enumerate();
    let mut selected = None;
    let mut batches = HashSet::new();
    for (index, source) in receipt.sources.iter().enumerate() {
        if source.archive != format!("document-{:04}.json", index + 1) {
            return Err(invalid());
        }
        if !matches!(source.kind, InputKind::Batch) {
            continue;
        }
        let manifest = archive.read_bounded(&source.archive, MAX_DOCUMENT_BYTES)?;
        if storage::sha256(&manifest) != source.sha256 {
            return Err(invalid());
        }
        let batch: Batch = from_json(&manifest)?;
        batch.validate()?;
        if !batches.insert(batch.batch_id.clone())
            || source.details["batch_id"].as_str() != Some(batch.batch_id.as_str())
        {
            return Err(invalid());
        }
        for expected in batch
            .artifacts
            .iter()
            .filter(|entry| entry.save_status == "SAVED")
        {
            let (ordinal, actual) = rows.next().ok_or_else(invalid)?;
            let filename = format!("artifact-{:06}.", ordinal + 1);
            let suffix = actual.archive.strip_prefix(&filename);
            if !matches!(suffix, Some("png" | "bmp" | "jpg" | "jpeg"))
                || actual.batch_id != batch.batch_id
                || actual.artifact_id != expected.artifact_id
                || actual.region_id != expected.region_id
                || actual.kind != expected.kind
                || actual.source_digest_was_declared != expected.sha256.is_some()
                || expected
                    .sha256
                    .as_ref()
                    .is_some_and(|digest| !digest.eq_ignore_ascii_case(&actual.source_sha256))
            {
                return Err(invalid());
            }
            if select == Some(ordinal) {
                if source.legacy_schema != batch.schema_version || expected.kind != "ORIGINAL" {
                    return Err(invalid());
                }
                let relative_path = expected.relative_path.clone().ok_or_else(invalid)?;
                let asset_sha256 = actual.modern_sha256.clone().ok_or_else(invalid)?;
                let batch_date = (source.details["old_created_at_utc"].as_str()
                    == Some(batch.created_at_utc.as_str()))
                .then(|| LegacyOriginalBatchDate {
                    created_at_utc: batch.created_at_utc.clone(),
                    asset_sha256,
                    manifest_sha256: source.sha256.clone(),
                    original_sha256: actual.source_sha256.clone(),
                    relative_path: relative_path.clone(),
                });
                selected = Some(VerifiedOriginalManifest {
                    relative_path,
                    batch_date,
                });
            }
        }
    }
    if rows.next().is_some() || (select.is_some() && selected.is_none()) {
        return Err(invalid());
    }
    Ok(selected)
}

fn verify_migrated_original(
    archive: &storage::Directory,
    artifact: &ArtifactReceipt,
    workspace: &Workspace,
    id: &str,
    digest: &str,
) -> Result<crate::Asset, ProjectError> {
    let (record, _) = workspace.read_original(id)?;
    let retained = archive.read_bounded(&artifact.archive, MAX_PNG_BYTES)?;
    if storage::sha256(&retained) != artifact.source_sha256 {
        return Err(ProjectError::Integrity("legacy original digest is invalid"));
    }
    let decoded = decode_legacy(&retained, format_of(&retained)?)?;
    let migrated_png = image::encode(decoded.width(), decoded.height(), decoded.as_raw())?;
    if record.sha256 != digest || storage::sha256(&migrated_png) != digest {
        return Err(ProjectError::Integrity(
            "migrated asset does not match the legacy original",
        ));
    }
    Ok(record)
}

fn verified_imported_original(
    workspace: &Workspace,
    archive: &storage::Directory,
    receipt: &ImportReceipt,
    id: &str,
    digest: &str,
) -> Result<Option<VerifiedOriginalManifest>, ProjectError> {
    let invalid = || ProjectError::Integrity("selected original legacy import binding is invalid");
    let mut candidates = receipt
        .artifacts
        .iter()
        .enumerate()
        .filter(|(_, artifact)| artifact.modern_asset_id.as_deref() == Some(id));
    let Some((ordinal, artifact)) = candidates.next() else {
        return Ok(None);
    };
    if candidates.next().is_some()
        || artifact.kind != "ORIGINAL"
        || artifact.modern_sha256.as_deref() != Some(digest)
    {
        return Err(invalid());
    }
    let manifest =
        verified_artifact_manifest(archive, receipt, Some(ordinal))?.ok_or_else(invalid)?;
    if !artifact.source_digest_was_declared {
        return Ok(None);
    }
    let record = verify_migrated_original(archive, artifact, workspace, id, digest)?;
    let region = artifact.region_id.as_deref().ok_or_else(invalid)?;
    let expected_context = format!("Legacy batch {} / {region}", artifact.batch_id);
    // The manifest walk verified these identities. A peer Modern digest cannot disambiguate this label.
    let ambiguous_context = receipt
        .artifacts
        .iter()
        .filter(|candidate| {
            candidate.kind == "ORIGINAL"
                && candidate
                    .region_id
                    .as_deref()
                    .is_some_and(|candidate_region| {
                        format!("Legacy batch {} / {candidate_region}", candidate.batch_id)
                            == expected_context
                    })
        })
        .nth(1)
        .is_some();
    if record.context != expected_context || ambiguous_context {
        return Err(invalid());
    }
    Ok(Some(manifest))
}

pub fn inspect(workspace: &Path) -> Result<Vec<u8>, ProjectError> {
    let root = storage::Directory::open(workspace, false)?;
    let archive = root.child(OsStr::new("legacy"), false)?;
    let bytes = archive.read_bounded("receipt.json", MAX_DOCUMENT_BYTES)?;
    let receipt: ImportReceipt = from_json(&bytes)?;
    verify_receipt_bindings(&archive, &receipt)?;
    let mut names = HashSet::new();
    let mut total = 0u64;
    let documents = receipt
        .sources
        .iter()
        .map(|source| (&source.archive, &source.sha256, MAX_CONTEXT_DOCUMENT_BYTES));
    let artifacts = receipt
        .artifacts
        .iter()
        .map(|artifact| (&artifact.archive, &artifact.source_sha256, MAX_PNG_BYTES));
    for (name, digest, limit) in documents.chain(artifacts) {
        if !names.insert(name) {
            return Err(ProjectError::Integrity(
                "legacy archive entry is duplicated",
            ));
        }
        let archived = archive.read_bounded(name, limit)?;
        total += archived.len() as u64;
        if total > MAX_ARCHIVE_BYTES || storage::sha256(&archived) != *digest {
            return Err(ProjectError::Integrity(
                "legacy archive digest or size is invalid",
            ));
        }
    }
    if let Some(expected) = receipt.daily_target_index.as_ref() {
        let raw = archive.read_bounded(
            daily_target_index::ARCHIVE_NAME,
            daily_target_index::MAX_BYTES,
        )?;
        if total + raw.len() as u64 > MAX_ARCHIVE_BYTES
            || daily_target_index::describe(&raw)? != *expected
        {
            return Err(ProjectError::Integrity(
                "legacy daily target index provenance changed",
            ));
        }
    } else if archive.exists(OsStr::new(daily_target_index::ARCHIVE_NAME))? {
        return Err(ProjectError::Integrity(
            "legacy daily target index receipt is missing",
        ));
    }
    let assets = root.child(OsStr::new("assets"), false)?;
    let migrated = Workspace { root, assets };
    for artifact in &receipt.artifacts {
        match (
            artifact.modern_asset_id.as_deref(),
            artifact.modern_sha256.as_deref(),
        ) {
            (Some(id), Some(digest)) if artifact.kind == "ORIGINAL" => {
                verify_migrated_original(&archive, artifact, &migrated, id, digest)?;
            }
            (None, None) if artifact.kind != "ORIGINAL" => {}
            _ => return Err(ProjectError::Integrity("legacy asset binding is invalid")),
        }
    }
    Ok(bytes)
}
