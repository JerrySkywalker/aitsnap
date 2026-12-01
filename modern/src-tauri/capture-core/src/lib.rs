// SPDX-License-Identifier: Apache-2.0

use serde::{Deserialize, Serialize};
use std::fmt;

#[cfg(any(windows, test))]
mod batch;
#[cfg(windows)]
mod win32;

pub const MAX_PIXELS: usize = 16_777_216;
pub const MAX_BATCH_REGIONS: usize = 64;
const BYTES_PER_PIXEL: usize = 4;

/// A half-open rectangle in signed physical virtual-desktop coordinates.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Display {
    pub id: String,
    pub bounds: Rect,
    pub dpi_x: Option<u32>,
    pub dpi_y: Option<u32>,
    pub primary: bool,
}

/// Binds the renderer's physical selection to the exact enumerated topology.
#[derive(Default)]
pub struct DisplayLayout {
    epoch: u32,
    displays: Vec<Display>,
}

impl DisplayLayout {
    pub fn update(&mut self, current: Vec<Display>) -> Result<u32, CaptureError> {
        if current != self.displays {
            self.epoch = self
                .epoch
                .checked_add(1)
                .ok_or(CaptureError::DisplayLayoutChanged)?;
            self.displays = current;
        }
        Ok(self.epoch)
    }

    pub fn for_selection(&self, epoch: u32) -> Result<&[Display], CaptureError> {
        if epoch != self.epoch {
            return Err(CaptureError::DisplayLayoutChanged);
        }
        if self.displays.is_empty() {
            return Err(CaptureError::NoDisplays);
        }
        Ok(&self.displays)
    }
}

#[cfg(test)]
#[test]
fn selecting_on_an_old_or_reconnected_display_snapshot_fails_closed() {
    let mut layout = DisplayLayout::default();
    assert_eq!(layout.for_selection(0), Err(CaptureError::NoDisplays));
    let display = Display {
        id: "synthetic".into(),
        bounds: Rect {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1080,
        },
        dpi_x: Some(144),
        dpi_y: Some(144),
        primary: false,
    };
    let first = layout.update(vec![display.clone()]).unwrap();
    assert_eq!(
        layout.for_selection(first).unwrap(),
        std::slice::from_ref(&display)
    );
    assert_eq!(layout.update(vec![display.clone()]).unwrap(), first);

    let empty = layout.update(Vec::new()).unwrap();
    assert_eq!(
        layout.for_selection(first),
        Err(CaptureError::DisplayLayoutChanged)
    );
    assert_eq!(layout.for_selection(empty), Err(CaptureError::NoDisplays));

    let reopened = layout
        .update(vec![Display {
            dpi_x: Some(192),
            ..display
        }])
        .unwrap();
    assert_eq!(
        layout.for_selection(first),
        Err(CaptureError::DisplayLayoutChanged)
    );
    assert_eq!(layout.for_selection(reopened).unwrap()[0].dpi_x, Some(192));
}

/// Owned top-down, row-major RGBA8 pixels, with straight alpha.
#[derive(Clone)]
pub struct RgbaFrame {
    rect: Rect,
    rgba: Vec<u8>,
}

impl RgbaFrame {
    pub fn from_rgba(rect: Rect, rgba: Vec<u8>) -> Result<Self, CaptureError> {
        if rgba.len() != rect.byte_len()? {
            return Err(CaptureError::PixelLengthMismatch);
        }
        Ok(Self { rect, rgba })
    }

