// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::{MAX_BATCH_REGIONS, MAX_PIXELS, validate_batch_rects};
use std::cell::Cell;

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

fn pixels(rect: Rect, sample: impl Fn(i32, i32) -> [u8; 4]) -> Vec<u8> {
    let rect_x = rect.x;
    let rect_y = rect.y;
    (0..rect.height as i32)
        .flat_map(|dy| (0..rect.width as i32).map(move |dx| (rect_x + dx, rect_y + dy)))
        .flat_map(|(x, y)| sample(x, y))
        .collect()
}

fn pattern(x: i32, y: i32) -> [u8; 4] {
    [x.rem_euclid(255) as u8, y.rem_euclid(255) as u8, 23, 255]
}

fn capture_test_batch(
    selections: &[Rect],
    expected: &[Display],
    require: impl Fn() -> Result<(), CaptureError>,
    read: impl Fn() -> Result<Vec<Display>, CaptureError>,
    mut transfer: impl FnMut(&Acquisition) -> Result<RgbaFrame, CaptureError>,
) -> Result<Vec<RgbaFrame>, CaptureError> {
    capture_batch_with(
        selections,
        Some(expected),
        require,
        || {
            read().map(|layout| {
                let sources = (0..layout.len()).collect();
                (layout, sources)
            })
        },
        |_| Ok(()),
        |(), area| transfer(area),
    )
}

fn acquire_pattern(area: &Acquisition) -> Result<RgbaFrame, CaptureError> {
    let rgba = pixels(area.bounds, |x, y| {
        let pixel = rect(x, y, 1, 1).edges().unwrap();
        if area
            .crops
            .iter()
            .any(|crop| crop.rect.edges().unwrap().intersection(pixel).is_some())
        {
            pattern(x, y)
        } else {
            [0; 4]
        }
    });
    RgbaFrame::from_rgba(area.bounds, rgba)
}

#[test]
fn returns_exact_crops_in_selection_order_with_one_transfer_per_contributing_display() {
    let observed = [
        display("left", rect(-8, -6, 8, 10)),
        display("right", rect(0, -6, 8, 10)),
        display("unused", rect(8, -6, 4, 10)),
    ];
    let crossing = rect(-2, -1, 4, 2);
    let selections = [rect(3, -5, 3, 1), rect(-8, -5, 3, 2), crossing, crossing];
    let mut acquired = Vec::new();
    let frames = capture_test_batch(
        &selections,
        &observed,
        || Ok(()),
        || Ok(observed.to_vec()),
        |area| {
            let mut mask = Vec::new();
            for crop in &area.crops {
                mask.push(crop.rect);
            }
            acquired.push((area.bounds, mask));
            acquire_pattern(area)
        },
    )
    .unwrap();

    assert_eq!(
        acquired,
        [
            (
                rect(-8, -5, 8, 6),
                vec![rect(-8, -5, 3, 2), rect(-2, -1, 2, 2), rect(-2, -1, 2, 2)]
            ),
            (
                rect(0, -5, 6, 6),
                vec![rect(3, -5, 3, 1), rect(0, -1, 2, 2), rect(0, -1, 2, 2)]
            ),
        ]
    );
    assert_eq!(frames.len(), selections.len());
    for (frame, selection) in frames.iter().zip(selections) {
        assert_eq!(frame.rect(), selection);
        assert_eq!(frame.rgba(), pixels(selection, pattern));
    }
}

#[test]
fn preserves_deterministic_overlap_priority() {
    let observed = [
        display("first", rect(-3, 0, 5, 1)),
        display("last", rect(0, 0, 5, 1)),
    ];
    let calls = Cell::new(0);
    let frame = capture_test_batch(
        &[rect(-1, 0, 5, 1)],
        &observed,
        || Ok(()),
        || Ok(observed.to_vec()),
        |area| {
            calls.set(calls.get() + 1);
            let rgba = pixels(area.bounds, |_, _| [calls.get(), 0, 0, 255]);
            RgbaFrame::from_rgba(area.bounds, rgba)
        },
    )
    .unwrap();

    assert_eq!(calls.get(), 2);
    let values: Vec<_> = frame[0]
        .rgba()
        .chunks_exact(4)
        .map(|pixel| pixel[0])
        .collect();
    assert_eq!(values, [1, 2, 2, 2, 2]);
}

