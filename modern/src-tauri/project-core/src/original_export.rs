// SPDX-License-Identifier: Apache-2.0

use crate::{ExportReceipt, MAX_PNG_BYTES, ProjectError, Workspace, image, storage};
use image_codec::{
    ExtendedColorType,
    codecs::{bmp::BmpEncoder, jpeg::JpegEncoder},
};
use serde::Deserialize;
use std::{io, io::Write, path::Path};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum OriginalExportFormat {
    Png,
    Jpeg,
    Bmp,
}

impl OriginalExportFormat {
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Png => &["png"],
            Self::Jpeg => &["jpg", "jpeg"],
            Self::Bmp => &["bmp"],
        }
    }
}

impl Workspace {
    /// Export a verified original to a new, explicitly named local file.
    /// The workspace PNG and its capture receipt are never changed.
    pub fn export_original(
        &self,
        asset_id: &str,
        expected_sha256: &str,
        format: OriginalExportFormat,
        path: impl AsRef<Path>,
    ) -> Result<ExportReceipt, ProjectError> {
        let path = path.as_ref();
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .and_then(|ext| {
                format
                    .extensions()
                    .iter()
                    .copied()
                    .find(|candidate| ext.eq_ignore_ascii_case(candidate))
            })
            .ok_or(ProjectError::Invalid(
                "the output extension must match the selected format",
            ))?;
        let destination = storage::checked_destination(path, extension)?;
        if destination
            .path()
            .ancestors()
            .skip(1)
            .any(|parent| storage::same_local_path(parent, self.assets.path()))
        {
            return Err(ProjectError::Invalid(
                "choose a location outside the internal capture store",
            ));
        }
        if destination.exists()? {
            return Err(ProjectError::Conflict("output already exists"));
        }
        let (asset, png) = self.read_original(asset_id)?;
        if asset.sha256 != expected_sha256 {
            return Err(ProjectError::Conflict("the selected original changed"));
        }
        let rgba = image::decode(asset.width, asset.height, &png)?;
        let (bytes, sha256) = if format == OriginalExportFormat::Png {
            (png, asset.sha256)
        } else {
            drop(png);
            let bytes = encode_copy(format, asset.width, asset.height, &rgba)?;
            let sha256 = storage::sha256(&bytes);
            (bytes, sha256)
        };
        destination.publish(&bytes)?;
        Ok(ExportReceipt {
            sha256,
            bytes: bytes.len() as u64,
            width: asset.width,
            height: asset.height,
        })
    }
}

fn encode_copy(
    format: OriginalExportFormat,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<Vec<u8>, ProjectError> {
    let mut output = BoundedOutput(Vec::new());
    match format {
        OriginalExportFormat::Bmp => {
            BmpEncoder::new(&mut output).encode(rgba, width, height, ExtendedColorType::Rgba8)
        }
        OriginalExportFormat::Jpeg => {
            let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
            for pixel in rgba.chunks_exact(4) {
                let alpha = u16::from(pixel[3]);
                for channel in &pixel[..3] {
                    let value = u16::from(*channel) * alpha + 255 * (255 - alpha);
                    rgb.push(((value + 127) / 255) as u8);
                }
            }
            JpegEncoder::new_with_quality(&mut output, 90).encode(
                &rgb,
                width,
                height,
                ExtendedColorType::Rgb8,
            )
        }
        OriginalExportFormat::Png => unreachable!("PNG exports use the verified source bytes"),
    }
    .map_err(|_| {
        ProjectError::Invalid("the original copy could not be encoded within the export limit")
    })?;
    Ok(output.0)
}

struct BoundedOutput(Vec<u8>);

impl Write for BoundedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let limit = MAX_PNG_BYTES as usize;
        if bytes.len() > limit - self.0.len() {
            return Err(io::Error::other("original export exceeds the byte limit"));
        }
        let required = self.0.len() + bytes.len();
        if required > self.0.capacity() {
            let next = required.max(self.0.capacity() * 2).min(limit);
            self.0
                .try_reserve_exact(next - self.0.len())
                .map_err(io::Error::other)?;
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
