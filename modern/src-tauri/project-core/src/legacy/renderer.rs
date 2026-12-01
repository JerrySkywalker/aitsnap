// SPDX-License-Identifier: Apache-2.0

use super::contracts::{Layer, Scene, Settings};
use super::{ImportReceipt, InputKind, decode_legacy, format_of, from_json};
use crate::{ExportReceipt, MAX_PNG_BYTES, ProjectError, image, storage};
use image_codec::RgbaImage;
use serde::Serialize;
use std::{ffi::OsStr, path::Path};

const MAX_COMPOSITE_WORK: u64 = 67_108_864;

#[derive(Debug, Serialize)]
pub struct LegacyRenderReceipt {
    pub output: ExportReceipt,
    pub scene_id: String,
    pub revision: u32,
    pub batch_id: String,
    pub missing_layer_ids: Vec<String>,
}

fn selected_scene(
    archive: &storage::Directory,
    receipt: &ImportReceipt,
    scene_id: &str,
) -> Result<Scene, ProjectError> {
    let mut selected = None;
    for document in &receipt.sources {
        if !matches!(document.kind, InputKind::Scene | InputKind::Settings) {
            continue;
        }
        let bytes = archive.read_bounded(&document.archive, super::MAX_DOCUMENT_BYTES)?;
        if storage::sha256(&bytes) != document.sha256 {
            return Err(ProjectError::Integrity(
                "archived legacy source digest changed",
            ));
        }
        let matches = match document.kind {
            InputKind::Scene => vec![from_json::<Scene>(&bytes)?],
            InputKind::Settings => from_json::<Settings>(&bytes)?.scenes,
            _ => unreachable!(),
        };
        for scene in matches
            .into_iter()
            .filter(|scene| scene.scene_id == scene_id)
        {
            scene.validate()?;
            if selected.replace(scene).is_some() {
                return Err(ProjectError::Conflict(
                    "legacy scene identity is ambiguous in this workspace",
                ));
            }
        }
    }
    selected.ok_or(ProjectError::Invalid(
        "choose a scene ID recorded in the legacy import",
    ))
}

fn color(text: &str) -> Result<[u8; 4], ProjectError> {
    let mut result = [0, 0, 0, 255];
    for (position, pair) in text[1..].as_bytes().chunks_exact(2).enumerate() {
        let octet = std::str::from_utf8(pair)
            .ok()
            .and_then(|text| u8::from_str_radix(text, 16).ok())
            .ok_or(ProjectError::Integrity(
                "legacy scene background is invalid",
            ))?;
        result[position] = octet;
    }
    if result[3] == 0 {
        result = [0; 4];
    }
    Ok(result)
}

struct Canvas {
    size: (u32, u32),
    pixels: Vec<u8>,
    work: u64,
}

impl Canvas {
    fn new(scene: &Scene) -> Result<Self, ProjectError> {
        let size = (scene.canvas.width_px, scene.canvas.height_px);
        let mut pixels = vec![0; image::pixel_bytes(size.0, size.1)?];
        let color = color(&scene.canvas.background)?;
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.copy_from_slice(&color);
        }
        Ok(Self {
            size,
            pixels,
            work: 0,
        })
    }

    fn spend(&mut self, amount: u64) -> Result<(), ProjectError> {
        self.work = self
            .work
            .checked_add(amount)
            .filter(|total| *total <= MAX_COMPOSITE_WORK)
            .ok_or(ProjectError::Invalid(
                "legacy scene exceeds bounded composite work",
            ))?;
        Ok(())
    }

    fn paint(&mut self, layer: &Layer, source: Option<&RgbaImage>) -> Result<(), ProjectError> {
        let d = &layer.destination;
        let (sin, cos) = d.rotation_deg.rem_euclid(360.0).to_radians().sin_cos();
        let center = (d.x + d.width / 2.0, d.y + d.height / 2.0);
        let span = (
            (cos.abs() * d.width + sin.abs() * d.height) / 2.0,
            (sin.abs() * d.width + cos.abs() * d.height) / 2.0,
        );
        let left = (center.0 - span.0)
            .floor()
            .clamp(0.0, f64::from(self.size.0)) as u32;
        let right = (center.0 + span.0)
            .ceil()
            .clamp(0.0, f64::from(self.size.0)) as u32;
        let top = (center.1 - span.1)
            .floor()
            .clamp(0.0, f64::from(self.size.1)) as u32;
        let bottom = (center.1 + span.1)
            .ceil()
            .clamp(0.0, f64::from(self.size.1)) as u32;
        self.spend(u64::from(right - left) * u64::from(bottom - top))?;

        let mut fitted = (d.width, d.height);
        let mut crop = [0, 0, 1, 1];
        if let Some(source) = source {
            crop = layer.source_crop_px.unwrap_or([
                0,
                0,
                source.width() as i32,
                source.height() as i32,
            ]);
            if (i64::from(crop[0]) + i64::from(crop[2])) > i64::from(source.width())
                || (i64::from(crop[1]) + i64::from(crop[3])) > i64::from(source.height())
            {
                return Err(ProjectError::Integrity(
                    "legacy source crop lies outside retained pixels",
                ));
            }
            if layer.preserve_aspect {
                let scale = (d.width / f64::from(crop[2])).min(d.height / f64::from(crop[3]));
                fitted = (f64::from(crop[2]) * scale, f64::from(crop[3]) * scale);
            }
        }

        for y in top..bottom {
            for x in left..right {
                let relative = (f64::from(x) + 0.5 - center.0, f64::from(y) + 0.5 - center.1);
                let u = (relative.0 * cos + relative.1 * sin) / fitted.0 + 0.5;
                let v = (-relative.0 * sin + relative.1 * cos) / fitted.1 + 0.5;
                if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                    continue;
                }

                let pixel =
                    source.map_or([92, 38, 48, 255], |image| interpolate(image, crop, u, v));
                let offset = (u64::from(y) * u64::from(self.size.0) + u64::from(x)) as usize * 4;
                image::blend(&mut self.pixels[offset..offset + 4], &pixel);
            }
        }
        Ok(())
    }
}