    pub fn rect(&self) -> Rect {
        self.rect
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    pub fn into_rgba(self) -> Vec<u8> {
        self.rgba
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureError {
    InvalidRect,
    BatchRegionLimit,
    PixelLimit,
    PixelLengthMismatch,
    NoDisplays,
    OutsideDisplayLayout,
    DisplayLayoutChanged,
    DesktopUnavailable,
    SessionNotUnlocked,
    Allocation,
    UnsupportedPlatform,
    System { operation: &'static str, code: u32 },
}

impl fmt::Display for CaptureError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRect => formatter.write_str("Select a nonempty physical-pixel rectangle."),
            Self::BatchRegionLimit => write!(
                formatter,
                "Select at most {MAX_BATCH_REGIONS} capture regions."
            ),
            Self::PixelLimit => write!(formatter, "Selection exceeds {MAX_PIXELS} pixels."),
            Self::PixelLengthMismatch => {
                formatter.write_str("RGBA length does not match the rectangle.")
            }
            Self::NoDisplays => formatter.write_str("No active desktop displays were found."),
            Self::OutsideDisplayLayout => formatter
                .write_str("Selection includes a physical pixel outside the active displays."),
            Self::DisplayLayoutChanged => formatter
                .write_str("The display layout changed. Refresh the displays and select again."),
            Self::DesktopUnavailable => {
                formatter.write_str("The application's interactive desktop is unavailable.")
            }
            Self::SessionNotUnlocked => {
                formatter.write_str("Windows did not confirm an active, unlocked session.")
            }
            Self::Allocation => formatter.write_str("Image allocation failed."),
            Self::UnsupportedPlatform => {
                formatter.write_str("Native display capture is available on Windows.")
            }
            Self::System { operation, code } => {
                write!(formatter, "{operation} failed (Windows error {code}).")
            }
        }
    }
}

impl std::error::Error for CaptureError {}

/// Enumerates active GDI desktop monitors using physical pixel coordinates.
pub fn displays() -> Result<Vec<Display>, CaptureError> {
    #[cfg(windows)]
    return win32::displays();

    #[cfg(not(windows))]
    Err(CaptureError::UnsupportedPlatform)
}

/// Captures exactly the caller-authorized physical rectangle.
/// The host remains responsible for obtaining explicit user confirmation.
pub fn capture_rect(rect: Rect) -> Result<RgbaFrame, CaptureError> {
    capture(rect, None)
}

/// Rejects a stale selection if the display list has changed since it was shown.
/// Pass the unmodified display snapshot returned by [displays].
pub fn capture_rect_checked(
    rect: Rect,
    displayed_layout: &[Display],
) -> Result<RgbaFrame, CaptureError> {
    capture(rect, Some(displayed_layout))
}

/// Captures explicitly authorized rectangles against a single displayed topology.
///
/// Returns one frame per selection in input order, including duplicates. Each
/// contributing display is read through a union clip, using additional bounded
/// transfers if a sparse footprint cannot fit one surface. The combined output
/// is limited to [MAX_PIXELS] pixels across at most [MAX_BATCH_REGIONS] regions.
/// Transfers are device-local and can occur at different instants. The host
/// obtains user confirmation before calling. Pass the unmodified
/// [displays] snapshot. No frames are returned on failure.
pub fn capture_rects_checked(
    rects: &[Rect],
    displayed_layout: &[Display],
) -> Result<Vec<RgbaFrame>, CaptureError> {
    validate_batch_rects(rects)?;
    #[cfg(windows)]
    return win32::capture_batch(rects, Some(displayed_layout));

    #[cfg(not(windows))]
    {
        let _ = displayed_layout;
        Err(CaptureError::UnsupportedPlatform)
    }
}

fn validate_batch_rects(rects: &[Rect]) -> Result<(), CaptureError> {
    if rects.is_empty() {
        return Err(CaptureError::InvalidRect);
    }
    if rects.len() > MAX_BATCH_REGIONS {
        return Err(CaptureError::BatchRegionLimit);
    }
    let mut bytes = 0;
    for &rect in rects {
        bytes += rect.byte_len()?;
        if bytes > MAX_PIXELS * BYTES_PER_PIXEL {
            return Err(CaptureError::PixelLimit);
        }
    }
    Ok(())
}

fn capture(rect: Rect, expected: Option<&[Display]>) -> Result<RgbaFrame, CaptureError> {
    rect.byte_len()?;
    #[cfg(windows)]
    return win32::capture_batch(&[rect], expected)?
        .pop()
        .ok_or(CaptureError::PixelLengthMismatch);

    #[cfg(not(windows))]
    {
        let _ = expected;
        Err(CaptureError::UnsupportedPlatform)
    }
}

/// Replaces clipboard contents with the supplied image after an explicit Copy action.
pub fn copy_to_clipboard(frame: &RgbaFrame) -> Result<(), CaptureError> {
    #[cfg(windows)]
    return win32::copy_to_clipboard(frame);

    #[cfg(not(windows))]
    {
        let _ = frame;
        Err(CaptureError::UnsupportedPlatform)
    }
}

#[derive(Clone, Copy)]
#[cfg(any(windows, test))]
struct Edges {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

#[cfg(any(windows, test))]
impl Edges {
    fn intersection(self, other: Self) -> Option<Self> {
        let clipped = Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        (clipped.left < clipped.right && clipped.top < clipped.bottom).then_some(clipped)
    }

