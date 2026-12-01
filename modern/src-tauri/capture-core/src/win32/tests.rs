// SPDX-License-Identifier: Apache-2.0

use super::*;
use windows_sys::Win32::{
    Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM},
    Graphics::Gdi::{CreateSolidBrush, FillRect, SRCCOPY},
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{
        DefWindowProcW, IsWindow, IsWindowVisible, PRF_CLIENT, RegisterClassW, SendMessageW,
        UnregisterClassW, WM_PRINTCLIENT, WNDCLASSW,
    },
};

const CLASS: *const u16 = w!("AITSnapCaptureCoreSyntheticPixels");

struct FixtureClass(HINSTANCE);

impl FixtureClass {
    fn register() -> Self {
        let module = unsafe { GetModuleHandleW(ptr::null()) };
        assert!(!module.is_null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(synthetic_window),
            hInstance: module,
            lpszClassName: CLASS,
            ..Default::default()
        };
        assert_ne!(unsafe { RegisterClassW(&class) }, 0);
        Self(module)
    }
}

impl Drop for FixtureClass {
    fn drop(&mut self) {
        unsafe { UnregisterClassW(CLASS, self.0) };
    }
}

unsafe extern "system" fn synthetic_window(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message != WM_PRINTCLIENT {
        return unsafe { DefWindowProcW(window, message, wparam, lparam) };
    }
    if lparam != PRF_CLIENT as LPARAM || wparam == 0 {
        return 0;
    }
    let dc = wparam as HDC;
    let tiles = [
        (0, 0, 0x0000_00ff),
        (2, 0, 0x0000_ff00),
        (0, 2, 0x00ff_0000),
        (2, 2, 0x00ff_ffff),
    ];
    for (left, top, color) in tiles {
        let tile = RECT {
            left,
            top,
            right: left + 2,
            bottom: top + 2,
        };
        let brush = unsafe { CreateSolidBrush(color) };
        if brush.is_null() {
            return 0;
        }
        let painted = unsafe { FillRect(dc, &tile, brush) };
        unsafe { DeleteObject(brush) };
        if painted == 0 {
            return 0;
        }
    }
    1
}

#[test]
#[ignore = "opt-in Win32 test using an owned hidden HWND and synthetic memory surfaces"]
fn synthetic_hwnd_gdi_crops_and_converts_exact_pixels() {
    let class = FixtureClass::register();
    let hwnd = HiddenWindow::new(CLASS, class.0).unwrap();
    assert_eq!(unsafe { IsWindowVisible(hwnd.0) }, 0);
    let source = Surface::new(
        ptr::null_mut(),
        Rect {
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        },
    )
    .unwrap();
    // Only this test's own HWND sees the drawing command. Its client handler
    // writes known rectangles to the test's memory surface.
    assert_eq!(
        unsafe {
            SendMessageW(
                hwnd.0,
                WM_PRINTCLIENT,
                source.dc.0 as WPARAM,
                PRF_CLIENT as LPARAM,
            )
        },
        1
    );
    assert_ne!(unsafe { GdiFlush() }, 0);

    let selected = Rect {
        x: -10,
        y: -3,
        width: 2,
        height: 2,
    };
    let captured = copy_from_dc(source.dc.0, 1, 1, selected, SRCCOPY).unwrap();
    assert_eq!(captured.rect(), selected);
    assert_eq!(
        captured.rgba(),
        &[
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255
        ]
    );
    drop(source);
    let window_id = hwnd.0;
    drop(hwnd);
    assert_eq!(unsafe { IsWindow(window_id) }, 0);
}

#[test]
#[ignore = "opt-in Win32 test using only initialized application-owned memory surfaces"]
fn clipped_gdi_transfer_retains_only_selected_pixels_and_exact_bgra_conversion() {
    let source = Surface::new(
        ptr::null_mut(),
        Rect {
            x: 0,
            y: 0,
            width: 8,
            height: 4,
        },
    )
    .unwrap();
    let memory = unsafe { slice::from_raw_parts_mut(source.bits.as_ptr(), source.len) };
    for (index, pixel) in memory.chunks_exact_mut(4).enumerate() {
        pixel.copy_from_slice(&[197, 50 + (index / 8) as u8, 20 + (index % 8) as u8, 42]);
    }

    let bounds = Rect {
        x: -21,
        y: -12,
        width: 6,
        height: 3,
    };
    let clips = [
        Rect {
            x: -21,
            y: -12,
            width: 2,
            height: 2,
        },
        Rect {
            x: -17,
            y: -11,
            width: 2,
            height: 2,
        },
        Rect {
            x: -20,
            y: -12,
            width: 1,
            height: 1,
        },
    ];
    let frame = copy_clipped_from_dc(source.dc.0, 1, 1, bounds, clips, SRCCOPY).unwrap();
    assert_eq!(frame.rect(), bounds);
    for (index, pixel) in frame.rgba().chunks_exact(4).enumerate() {
        let x = index % 6;
        let y = index / 6;
        let expected = if (x < 2 && y < 2) || (x >= 4 && y >= 1) {
            [21 + x as u8, 51 + y as u8, 197, 255]
        } else {
            [0, 0, 0, 255]
        };
        assert_eq!(pixel, expected, "pixel ({x}, {y})");
    }
}
