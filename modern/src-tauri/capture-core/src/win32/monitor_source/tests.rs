// SPDX-License-Identifier: Apache-2.0

use super::*;
use std::cell::Cell;

fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn negative_monitor() -> (DisplaySource, DeviceViewport) {
    let mut name = [0; 32];
    name[0] = b'A'.into();
    let identity = MonitorIdentity {
        handle: ptr::without_provenance_mut(1),
        name,
        bounds: rect(-2000, -400, 1200, 800),
    };
    (
        DisplaySource {
            identity,
            virtual_top_left: (-2900, -500),
        },
        DeviceViewport {
            identity,
            origin: (900, 100),
            extent: (1200, 800),
            clip: rect(0, 0, 1200, 800),
        },
    )
}

#[test]
fn rejects_a_different_monitor_before_transfer_even_at_the_same_origin_and_extent() {
    let (source, mut view) = negative_monitor();
    view.identity.handle = ptr::without_provenance_mut(2);
    let result = with_verified_source(
        source,
        rect(-1700, -100, 20, 25),
        || Ok(view),
        |_| panic!("an unowned monitor must never reach the transfer"),
    );
    assert_eq!(result, Err::<(), _>(CaptureError::DisplayLayoutChanged));
}

#[test]
fn uses_frozen_monitor_local_offsets_and_rejects_a_shifted_dc_or_outside_coordinates() {
    let (source, mut view) = negative_monitor();
    let area = rect(-1700, -100, 20, 25);
    assert_eq!(
        with_verified_source(source, area, || Ok(view), Ok),
        Ok((300, 300))
    );
    assert_eq!(
        with_verified_source(
            source,
            rect(-801, -100, 2, 1),
            || Ok(view),
            |_| { panic!("a source rectangle cannot cross its monitor") }
        ),
        Err::<(), _>(CaptureError::OutsideDisplayLayout)
    );
    view.origin.0 += 1;
    assert_eq!(
        with_verified_source(
            source,
            area,
            || Ok(view),
            |_| { panic!("a changed DC origin must never reach the transfer") }
        ),
        Err::<(), _>(CaptureError::DisplayLayoutChanged)
    );
}

#[test]
fn refuses_pixels_if_the_held_context_loses_ownership_after_the_transfer() {
    let (source, view) = negative_monitor();
    let transferred = Cell::new(false);
    let read = || {
        let mut current = view;
        if transferred.get() {
            current.identity.name[0] = b'B'.into();
        }
        Ok(current)
    };
    let result = with_verified_source(source, rect(-1700, -100, 20, 25), read, |_| {
        transferred.set(true);
        Ok(41)
    });
    assert!(transferred.get());
    assert_eq!(result, Err(CaptureError::DisplayLayoutChanged));
}
