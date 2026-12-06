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
    let rect = Placement::for_layer(width, height, layer).clip;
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

struct Placement {
    center_x: f64,
    center_y: f64,
    sin: f64,
    cos: f64,
    clip: Clip,
}

impl Placement {
    fn for_layer(canvas_width: u32, canvas_height: u32, layer: &Layer) -> Self {
        let (sin, cos) = f64::from(layer.options.rotate_degrees)
            .to_radians()
            .sin_cos();
        let width = f64::from(layer.width);
        let height = f64::from(layer.height);
        let center_x = f64::from(layer.x) + width / 2.0;
        let center_y = f64::from(layer.y) + height / 2.0;
        let span_x = (cos.abs() * width + sin.abs() * height) / 2.0;
        let span_y = (sin.abs() * width + cos.abs() * height) / 2.0;
        let clip = Clip {
            left: (center_x - span_x)
                .floor()
                .clamp(0.0, f64::from(canvas_width)) as i64,
            right: (center_x + span_x)
                .ceil()
                .clamp(0.0, f64::from(canvas_width)) as i64,
            top: (center_y - span_y)
                .floor()
                .clamp(0.0, f64::from(canvas_height)) as i64,
            bottom: (center_y + span_y)
                .ceil()
                .clamp(0.0, f64::from(canvas_height)) as i64,
        };
        Self {
            center_x,
            center_y,
            sin,
            cos,
            clip,
        }
    }

    fn unproject(&self, x: i64, y: i64, fit: (f64, f64)) -> (f64, f64) {
        let dx = x as f64 + 0.5 - self.center_x;
        let dy = y as f64 + 0.5 - self.center_y;
        (
            (dx * self.cos + dy * self.sin) / fit.0 + 0.5,
            (-dx * self.sin + dy * self.cos) / fit.1 + 0.5,
        )
    }
}

pub(crate) fn bilinear(source: &Raster<'_>, crop: [u32; 4], u: f64, v: f64) -> [u8; 4] {
    let [crop_x, crop_y, crop_width, crop_height] = crop;
    let x = (u * f64::from(crop_width) - 0.5).clamp(0.0, f64::from(crop_width - 1));
    let y = (v * f64::from(crop_height) - 0.5).clamp(0.0, f64::from(crop_height - 1));
    let left = x.floor() as u32;
    let top = y.floor() as u32;
    let right = (left + 1).min(crop_width - 1);
    let bottom = (top + 1).min(crop_height - 1);
    let fx = x.fract();
    let fy = y.fract();
    let sample = |column: u32, row: u32| {
        let index = ((crop_y + row) * source.width + crop_x + column) as usize * 4;
        &source.pixels[index..index + 4]
    };
    let points = [
        (sample(left, top), (1.0 - fx) * (1.0 - fy)),
        (sample(right, top), fx * (1.0 - fy)),
        (sample(left, bottom), (1.0 - fx) * fy),
        (sample(right, bottom), fx * fy),
    ];
    let mut alpha = 0.0;
    let mut channels = [0.0; 3];
    for (pixel, weight) in points {
        let weighted_alpha = f64::from(pixel[3]) * weight;
        alpha += weighted_alpha;
        for (channel, input) in channels.iter_mut().zip(pixel) {
            *channel += f64::from(*input) * weighted_alpha;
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

    pub fn fill(&mut self, color: [u8; 4]) {
        for pixel in self.pixels.chunks_exact_mut(4) {
            pixel.copy_from_slice(&color);
        }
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

    pub fn draw_layer(
        &mut self,
        source: Option<&Raster<'_>>,
        layer: &Layer,
    ) -> Result<(), ProjectError> {
        if let Some(source) = source
            && layer.options.crop.is_none()
            && layer.options.rotate_degrees == 0
            && !layer.options.preserve_aspect
        {
            self.draw(source, layer.x, layer.y, layer.width, layer.height);
            return Ok(());
        }
        let placement = Placement::for_layer(self.width, self.height, layer);
        let mut fit = (f64::from(layer.width), f64::from(layer.height));
        let crop = if let Some(source) = source {
            let crop = layer.options.crop.unwrap_or(crate::SourceCrop {
                x: 0,
                y: 0,
                width: source.width,
                height: source.height,
            });
            crop.check(source.width, source.height)?;
            let crop = [crop.x, crop.y, crop.width, crop.height];
            if layer.options.preserve_aspect {
                let scale = (fit.0 / f64::from(crop[2])).min(fit.1 / f64::from(crop[3]));
                fit = (f64::from(crop[2]) * scale, f64::from(crop[3]) * scale);
            }
            crop
        } else {
            [0, 0, 1, 1]
        };
        for y in placement.clip.top..placement.clip.bottom {
            for x in placement.clip.left..placement.clip.right {
                let (u, v) = placement.unproject(x, y, fit);
                if (0.0..1.0).contains(&u) && (0.0..1.0).contains(&v) {
                    let pixel =
                        source.map_or([92, 38, 48, 255], |raster| bilinear(raster, crop, u, v));
                    let offset = (y * i64::from(self.width) + x) as usize * 4;
                    blend(&mut self.pixels[offset..offset + 4], &pixel);
                }
            }
        }
        Ok(())
    }

    pub fn into_rgba(self) -> Vec<u8> {
        self.pixels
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
