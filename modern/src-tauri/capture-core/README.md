# AITSnap Modern capture core

This crate implements the native capture boundary for the Windows Modern host. It is separate from the existing Qt applications and uses physical device pixels in half-open rectangles. Coordinates may be negative. The selection must fit within the union of active monitors. This allows spans across adjoining displays and rejects holes, oversized images, and coordinates outside the live layout.

The host displays the monitor snapshot and obtains an explicit user Capture action. It passes its saved native monitor snapshot to `capture_rect_checked`. The crate re-reads that layout immediately before and after capture and rejects changes. It also checks for an active, unlocked session and the application's interactive desktop. Call the capture operation on a native worker thread. The crate temporarily selects per-monitor-v2 awareness for the calling thread and restores its previous context. The optional DPI values are informational. For each monitor, a hidden non-activating HWND is used to read effective DPI from the Win32 window API. Display IDs are GDI session names and should be refreshed on display changes. Replugging that presents the same GDI device names, physical bounds and DPI is indistinguishable from an unchanged layout.

The frame owns up to 16,777,216 pixels in top-down RGBA8 with opaque alpha for GDI capture. It may also accept validated straight-alpha RGBA from the host. Copy writes a CF_DIBV5 image to the current local clipboard following an explicit user Copy action. It allocates and serializes the image before opening or clearing the clipboard. A successful write replaces existing clipboard contents.

## Validation

From this crate directory on Windows, using the pinned public registry inputs and the normal Rust/MSVC linker environment:

```powershell
cargo test --locked --offline --lib
cargo test --locked --offline --lib win32::tests::synthetic_hwnd_gdi_crops_and_converts_exact_pixels -- --exact --ignored --nocapture
```

The first command covers rectangle and allocation checks, display-union geometry, locked or unavailable desktop early rejection, rejection of changed layout, and clipboard image serialization without accessing the clipboard. The session tests use synthetic status responses. The opt-in second command creates its own message-only HWND, draws four synthetic tiles into an owned memory DIB via WM_PRINTCLIENT, exercises the same GDI blit and channel conversion used for capture, and verifies the HWND is destroyed. The probe never calls the screen-capture API, never enumerates or captures another window, and never writes the clipboard, generates an image file, or sends input events. Live desktop capture, physical mixed-DPI monitor replug, and system clipboard integration require a separate test environment and approval to select the synthetic surface or replace that environment's clipboard.

## Source and license

- AITSnap's existing desktop capture and scene separation are the source of the behavior boundary. The Rust implementation is new and uses the public Win32 APIs. [Legacy capture](../../../src/adapters/win_capture.cpp) · [Capture and scene decision](../../../docs/adr/0003-capture-batch-scene-separation.md)
- The crate uses the repository's Apache-2.0 license. Direct public registry dependencies are serde 1.0.229 (MIT or Apache-2.0) and windows-sys 0.61.2 (MIT or Apache-2.0). The lockfile binds the resolved dependencies. [Repository license](../../../LICENSE) · [serde crate](https://crates.io/crates/serde/1.0.229) · [windows-sys crate](https://crates.io/crates/windows-sys/0.61.2)
- Native implementation sources. [Display enumeration](https://learn.microsoft.com/en-us/windows/win32/gdi/enumeration-and-display-control) · [GDI bitmap operations](https://learn.microsoft.com/en-us/windows/win32/gdi/bitmap-functions) · [Desktop object APIs](https://learn.microsoft.com/en-us/windows/win32/winstation/window-station-and-desktop-functions) · [Session lock flags](https://learn.microsoft.com/en-us/windows/win32/api/wtsapi32/ns-wtsapi32-wtsinfoex_level1_w) · [Window DPI](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getdpiforwindow) · [Clipboard memory ownership](https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-operations)
