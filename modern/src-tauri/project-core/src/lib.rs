// SPDX-License-Identifier: Apache-2.0

//! Bounded local capture storage and scene rendering for AITSnap Modern.

mod capture_batches;
mod capture_control_preferences;
mod capture_profiles;
mod image;
#[cfg(feature = "legacy-import")]
pub mod legacy;
#[cfg(feature = "original-export")]
mod original_export;
mod scenes;
mod storage;
pub mod word;

pub use capture_batches::{
    CaptureBatchFrame, CaptureBatchReceipt, CaptureBatchRoute, CaptureBatchSummary,
};
pub use capture_control_preferences::CaptureControlPreferenceSnapshot;
pub use capture_profiles::{
    CaptureProfile, CaptureProfileRevision, CaptureRegion, is_capture_profile_id,
};
#[cfg(feature = "original-export")]
pub use original_export::OriginalExportFormat;
pub use scenes::SceneRevision;

use serde::{Deserialize, Serialize};
use std::{
    fmt, io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

pub const MAX_EDGE: u32 = 8192;
pub const MAX_PIXELS: u64 = 16_777_216;
pub const MAX_THUMBNAIL_EDGE: u32 = 1024;
pub const MAX_CONTEXT_BYTES: usize = 2048;
pub const MAX_LAYERS: usize = 16;
const MAX_RENDER_WORK: u64 = 67_108_864;
const MAX_PNG_BYTES: u64 = 72 * 1024 * 1024;
const MAX_ASSET_RECORD_BYTES: u64 = 16 * 1024;
const MAX_LIST_ENTRIES: usize = 10_000;
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum ProjectError {
    Invalid(&'static str),
    Integrity(&'static str),
    Conflict(&'static str),
    Io(io::Error),
}

impl fmt::Display for ProjectError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Integrity(message) | Self::Conflict(message) => {
                out.write_str(message)
            }
            Self::Io(error) => write!(out, "local file operation failed: {error}"),
        }
    }
}

impl std::error::Error for ProjectError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for ProjectError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Asset {
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub context: String,
    pub sha256: String,
    pub created_at_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Layer {
    pub asset_id: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "LayerOptions::is_default")]
    pub options: LayerOptions,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingSource {
    #[default]
    Fail,
    Skip,
    Placeholder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceCrop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl SourceCrop {
    fn check(self, width: u32, height: u32) -> Result<(), ProjectError> {
        if !self
            .x
            .checked_add(self.width)
            .is_some_and(|limit| limit <= width)
            || !self
                .y
                .checked_add(self.height)
                .is_some_and(|limit| limit <= height)
        {
            return Err(ProjectError::Invalid(
                "source crop falls outside the original image",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct LayerOptions {
    pub crop: Option<SourceCrop>,
    pub rotate_degrees: i16,
    pub preserve_aspect: bool,
    pub visible: bool,
    pub locked: bool,
    pub missing_source: MissingSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_id: Option<u8>,
}

impl Default for LayerOptions {
    fn default() -> Self {
        Self {
            crop: None,
            rotate_degrees: 0,
            preserve_aspect: false,
            visible: true,
            locked: false,
            missing_source: MissingSource::Fail,
            group_id: None,
        }
    }
}

impl LayerOptions {
    fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scene {
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<[u8; 4]>,
    pub layers: Vec<Layer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportReceipt {
    pub sha256: String,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone)]
pub struct Workspace {
    root: Arc<storage::Directory>,
    assets: Arc<storage::Directory>,
}

impl Workspace {
    /// Open an existing, absolute local workspace directory and initialize its asset store.
    pub fn open(root: impl AsRef<Path>) -> Result<Self, ProjectError> {
        Self::ensure_root(root, false)
    }

    /// Initialize an absolute local workspace, optionally creating only its final directory.
    /// Parent directories must already exist and remain pinned throughout initialization.
    pub fn ensure_root(root: impl AsRef<Path>, allow_create: bool) -> Result<Self, ProjectError> {
        let root = storage::Directory::open(root.as_ref(), allow_create)?;
        let assets = root.child(std::ffi::OsStr::new("assets"), true)?;
        Ok(Self { root, assets })
    }

    /// Commit an original PNG and its metadata receipt without overwriting prior captures.
    pub fn ingest_rgba(
        &self,
        width: u32,
        height: u32,
        rgba: &[u8],
        context: &str,
    ) -> Result<Asset, ProjectError> {
        let (asset, png) = prepare_rgba(width, height, rgba, context)?;
        self.assets
            .publish(std::ffi::OsStr::new(&format!("{}.png", asset.id)), &png)?;
        self.assets
            .publish_json(format!("{}.json", asset.id), &asset)?;
        Ok(asset)
    }

    /// List committed metadata; image bytes are loaded and checked only when required.
    pub fn list_assets(&self) -> Result<Vec<Asset>, ProjectError> {
        let mut assets = Vec::new();
        for entry in self.assets.names(MAX_LIST_ENTRIES)? {
            let path = Path::new(&entry);
            if path.extension().and_then(|ext| ext.to_str()) == Some("json")
                && let Some(id) = path.file_stem().and_then(|stem| stem.to_str())
                && is_id(id)
            {
                assets.push(self.read_asset(id)?);
            }
        }
        assets.sort_unstable_by(|left, right| {
            right
                .created_at_unix_ms
                .cmp(&left.created_at_unix_ms)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(assets)
    }

    /// Return a bounded, aspect-preserving PNG thumbnail of a verified original.
    pub fn thumbnail_png(&self, asset_id: &str, max_edge: u32) -> Result<Vec<u8>, ProjectError> {
        if !(1..=MAX_THUMBNAIL_EDGE).contains(&max_edge) {
            return Err(ProjectError::Invalid("thumbnail edge is out of range"));
        }
        let (asset, png) = self.read_original(asset_id)?;
        if asset.width.max(asset.height) <= max_edge {
            return Ok(png);
        }
        let rgba = image::decode(asset.width, asset.height, &png)?;
        let (width, height) = image::thumbnail_size(asset.width, asset.height, max_edge);
        let source = image::Raster {
            width: asset.width,
            height: asset.height,
            pixels: &rgba,
        };
        let mut output = image::Canvas::new(width, height)?;
        output.draw(&source, 0, 0, width, height);
        output.png()
    }

    /// Read a verified original as a single bounded RGBA frame.
    pub fn original_rgba(&self, id: &str) -> Result<(Asset, Vec<u8>), ProjectError> {
        let (asset, png) = self.read_original(id)?;
        let pixels = image::decode(asset.width, asset.height, &png)?;
        Ok((asset, pixels))
    }

    /// Render layers back to front over the selected background or transparent pixels.
    pub fn render_png(&self, scene: &Scene) -> Result<Vec<u8>, ProjectError> {
        self.render_canvas(scene)?.png()
    }

    /// Render the same pixels as the PNG export without encoding them again.
    pub fn render_scene_rgba(&self, scene: &Scene) -> Result<Vec<u8>, ProjectError> {
        Ok(self.render_canvas(scene)?.into_rgba())
    }

    fn render_canvas(&self, scene: &Scene) -> Result<image::Canvas, ProjectError> {
        check_scene(scene)?;

        let mut output = image::Canvas::new(scene.width, scene.height)?;
        if let Some(color) = scene.background {
            output.fill(color);
        }
        let mut decoded_pixels = 0;
        for layer in &scene.layers {
            if !layer.options.visible {
                continue;
            }
            let (asset, png) = match self.read_original(&layer.asset_id) {
                Ok(original) => original,
                Err(ProjectError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                    match layer.options.missing_source {
                        MissingSource::Fail => return Err(error.into()),
                        MissingSource::Skip => {}
                        MissingSource::Placeholder => output.draw_layer(None, layer)?,
                    }
                    continue;
                }
                Err(error) => return Err(error),
            };
            if image::visible_area(scene.width, scene.height, layer) == 0 {
                continue;
            }
            decoded_pixels += u64::from(asset.width) * u64::from(asset.height);
            if decoded_pixels > MAX_RENDER_WORK {
                return Err(ProjectError::Invalid(
                    "scene exceeds the decoding work limit",
                ));
            }
            let rgba = image::decode(asset.width, asset.height, &png)?;
            let source = image::Raster {
                width: asset.width,
                height: asset.height,
                pixels: &rgba,
            };
            output.draw_layer(Some(&source), layer)?;
        }
        Ok(output)
    }

    /// Publish a new PNG to an explicitly chosen absolute local file, refusing replacement.
    pub fn export_scene(
        &self,
        scene: &Scene,
        path: impl AsRef<Path>,
    ) -> Result<ExportReceipt, ProjectError> {
        let destination = storage::checked_destination(path.as_ref(), "png")?;
        let png = self.render_png(scene)?;
        destination.publish(&png)?;
        Ok(ExportReceipt {
            sha256: storage::sha256(&png),
            bytes: png.len() as u64,
            width: scene.width,
            height: scene.height,
        })
    }

    pub fn report_queue(&self) -> Result<word::ReportQueue, ProjectError> {
        word::ReportQueue::open(self.clone())
    }

    fn read_asset(&self, id: &str) -> Result<Asset, ProjectError> {
        validate_id(id)?;
        let asset: Asset = self
            .assets
            .read_json(format!("{id}.json"), MAX_ASSET_RECORD_BYTES)?;
        if asset.id != id || !is_id(&asset.sha256) {
            return Err(ProjectError::Integrity(
                "capture receipt identity is invalid",
            ));
        }
        image::pixel_bytes(asset.width, asset.height)?;
        check_context(&asset.context)?;
        Ok(asset)
    }

    fn read_original(&self, id: &str) -> Result<(Asset, Vec<u8>), ProjectError> {
        let asset = self.read_asset(id)?;
        let png = self
            .assets
            .read_bounded(format!("{id}.png"), MAX_PNG_BYTES)?;
        if storage::sha256(&png) != asset.sha256 {
            return Err(ProjectError::Integrity(
                "original capture hash does not match its receipt",
            ));
        }
        Ok((asset, png))
    }
}

fn prepare_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
    context: &str,
) -> Result<(Asset, Vec<u8>), ProjectError> {
    check_context(context)?;
    let png = image::encode(width, height, rgba)?;
    let sha256 = storage::sha256(&png);
    let created_at_unix_ms = timestamp()?;
    let asset = Asset {
        id: new_id(&sha256, created_at_unix_ms),
        width,
        height,
        context: context.to_owned(),
        sha256,
        created_at_unix_ms,
    };
    Ok((asset, png))
}

fn check_scene(scene: &Scene) -> Result<(), ProjectError> {
    image::pixel_bytes(scene.width, scene.height)?;
    if scene.layers.is_empty() || scene.layers.len() > MAX_LAYERS {
        return Err(ProjectError::Invalid("scene layer count is out of range"));
    }
    let mut work = 0;
    for layer in &scene.layers {
        image::pixel_bytes(layer.width, layer.height)?;
        validate_id(&layer.asset_id)?;
        if !(-360..=360).contains(&layer.options.rotate_degrees) {
            return Err(ProjectError::Invalid("layer rotation exceeds one turn"));
        }
        if layer
            .options
            .group_id
            .is_some_and(|id| !(1..=MAX_LAYERS).contains(&usize::from(id)))
        {
            return Err(ProjectError::Invalid("layer group is out of range"));
        }
        if let Some(crop) = layer.options.crop {
            image::pixel_bytes(crop.width, crop.height)?;
        }
        if !layer.options.visible {
            continue;
        }
        work += image::visible_area(scene.width, scene.height, layer);
        if work > MAX_RENDER_WORK {
            return Err(ProjectError::Invalid(
                "scene exceeds the rendering work limit",
            ));
        }
    }
    Ok(())
}

fn check_context(context: &str) -> Result<(), ProjectError> {
    if context.len() > MAX_CONTEXT_BYTES
        || context
            .chars()
            .any(|character| character.is_control() && character != '\n' && character != '\t')
    {
        return Err(ProjectError::Invalid(
            "capture context is invalid or too large",
        ));
    }
    Ok(())
}

fn validate_id(id: &str) -> Result<(), ProjectError> {
    if !is_id(id) {
        return Err(ProjectError::Invalid("invalid workspace record ID"));
    }
    Ok(())
}

fn is_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|digit| digit.is_ascii_digit() || (b'a'..=b'f').contains(&digit))
}

fn timestamp() -> Result<u64, ProjectError> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ProjectError::Invalid("local clock predates the Unix epoch"))?;
    u64::try_from(duration.as_millis())
        .map_err(|_| ProjectError::Invalid("local clock is out of range"))
}

fn new_id(prefix: &str, timestamp: u64) -> String {
    let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    storage::sha256(format!("{prefix}:{timestamp}:{}:{sequence}", std::process::id()).as_bytes())
}