#[test]
fn validates_the_entire_request_before_acquisition() {
    let observed = [
        display("left", rect(-4, 0, 3, 2)),
        display("right", rect(0, 0, 3, 2)),
    ];
    let result = capture_test_batch(
        &[rect(-4, 0, 2, 2), rect(-2, 0, 4, 2)],
        &observed,
        || Ok(()),
        || Ok(observed.to_vec()),
        |_| panic!("no pixels may be acquired when any selection spans a gap"),
    );
    assert!(matches!(result, Err(CaptureError::OutsideDisplayLayout)));
    assert_eq!(validate_batch_rects(&[]), Err(CaptureError::InvalidRect));
    assert_eq!(
        validate_batch_rects(&[rect(0, 0, 1, 1); MAX_BATCH_REGIONS + 1]),
        Err(CaptureError::BatchRegionLimit)
    );
    assert_eq!(
        validate_batch_rects(&[rect(0, 0, MAX_PIXELS as u32, 1), rect(0, 0, 1, 1)]),
        Err(CaptureError::PixelLimit)
    );
}

#[test]
fn splits_an_oversized_sparse_transfer_without_expanding_authority() {
    let observed = [display("wide", rect(-20_000_000, 0, 40_000_001, 1))];
    let selections = [rect(-20_000_000, 0, 1, 1), rect(20_000_000, 0, 1, 1)];
    let mut acquired = Vec::new();
    let frames = capture_test_batch(
        &selections,
        &observed,
        || Ok(()),
        || Ok(observed.to_vec()),
        |area| {
            assert_eq!(area.crops.len(), 1);
            acquired.push(area.bounds);
            acquire_pattern(area)
        },
    )
    .unwrap();
    assert_eq!(acquired, selections);
    for (frame, selection) in frames.iter().zip(selections) {
        assert_eq!(frame.rgba(), pixels(selection, pattern));
    }
}

#[test]
fn rejects_stale_topology_without_acquisition() {
    let rect = rect(0, 0, 1, 1);
    let presented = [display("monitor", rect)];
    let changed = [display("new", rect)];
    let result = capture_test_batch(
        &[rect],
        &presented,
        || Ok(()),
        || Ok(changed.to_vec()),
        |_| panic!("the stale snapshot must not reach acquisition"),
    );
    assert!(matches!(result, Err(CaptureError::DisplayLayoutChanged)));
}

#[test]
fn discards_the_batch_when_the_session_or_display_changes_after_acquisition() {
    let rect = rect(0, 0, 1, 1);
    let presented = [display("monitor", rect)];
    for lock_session in [true, false] {
        let copied = Cell::new(false);
        let result = capture_test_batch(
            &[rect, rect],
            &presented,
            || {
                if copied.get() && lock_session {
                    Err(CaptureError::SessionNotUnlocked)
                } else {
                    Ok(())
                }
            },
            || {
                if copied.get() {
                    Ok(vec![display("new", rect)])
                } else {
                    Ok(presented.to_vec())
                }
            },
            |area| {
                assert!(!copied.replace(true));
                acquire_pattern(area)
            },
        );
        assert!(copied.get());
        let expected = if lock_session {
            CaptureError::SessionNotUnlocked
        } else {
            CaptureError::DisplayLayoutChanged
        };
        assert!(matches!(result, Err(error) if error == expected));
    }
}

#[test]
fn checks_frozen_device_identity_even_when_visible_geometry_matches() {
    let area = rect(0, 0, 1, 1);
    let layout = [display("unchanged-preexisting-name", area)];
    let transferred = Cell::new(false);
    let result = capture_batch_with(
        &[area],
        Some(&layout),
        || Ok(()),
        || Ok((layout.to_vec(), vec![if transferred.get() { 2 } else { 1 }])),
        |source| Ok(*source),
        |source, acquired| {
            assert_eq!(*source, 1);
            transferred.set(true);
            acquire_pattern(acquired)
        },
    );
    assert!(transferred.get());
    assert!(matches!(result, Err(CaptureError::DisplayLayoutChanged)));
}
