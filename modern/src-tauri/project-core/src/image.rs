// SPDX-License-Identifier: Apache-2.0

use crate::{Layer, MAX_EDGE, MAX_PIXELS, MAX_PNG_BYTES, ProjectError};
use std::io::Cursor;

pub fn pixel_bytes(width: u32, height: u32) -> Result<usize, ProjectError> {
    let pixels = u64::from(width) * u64::from(height);
    if !(1..=MAX_EDGE).contains(&width) || !(1..=MAX_EDGE).contains(&height) || pixels > MAX_PIXELS
    {
        return Err(ProjectError::Invalid(
            "image dimensions exceed the supported bounds",
        ));
    }
    Ok((4 * pixels) as usize)
}

pub fn encode(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, ProjectError> {
    if rgba.len() != pixel_bytes(width, height)? {
        return Err(ProjectError::Invalid(
            "RGBA byte count does not match the dimensions",
        ));
    }
    let mut output = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut output, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|_| ProjectError::Invalid("PNG encoder is unavailable"))?;
        writer
            .write_image_data(rgba)
            .map_err(|_| ProjectError::Invalid("image could not be encoded as PNG"))?;
        writer
            .finish()
            .map_err(|_| ProjectError::Invalid("image could not be finished as PNG"))?;
    }
    if output.len() as u64 > MAX_PNG_BYTES {
        return Err(ProjectError::Invalid("PNG exceeds the supported size"));
    }
    Ok(output)
}

pub fn decode(width: u32, height: u32, bytes: &[u8]) -> Result<Vec<u8>, ProjectError> {
    let count = pixel_bytes(width, height)?;
    let error = || ProjectError::Integrity("original is not the expected RGBA PNG");
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: MAX_PNG_BYTES as usize,
    });
    let mut reader = decoder.read_info().map_err(|_| error())?;
    let info = reader.info();
    if info.width != width
        || info.height != height
        || info.animation_control.is_some()
        || info.color_type != png::ColorType::Rgba
        || info.bit_depth != png::BitDepth::Eight
        || reader.output_buffer_size() != Some(count)
    {
        return Err(error());
    }
    let mut pixels = vec![0u8; count];
    let output = reader.next_frame(&mut pixels).map_err(|_| error())?;
    if output.buffer_size() != count {
        return Err(error());
    }
    reader.finish().map_err(|_| error())?;
    Ok(pixels)
}

pub fn thumbnail_size(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let longest = width.max(height);
    (
        (width * edge / longest).max(1),
        (height * edge / longest).max(1),
    )
}

pub fn visible_area(width: u32, height: u32, layer: &Layer) -> u64 {
    let rect = clip(width, height, layer.x, layer.y, layer.width, layer.height);
    ((rect.right - rect.left) * (rect.bottom - rect.top)) as u64
}

struct Clip {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

fn clip(width: u32, height: u32, x: i32, y: i32, span_x: u32, span_y: u32) -> Clip {
    let x = i64::from(x);
    let y = i64::from(y);
    let width = i64::from(width);
    let height = i64::from(height);
    Clip {
        left: x.clamp(0, width),
        top: y.clamp(0, height),
        right: (x + i64::from(span_x)).clamp(0, width),
        bottom: (y + i64::from(span_y)).clamp(0, height),
    }
}

pub struct Raster<'a> {
    pub width: u32,
    pub height: u32,
    pub pixels: &'a [u8],
}

pub struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Result<Self, ProjectError> {
        Ok(Self {
            width,
            height,
            pixels: vec![0; pixel_bytes(width, height)?],
        })
    }

    pub fn draw(&mut self, source: &Raster<'_>, x: i32, y: i32, width: u32, height: u32) {
        let clipped = clip(self.width, self.height, x, y, width, height);
        for row in clipped.top..clipped.bottom {
            let source_y = (row - i64::from(y)) * i64::from(source.height) / i64::from(height);
            for col in clipped.left..clipped.right {
                let source_x = (col - i64::from(x)) * i64::from(source.width) / i64::from(width);
                let src = ((source_y * i64::from(source.width) + source_x) * 4) as usize;
                let dst = ((row * i64::from(self.width) + col) * 4) as usize;
                blend(&mut self.pixels[dst..dst + 4], &source.pixels[src..src + 4]);
            }
        }
    }

    pub fn png(&self) -> Result<Vec<u8>, ProjectError> {
        encode(self.width, self.height, &self.pixels)
    }
}

pub(crate) fn blend(dst: &mut [u8], src: &[u8]) {
    let alpha = u32::from(src[3]);
    if alpha == 0 {
        return;
    }
    if alpha == 255 {
        dst.copy_from_slice(src);
        return;
    }
    let unscaled_src = alpha * 255;
    let unscaled_dst = u32::from(dst[3]) * (255 - alpha);
    let overall = unscaled_src + unscaled_dst;
    for channel in 0..3 {
        let weighted =
            u32::from(src[channel]) * unscaled_src + u32::from(dst[channel]) * unscaled_dst;
        dst[channel] = ((weighted + overall / 2) / overall) as u8;
    }
    dst[3] = ((overall + 127) / 255) as u8;
}
