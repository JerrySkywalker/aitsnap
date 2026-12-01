// SPDX-License-Identifier: Apache-2.0

use super::{
    BYTES_PER_PIXEL, CaptureError, Display, Rect, RgbaFrame, guarded_capture, verify_coverage,
};

#[derive(Clone, Copy)]
pub(super) struct Crop {
    output: usize,
    pub(super) rect: Rect,
}

pub(super) struct Acquisition {
    pub(super) bounds: Rect,
    pub(super) crops: Vec<Crop>,
}

pub(super) fn capture_batch_with<Source: PartialEq, Device>(
    rects: &[Rect],
    expected: Option<&[Display]>,
    require_interactive: impl Fn() -> Result<(), CaptureError>,
    read_snapshot: impl Fn() -> Result<(Vec<Display>, Vec<Source>), CaptureError>,
    mut open: impl FnMut(&Source) -> Result<Device, CaptureError>,
    mut acquire: impl FnMut(&Device, &Acquisition) -> Result<RgbaFrame, CaptureError>,
) -> Result<Vec<RgbaFrame>, CaptureError> {
    guarded_capture(
        expected,
        &require_interactive,
        read_snapshot,
        |observed, sources| {
            if observed.len() != sources.len() {
                return Err(CaptureError::DisplayLayoutChanged);
            }
            // Validate the entire request before allocating images or acquiring pixels.
            for &rect in rects {
                verify_coverage(rect, observed)?;
            }

            let mut frames = Vec::with_capacity(rects.len());
            for &rect in rects {
                let len = rect.byte_len()?;
                let mut rgba = Vec::new();
                rgba.try_reserve_exact(len)
                    .map_err(|_| CaptureError::Allocation)?;
                rgba.resize(len, 0);
                frames.push(RgbaFrame::from_rgba(rect, rgba)?);
            }

            // If display bounds overlap, the last display in the checked snapshot
            // wins for the shared pixels, as in the legacy batch crop path.
            for (display, source) in observed.iter().zip(sources) {
                let areas = monitor_acquisitions(rects, display.bounds)?;
                if areas.is_empty() {
                    continue;
                }
                let device = open(source)?;
                for area in areas {
                    require_interactive()?;
                    let captured = acquire(&device, &area)?;
                    if captured.rect() != area.bounds {
                        return Err(CaptureError::PixelLengthMismatch);
                    }
                    for crop in area.crops {
                        copy_crop(&captured, &mut frames[crop.output], crop.rect);
                    }
                }
            }
            Ok(frames)
        },
    )
}

fn monitor_acquisitions(rects: &[Rect], monitor: Rect) -> Result<Vec<Acquisition>, CaptureError> {
    let monitor = monitor.edges()?;
    let mut areas: Vec<Acquisition> = Vec::new();
    for (output, &selection) in rects.iter().enumerate() {
        let Some(edges) = selection.edges()?.intersection(monitor) else {
            continue;
        };
        let crop = Crop {
            output,
            rect: edges.rect(),
        };
        if let Some(area) = areas.last_mut() {
            let extent = area.bounds.edges()?.bounding(edges).rect();
            if extent.byte_len().is_ok() {
                area.bounds = extent;
                area.crops.push(crop);
                continue;
            }
        }
        // Sparse selections can span a DIB larger than the pixel budget.
        // Keep those clips in separate bounded transfers for this monitor.
        areas.push(Acquisition {
            bounds: crop.rect,
            crops: vec![crop],
        });
    }
    Ok(areas)
}

fn copy_crop(from: &RgbaFrame, to: &mut RgbaFrame, crop: Rect) {
    let relative_offset = |edge: i32, origin: i32| (i64::from(edge) - i64::from(origin)) as usize;
    let from_x = relative_offset(crop.x, from.rect.x);
    let from_y = relative_offset(crop.y, from.rect.y);
    let to_x = relative_offset(crop.x, to.rect.x);
    let to_y = relative_offset(crop.y, to.rect.y);
    let width = crop.width as usize * BYTES_PER_PIXEL;

    for y in 0..crop.height as usize {
        let source = ((from_y + y) * from.rect.width as usize + from_x) * BYTES_PER_PIXEL;
        let target = ((to_y + y) * to.rect.width as usize + to_x) * BYTES_PER_PIXEL;
        to.rgba[target..target + width].copy_from_slice(&from.rgba[source..source + width]);
    }
}

#[cfg(test)]
mod tests;