fn interpolate(image: &RgbaImage, crop: [i32; 4], u: f64, v: f64) -> [u8; 4] {
    let sample_x = (u * f64::from(crop[2]) - 0.5).clamp(0.0, f64::from(crop[2] - 1));
    let sample_y = (v * f64::from(crop[3]) - 0.5).clamp(0.0, f64::from(crop[3] - 1));
    let x = sample_x.floor() as i32;
    let y = sample_y.floor() as i32;
    let fx = sample_x.fract();
    let fy = sample_y.fract();
    let next_x = (x + 1).min(crop[2] - 1);
    let next_y = (y + 1).min(crop[3] - 1);
    let sample = |x: i32, y: i32| {
        image
            .get_pixel((crop[0] + x) as u32, (crop[1] + y) as u32)
            .0
    };
    let points = [
        (sample(x, y), (1.0 - fx) * (1.0 - fy)),
        (sample(next_x, y), fx * (1.0 - fy)),
        (sample(x, next_y), (1.0 - fx) * fy),
        (sample(next_x, next_y), fx * fy),
    ];
    let mut alpha = 0.0;
    let mut channels = [0.0; 3];
    for (pixel, weight) in points {
        let a = f64::from(pixel[3]) * weight;
        alpha += a;
        for (channel, input) in channels.iter_mut().zip(pixel) {
            *channel += f64::from(input) * a;
        }
    }
    if alpha == 0.0 {
        return [0; 4];
    }
    [
        (channels[0] / alpha).round() as u8,
        (channels[1] / alpha).round() as u8,
        (channels[2] / alpha).round() as u8,
        alpha.round() as u8,
    ]
}

pub fn render_legacy_scene(
    workspace: &Path,
    batch_id: &str,
    scene_id: &str,
    output: &Path,
) -> Result<LegacyRenderReceipt, ProjectError> {
    let root = storage::Directory::open(workspace, false)?;
    let archive = root.child(OsStr::new("legacy"), false)?;
    let receipt: ImportReceipt = archive.read_json("receipt.json", super::MAX_DOCUMENT_BYTES)?;
    if receipt.schema_version != 1 {
        return Err(ProjectError::Integrity(
            "unsupported Modern legacy import receipt",
        ));
    }
    if !receipt
        .artifacts
        .iter()
        .any(|item| item.batch_id == batch_id)
    {
        return Err(ProjectError::Invalid(
            "choose a batch with retained legacy image evidence",
        ));
    }
    let scene = selected_scene(&archive, &receipt, scene_id)?;
    let destination = storage::checked_destination(output, "png")?;
    let mut canvas = Canvas::new(&scene)?;
    let mut layers: Vec<_> = scene.layers.iter().filter(|layer| layer.visible).collect();
    layers.sort_unstable_by(|a, b| a.z_index.cmp(&b.z_index).then(a.layer_id.cmp(&b.layer_id)));
    let mut missing = Vec::new();
    for layer in layers {
        let original = receipt.artifacts.iter().find(|item| {
            item.batch_id == batch_id
                && item.kind == "ORIGINAL"
                && item.region_id.as_deref() == Some(layer.source_region_id.as_str())
                && layer
                    .source_artifact_id
                    .as_ref()
                    .is_none_or(|id| id == &item.artifact_id)
        });
        let Some(original) = original else {
            missing.push(layer.layer_id.clone());
            match layer.missing_source_policy.as_str() {
                "skip" => continue,
                "placeholder" => canvas.paint(layer, None)?,
                _ => {
                    return Err(ProjectError::Integrity(
                        "required retained legacy scene source is unavailable",
                    ));
                }
            }
            continue;
        };
        let bytes = archive.read_bounded(&original.archive, MAX_PNG_BYTES)?;
        if storage::sha256(&bytes) != original.source_sha256 {
            return Err(ProjectError::Integrity(
                "archived legacy image digest changed",
            ));
        }
        let image = decode_legacy(&bytes, format_of(&bytes)?)?;
        canvas.spend(u64::from(image.width()) * u64::from(image.height()))?;
        canvas.paint(layer, Some(&image))?;
    }
    let png = image::encode(canvas.size.0, canvas.size.1, &canvas.pixels)?;
    destination.publish(&png)?;
    Ok(LegacyRenderReceipt {
        output: ExportReceipt {
            sha256: storage::sha256(&png),
            bytes: png.len() as u64,
            width: canvas.size.0,
            height: canvas.size.1,
        },
        scene_id: scene.scene_id,
        revision: scene.revision,
        batch_id: batch_id.to_owned(),
        missing_layer_ids: missing,
    })
}