    fn bounding(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    fn rect(self) -> Rect {
        Rect {
            x: self.left as i32,
            y: self.top as i32,
            width: (self.right - self.left) as u32,
            height: (self.bottom - self.top) as u32,
        }
    }
}

impl Rect {
    fn byte_len(self) -> Result<usize, CaptureError> {
        self.check_geometry()?;
        let pixels = u64::from(self.width) * u64::from(self.height);
        if pixels > MAX_PIXELS as u64 {
            return Err(CaptureError::PixelLimit);
        }
        Ok(pixels as usize * BYTES_PER_PIXEL)
    }

    fn check_geometry(self) -> Result<(), CaptureError> {
        let right = i64::from(self.x) + i64::from(self.width);
        let bottom = i64::from(self.y) + i64::from(self.height);
        if self.width == 0
            || self.height == 0
            || right > i64::from(i32::MAX)
            || bottom > i64::from(i32::MAX)
        {
            return Err(CaptureError::InvalidRect);
        }
        Ok(())
    }

    #[cfg(any(windows, test))]
    fn edges(self) -> Result<Edges, CaptureError> {
        self.check_geometry()?;
        Ok(Edges {
            left: i64::from(self.x),
            top: i64::from(self.y),
            right: i64::from(self.x) + i64::from(self.width),
            bottom: i64::from(self.y) + i64::from(self.height),
        })
    }
}

#[cfg(test)]
fn capture_with(
    rect: Rect,
    expected: Option<&[Display]>,
    require_interactive: impl Fn() -> Result<(), CaptureError>,
    read_displays: impl Fn() -> Result<Vec<Display>, CaptureError>,
    acquire: impl FnOnce(Rect) -> Result<RgbaFrame, CaptureError>,
) -> Result<RgbaFrame, CaptureError> {
    guarded_capture(
        expected,
        require_interactive,
        || read_displays().map(|displays| (displays, ())),
        |observed, ()| {
            verify_coverage(rect, observed)?;
            acquire(rect)
        },
    )
}

#[cfg(any(windows, test))]
fn guarded_capture<T, Bindings: PartialEq>(
    expected: Option<&[Display]>,
    require_interactive: impl Fn() -> Result<(), CaptureError>,
    read_snapshot: impl Fn() -> Result<(Vec<Display>, Bindings), CaptureError>,
    capture: impl FnOnce(&[Display], &Bindings) -> Result<T, CaptureError>,
) -> Result<T, CaptureError> {
    require_interactive()?;
    let (observed, bindings) = read_snapshot()?;
    if expected.is_some_and(|layout| layout != observed.as_slice()) {
        return Err(CaptureError::DisplayLayoutChanged);
    }
    let result = capture(&observed, &bindings)?;
    require_interactive()?;
    let (final_displays, final_bindings) = read_snapshot()?;
    require_interactive()?;
    if final_displays != observed || final_bindings != bindings {
        return Err(CaptureError::DisplayLayoutChanged);
    }
    Ok(result)
}

#[cfg(any(windows, test))]
fn verify_coverage(rect: Rect, displays: &[Display]) -> Result<(), CaptureError> {
    let region = rect.edges()?;
    let mut intersections = Vec::new();
    let mut boundaries = vec![region.top, region.bottom];
    for display in displays {
        if let Some(clipped) = region.intersection(display.bounds.edges()?) {
            boundaries.extend([clipped.top, clipped.bottom]);
            intersections.push(clipped);
        }
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    intersections.sort_unstable_by_key(|edge| edge.left);

    for band in boundaries.windows(2) {
        let mut covered_to = region.left;
        // The intersecting displays are constant within a band between y edges.
        for edge in intersections
            .iter()
            .filter(|edge| edge.top <= band[0] && edge.bottom >= band[1])
        {
            if edge.left > covered_to {
                break;
            }
            covered_to = covered_to.max(edge.right);
        }
        if covered_to < region.right {
            return Err(CaptureError::OutsideDisplayLayout);
        }
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn clipboard_dib(frame: &RgbaFrame) -> Result<Vec<u8>, CaptureError> {
    const HEADER_SIZE: usize = 124;
    const BI_BITFIELDS: u32 = 3;
    const LCS_SRGB: u32 = 0x7352_4742;
    const LCS_GM_IMAGES: u32 = 4;

    let mut dib = Vec::new();
    dib.try_reserve_exact(HEADER_SIZE + frame.rgba.len())
        .map_err(|_| CaptureError::Allocation)?;
    dib.resize(HEADER_SIZE, 0);

    let rect = frame.rect;
    let mut field = |offset: usize, value: u32| {
        dib[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    };
    field(0, HEADER_SIZE as u32);
    field(4, rect.width);
    field(8, rect.height);
    field(12, (32 << 16) | 1);
    field(16, BI_BITFIELDS);
    field(20, frame.rgba.len() as u32);
    field(40, 0x00ff_0000);
    field(44, 0x0000_ff00);
    field(48, 0x0000_00ff);
    field(52, 0xff00_0000);
    field(56, LCS_SRGB);
    field(108, LCS_GM_IMAGES);

    let stride = rect.width as usize * BYTES_PER_PIXEL;
    // Clipboard DIB rows are bottom-up with BGRA channel order.
    for row in frame.rgba.chunks_exact(stride).rev() {
        for pixel in row.chunks_exact(BYTES_PER_PIXEL) {
            dib.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    Ok(dib)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn display(id: &str, bounds: Rect) -> Display {
        Display {
            id: id.into(),
            bounds,
            dpi_x: Some(96),
            dpi_y: Some(96),
            primary: false,
        }
    }

    #[test]
    fn validates_empty_overflow_oversize_and_mismatched_pixels() {
        assert_eq!(rect(0, 0, 0, 1).byte_len(), Err(CaptureError::InvalidRect));
        assert_eq!(
            rect(i32::MAX, 0, 1, 1).byte_len(),
            Err(CaptureError::InvalidRect)
        );
        assert_eq!(
            rect(0, i32::MAX, 1, 1).byte_len(),
            Err(CaptureError::InvalidRect)
        );
        assert_eq!(rect(0, 0, 4096, 4096).byte_len(), Ok(MAX_PIXELS * 4));
        assert_eq!(
            rect(0, 0, 4096, 4097).byte_len(),
            Err(CaptureError::PixelLimit)
        );
        assert!(matches!(
            RgbaFrame::from_rgba(rect(-1, -2, 2, 2), vec![0; 15]),
            Err(CaptureError::PixelLengthMismatch)
        ));
    }

    #[test]
    fn handles_negative_coordinates_adjacent_edges_and_overlap() {
        let layout = [
            display("left", rect(-100, -80, 120, 120)),
            display("right", rect(0, -30, 100, 100)),
        ];
        assert_eq!(verify_coverage(rect(-25, -20, 85, 30), &layout), Ok(()));
        assert_eq!(verify_coverage(rect(-100, -80, 100, 20), &layout), Ok(()));
        assert_eq!(
            verify_coverage(rect(-25, -60, 60, 80), &layout),
            Err(CaptureError::OutsideDisplayLayout)
        );

        let adjacent = [
            display("left", rect(-10, 0, 10, 10)),
            display("right", rect(0, 0, 10, 10)),
        ];
        assert_eq!(verify_coverage(rect(-10, 0, 20, 10), &adjacent), Ok(()));
    }

    #[test]
    fn rejects_holes_even_if_all_selection_corners_are_on_displays() {
        let surrounding = [
            display("top", rect(0, 0, 20, 6)),
            display("bottom", rect(0, 14, 20, 6)),
            display("left", rect(0, 6, 7, 8)),
            display("right", rect(13, 6, 7, 8)),
        ];
        assert_eq!(
            verify_coverage(rect(0, 0, 20, 20), &surrounding),
            Err(CaptureError::OutsideDisplayLayout)
        );
        assert_eq!(verify_coverage(rect(1, 5, 6, 10), &surrounding), Ok(()));
    }

    #[test]
    fn locked_or_unavailable_desktop_does_not_acquire_pixels() {
        for error in [
            CaptureError::DesktopUnavailable,
            CaptureError::SessionNotUnlocked,
        ] {
            let result = capture_with(
                rect(0, 0, 1, 1),
                None,
                || Err(error),
                || panic!("a blocked desktop must not reach display enumeration"),
                |_| panic!("a blocked desktop must not reach pixel acquisition"),
            );
            assert!(matches!(result, Err(actual) if actual == error));
        }
    }

    #[test]
    fn stale_display_snapshot_does_not_acquire_pixels() {
        let expected = [display("left", rect(-100, -80, 120, 120))];
        let result = capture_with(
            rect(0, 0, 1, 1),
            Some(&expected),
            || Ok(()),
            || Ok(vec![display("new", expected[0].bounds)]),
            |_| panic!("a stale display snapshot must not reach pixel acquisition"),
        );
        assert!(matches!(result, Err(CaptureError::DisplayLayoutChanged)));
    }

    #[test]
    fn discards_pixels_if_session_locks_after_the_copy() {
        let checks = std::cell::Cell::new(0);
        let selection = rect(0, 0, 1, 1);
        let result = capture_with(
            selection,
            None,
            || {
                let check = checks.replace(checks.get() + 1);
                if check == 0 {
                    Ok(())
                } else {
                    Err(CaptureError::SessionNotUnlocked)
                }
            },
            || Ok(vec![display("monitor", selection)]),
            |rect| RgbaFrame::from_rgba(rect, vec![255; 4]),
        );
        assert!(matches!(result, Err(CaptureError::SessionNotUnlocked)));
        assert_eq!(checks.get(), 2);
    }

    #[test]
    fn fails_if_final_enumeration_finishes_after_the_session_locks() {
        let reads = std::cell::Cell::new(0);
        let selection = rect(0, 0, 1, 1);
        let result = capture_with(
            selection,
            None,
            || {
                if reads.get() == 2 {
                    Err(CaptureError::SessionNotUnlocked)
                } else {
                    Ok(())
                }
            },
            || {
                reads.set(reads.get() + 1);
                Ok(vec![display("monitor", selection)])
            },
            |rect| RgbaFrame::from_rgba(rect, vec![255; 4]),
        );
        assert_eq!(reads.get(), 2);
        assert!(matches!(result, Err(CaptureError::SessionNotUnlocked)));
    }

    #[test]
    fn serializes_dib_without_mutating_the_frame_or_opening_clipboard() {
        let rgba = vec![
            10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160,
        ];
        let frame = RgbaFrame::from_rgba(rect(-1, -2, 2, 2), rgba.clone()).unwrap();
        let dib = clipboard_dib(&frame).unwrap();
        let word = |offset: usize| u32::from_le_bytes(dib[offset..offset + 4].try_into().unwrap());
        assert_eq!(dib.len(), 124 + rgba.len());
        assert_eq!(word(0), 124);
        assert_eq!(word(4), 2);
        assert_eq!(word(8), 2);
        assert_eq!(word(12), (32 << 16) | 1);
        assert_eq!(word(16), 3);
        assert_eq!(word(20), rgba.len() as u32);
        assert_eq!(
            [word(40), word(44), word(48), word(52)],
            [0x00ff0000, 0x0000ff00, 0x000000ff, 0xff000000]
        );
        assert_eq!(
            &dib[124..],
            &[
                110, 100, 90, 120, 150, 140, 130, 160, 30, 20, 10, 40, 70, 60, 50, 80
            ]
        );
        assert_eq!(frame.into_rgba(), rgba);
    }
}
