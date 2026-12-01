// SPDX-License-Identifier: Apache-2.0

use super::{
    CaptureError, Display, Rect, RgbaFrame, batch::capture_batch_with, capture_with, clipboard_dib,
};
use std::{
    ffi::c_void,
    mem::size_of,
    ptr::{self, NonNull},
    slice,
};
use windows_sys::{
    Win32::{
        Foundation::{GetLastError, GlobalFree, HGLOBAL, HWND, LPARAM, RECT, SetLastError},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CombineRgn,
            CreateCompatibleDC, CreateDIBSection, CreateRectRgn, DIB_RGB_COLORS,
            DISPLAY_DEVICE_MIRRORING_DRIVER, DISPLAY_DEVICEW, DeleteDC, DeleteObject,
            EnumDisplayDevicesW, EnumDisplayMonitors, GdiFlush, GetDC, GetMonitorInfoW, HBITMAP,
            HDC, HGDIOBJ, HMONITOR, HRGN, MONITOR_DEFAULTTONULL, MONITORINFOEXW, MonitorFromWindow,
            NULLREGION, RGN_OR, ROP_CODE, ReleaseDC, SRCCOPY, SelectClipRgn, SelectObject,
        },
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_DIBV5,
            RemoteDesktop::{
                WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_UNLOCK, WTSActive,
                WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx,
            },
            StationsAndDesktops::{
                CloseDesktop, DESKTOP_READOBJECTS, GetThreadDesktop, GetUserObjectInformationW,
                HDESK, OpenInputDesktop, UOI_NAME,
            },
            Threading::GetCurrentThreadId,
        },
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                SetThreadDpiAwarenessContext,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, HWND_MESSAGE, MONITORINFOF_PRIMARY,
                WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    },
    core::{BOOL, w},
};

fn win32_error(operation: &'static str) -> CaptureError {
    CaptureError::System {
        operation,
        code: unsafe { GetLastError() },
    }
}

struct PhysicalCoordinates(DPI_AWARENESS_CONTEXT);

impl PhysicalCoordinates {
    fn enter() -> Result<Self, CaptureError> {
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if previous.is_null() {
            return Err(win32_error("SetThreadDpiAwarenessContext"));
        }
        Ok(Self(previous))
    }
}

impl Drop for PhysicalCoordinates {
    fn drop(&mut self) {
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

struct InputDesktop(HDESK);

impl Drop for InputDesktop {
    fn drop(&mut self) {
        unsafe { CloseDesktop(self.0) };
    }
}

fn desktop_name(handle: HDESK) -> Option<[u16; 256]> {
    if handle.is_null() {
        return None;
    }
    let mut value = [0; 256];
    let mut required = 0;
    let ok = unsafe {
        GetUserObjectInformationW(
            handle,
            UOI_NAME,
            value.as_mut_ptr().cast(),
            size_of::<[u16; 256]>() as u32,
            &mut required,
        )
    };
    (ok != 0).then_some(value)
}

struct SessionInfo(*mut u16);

impl Drop for SessionInfo {
    fn drop(&mut self) {
        unsafe { WTSFreeMemory(self.0.cast()) };
    }
}

fn require_interactive_desktop() -> Result<(), CaptureError> {
    let input = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
    if input.is_null() {
        return Err(CaptureError::DesktopUnavailable);
    }
    let input = InputDesktop(input);
    let current = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
    let input_name = desktop_name(input.0).ok_or(CaptureError::DesktopUnavailable)?;
    if desktop_name(current) != Some(input_name) {
        return Err(CaptureError::DesktopUnavailable);
    }

    let mut buffer = ptr::null_mut();
    let mut bytes = 0;
    let ok = unsafe {
        WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut bytes,
        )
    };
    if buffer.is_null() {
        return Err(CaptureError::SessionNotUnlocked);
    }
    let session = SessionInfo(buffer);
    if ok == 0 || (bytes as usize) < size_of::<WTSINFOEXW>() {
        return Err(CaptureError::SessionNotUnlocked);
    }
    // The WTS API owns this buffer. Only inspect level 1 status, never return
    // any of the usernames or client metadata also present in the response.
    let info = session.0.cast::<WTSINFOEXW>();
    if unsafe { ptr::addr_of!((*info).Level).read_unaligned() } != 1 {
        return Err(CaptureError::SessionNotUnlocked);
    }
    let (state, flags) = unsafe {
        let level = ptr::addr_of!((*info).Data.WTSInfoExLevel1);
        (
            ptr::addr_of!((*level).SessionState).read_unaligned(),
            ptr::addr_of!((*level).SessionFlags).read_unaligned(),
        )
    };
    if state != WTSActive || flags != WTS_SESSIONSTATE_UNLOCK as i32 {
        return Err(CaptureError::SessionNotUnlocked);
    }
    Ok(())
}

#[derive(Default)]
struct MonitorHandles {
    monitors: Vec<HMONITOR>,
    allocation_failed: bool,
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _dc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> BOOL {
    // EnumDisplayMonitors calls synchronously while this application-owned
    // context is live, and does not retain the pointer.
    let handles = unsafe { &mut *(data as *mut MonitorHandles) };
    if handles.monitors.try_reserve(1).is_err() {
        handles.allocation_failed = true;
        return 0;
    }
    handles.monitors.push(monitor);
    1
}

fn mirrored_devices() -> Vec<[u16; 32]> {
    let mut devices = Vec::new();
    for index in 0.. {
        let mut item = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        if unsafe { EnumDisplayDevicesW(ptr::null(), index, &mut item, 0) } == 0 {
            break;
        }
        if item.StateFlags & DISPLAY_DEVICE_MIRRORING_DRIVER != 0 {
            devices.push(item.DeviceName);
        }
    }
    devices
}

fn name_length(name: &[u16]) -> usize {
    name.iter()
        .position(|&unit| unit == 0)
        .unwrap_or(name.len())
}

fn monitor_dpi(monitor: HMONITOR, bounds: Rect) -> Option<u32> {
    // A hidden, non-activating window located on the monitor lets the
    // per-monitor-aware thread use the DPI-aware window API.
    let x = (i64::from(bounds.x) + i64::from(bounds.width) / 2) as i32;
    let y = (i64::from(bounds.y) + i64::from(bounds.height) / 2) as i32;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            ptr::null(),
            WS_POPUP,
            x,
            y,
            1,
            1,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        return None;
    }
    let window = HiddenWindow(hwnd);
    if unsafe { MonitorFromWindow(window.0, MONITOR_DEFAULTTONULL) } != monitor {
        return None;
    }
    let dpi = unsafe { GetDpiForWindow(window.0) };
    (dpi > 0).then_some(dpi)
}

mod monitor_source;
use monitor_source::{DisplaySource, MonitorDc, MonitorIdentity};

fn get_monitor_info(monitor: HMONITOR) -> Result<MONITORINFOEXW, CaptureError> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) } == 0 {
        return Err(win32_error("GetMonitorInfoW"));
    }
    Ok(info)
}

fn checked_rect(bounds: RECT) -> Result<Rect, CaptureError> {
    let width = u32::try_from(i64::from(bounds.right) - i64::from(bounds.left))
        .map_err(|_| CaptureError::InvalidRect)?;
    let height = u32::try_from(i64::from(bounds.bottom) - i64::from(bounds.top))
        .map_err(|_| CaptureError::InvalidRect)?;
    let bounds = Rect {
        x: bounds.left,
        y: bounds.top,
        width,
        height,
    };
    bounds.check_geometry()?;
    Ok(bounds)
}

fn enumerate_bound_displays() -> Result<Vec<(Display, MonitorIdentity)>, CaptureError> {
    let mut handles = MonitorHandles::default();
    let ok = unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(collect_monitor),
            (&raw mut handles) as LPARAM,
        )
    };
    if handles.allocation_failed {
        return Err(CaptureError::Allocation);
    }
    if ok == 0 {
        return Err(win32_error("EnumDisplayMonitors"));
    }

    let mirror_devices = mirrored_devices();
    let mut result = Vec::with_capacity(handles.monitors.len());
    for monitor in handles.monitors {
        let info = get_monitor_info(monitor)?;
        let device = &info.szDevice[..name_length(&info.szDevice)];
        if mirror_devices
            .iter()
            .any(|mirror| mirror[..name_length(mirror)] == *device)
        {
            continue;
        }

        let bounds = checked_rect(info.monitorInfo.rcMonitor)?;
        let dpi = monitor_dpi(monitor, bounds);
        let view = Display {
            id: String::from_utf16_lossy(device),
            bounds,
            dpi_x: dpi,
            dpi_y: dpi,
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        };
        result.push((
            view,
            MonitorIdentity {
                handle: monitor,
                name: info.szDevice,
                bounds,
            },
        ));
    }
    if result.is_empty() {
        return Err(CaptureError::NoDisplays);
    }
    result.sort_unstable_by(|a, b| a.0.id.cmp(&b.0.id));
    Ok(result)
}

fn enumerate_displays() -> Result<Vec<Display>, CaptureError> {
    Ok(enumerate_bound_displays()?
        .into_iter()
        .map(|(display, _)| display)
        .collect())
}

pub(super) fn displays() -> Result<Vec<Display>, CaptureError> {
    let _coordinates = PhysicalCoordinates::enter()?;
    enumerate_displays()
}

struct ScreenDc(HDC);

impl ScreenDc {
    fn open() -> Result<Self, CaptureError> {
        let dc = unsafe { GetDC(ptr::null_mut()) };
        if dc.is_null() {
            return Err(win32_error("GetDC"));
        }
        Ok(Self(dc))
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        unsafe { ReleaseDC(ptr::null_mut(), self.0) };
    }
}

struct MemoryDc(HDC);

impl Drop for MemoryDc {
    fn drop(&mut self) {
        unsafe { DeleteDC(self.0) };
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe { DeleteObject(self.0) };
    }
}

struct Surface {
    // Drop the bitmap after deselecting it and before deleting the DC.
    _bitmap: Bitmap,
    dc: MemoryDc,
    previous: HGDIOBJ,
    bits: NonNull<u8>,
    len: usize,
}

impl Surface {
    fn new(compatible_with: HDC, rect: Rect) -> Result<Self, CaptureError> {
        let len = rect.byte_len()?;
        let dc = unsafe { CreateCompatibleDC(compatible_with) };
        if dc.is_null() {
            return Err(win32_error("CreateCompatibleDC"));
        }
        let dc = MemoryDc(dc);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: rect.width as i32,
                biHeight: -(rect.height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: len as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = ptr::null_mut();
        let bitmap = unsafe {
            CreateDIBSection(
                compatible_with,
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                ptr::null_mut(),
                0,
            )
        };
        if bitmap.is_null() {
            return Err(win32_error("CreateDIBSection"));
        }
        let bitmap = Bitmap(bitmap);
        let bits = NonNull::new(bits.cast::<u8>()).ok_or(CaptureError::Allocation)?;
        // Initialize reserved bytes before GDI writes color channels.
        unsafe { bits.as_ptr().write_bytes(0, len) };
        let previous = unsafe { SelectObject(dc.0, bitmap.0) };
        if previous.is_null() || previous as isize == -1 {
            return Err(win32_error("SelectObject"));
        }
        Ok(Self {
            _bitmap: bitmap,
            dc,
            previous,
            bits,
            len,
        })
    }

    fn into_frame(self, rect: Rect) -> Result<RgbaFrame, CaptureError> {
        // The DIB owns this memory until self drops. Copy it before deletion.
        let bgra = unsafe { slice::from_raw_parts(self.bits.as_ptr(), self.len) };
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(self.len)
            .map_err(|_| CaptureError::Allocation)?;
        for pixel in bgra.chunks_exact(4) {
            rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
        }
        RgbaFrame::from_rgba(rect, rgba)
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe { SelectObject(self.dc.0, self.previous) };
    }
}

fn copy_from_dc(
    source: HDC,
    source_x: i32,
    source_y: i32,
    rect: Rect,
    mode: ROP_CODE,
) -> Result<RgbaFrame, CaptureError> {
    let target = Surface::new(source, rect)?;
    blit_to(&target, source, source_x, source_y, rect, mode)?;
    target.into_frame(rect)
}

fn blit_to(
    target: &Surface,
    source: HDC,
    source_x: i32,
    source_y: i32,
    rect: Rect,
    mode: ROP_CODE,
) -> Result<(), CaptureError> {
    if unsafe {
        BitBlt(
            target.dc.0,
            0,
            0,
            rect.width as i32,
            rect.height as i32,
            source,
            source_x,
            source_y,
            mode,
        )
    } == 0
    {
        return Err(win32_error("BitBlt"));
    }
    if unsafe { GdiFlush() } == 0 {
        return Err(win32_error("GdiFlush"));
    }
    Ok(())
}

struct Region(HRGN);

impl Region {
    fn new(left: i32, top: i32, right: i32, bottom: i32) -> Result<Self, CaptureError> {
        let handle = unsafe { CreateRectRgn(left, top, right, bottom) };
        if handle.is_null() {
            return Err(win32_error("CreateRectRgn"));
        }
        Ok(Self(handle))
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        unsafe { DeleteObject(self.0) };
    }
}

#[cfg(test)]
fn copy_clipped_from_dc(
    source: HDC,
    source_x: i32,
    source_y: i32,
    bounds: Rect,
    clips: impl IntoIterator<Item = Rect>,
    mode: ROP_CODE,
) -> Result<RgbaFrame, CaptureError> {
    let target = Surface::new(source, bounds)?;
    select_capture_union(&target, bounds, clips)?;
    blit_to(&target, source, source_x, source_y, bounds, mode)?;
    target.into_frame(bounds)
}

fn select_capture_union(
    target: &Surface,
    bounds: Rect,
    clips: impl IntoIterator<Item = Rect>,
) -> Result<(), CaptureError> {
    let union = Region::new(0, 0, 0, 0)?;
    for clip in clips {
        // Clip coordinates are local to the bounded destination DIB.
        let x = i64::from(clip.x) - i64::from(bounds.x);
        let y = i64::from(clip.y) - i64::from(bounds.y);
        let right = x + i64::from(clip.width);
        let bottom = y + i64::from(clip.height);
        if x < 0 || y < 0 || right > i64::from(bounds.width) || bottom > i64::from(bounds.height) {
            return Err(CaptureError::InvalidRect);
        }
        let piece = Region::new(x as i32, y as i32, right as i32, bottom as i32)?;
        if unsafe { CombineRgn(union.0, union.0, piece.0, RGN_OR) } <= NULLREGION {
            return Err(win32_error("CombineRgn"));
        }
    }
    // BitBlt clips at the destination. Pixels between the selected clips
    // remain untouched in this application-owned surface.
    if unsafe { SelectClipRgn(target.dc.0, union.0) } <= NULLREGION {
        return Err(win32_error("SelectClipRgn"));
    }
    Ok(())
}

pub(super) fn capture(rect: Rect, expected: Option<&[Display]>) -> Result<RgbaFrame, CaptureError> {
    let _coordinates = PhysicalCoordinates::enter()?;
    capture_with(
        rect,
        expected,
        require_interactive_desktop,
        enumerate_displays,
        |rect| {
            let screen = ScreenDc::open()?;
            copy_from_dc(screen.0, rect.x, rect.y, rect, SRCCOPY | CAPTUREBLT)
        },
    )
}

pub(super) fn capture_batch(
    rects: &[Rect],
    expected: &[Display],
) -> Result<Vec<RgbaFrame>, CaptureError> {
    let _coordinates = PhysicalCoordinates::enter()?;
    capture_batch_with(
        rects,
        expected,
        require_interactive_desktop,
        || DisplaySource::snapshot(enumerate_bound_displays()?),
        MonitorDc::open,
        |device, area| device.copy(area.bounds, area.crops.iter().map(|crop| crop.rect)),
    )
}

struct HiddenWindow(HWND);

impl HiddenWindow {
    fn new(class: *const u16, instance: *mut c_void) -> Result<Self, CaptureError> {
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class,
                ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                ptr::null_mut(),
                instance,
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(win32_error("CreateWindowExW"));
        }
        Ok(Self(hwnd))
    }
}

impl Drop for HiddenWindow {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.0) };
    }
}

struct Clipboard;

impl Clipboard {
    fn open(owner: &HiddenWindow) -> Result<Self, CaptureError> {
        if unsafe { OpenClipboard(owner.0) } == 0 {
            return Err(win32_error("OpenClipboard"));
        }
        Ok(Self)
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe { CloseClipboard() };
    }
}

struct GlobalMemory(HGLOBAL);

impl GlobalMemory {
    fn copy(data: &[u8]) -> Result<Self, CaptureError> {
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, data.len()) };
        if handle.is_null() {
            return Err(win32_error("GlobalAlloc"));
        }
        let memory = Self(handle);
        let target = unsafe { GlobalLock(memory.0) };
        if target.is_null() {
            return Err(win32_error("GlobalLock"));
        }
        unsafe {
            ptr::copy_nonoverlapping(data.as_ptr(), target.cast(), data.len());
            SetLastError(0);
            // A zero result with no error means the lock count reached zero.
            if GlobalUnlock(memory.0) == 0 && GetLastError() != 0 {
                return Err(win32_error("GlobalUnlock"));
            }
        }
        Ok(memory)
    }

    fn give_to_clipboard(mut self) -> Result<(), CaptureError> {
        if unsafe { SetClipboardData(u32::from(CF_DIBV5), self.0) }.is_null() {
            return Err(win32_error("SetClipboardData"));
        }
        self.0 = ptr::null_mut();
        Ok(())
    }
}

impl Drop for GlobalMemory {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { GlobalFree(self.0) };
        }
    }
}

pub(super) fn copy_to_clipboard(frame: &RgbaFrame) -> Result<(), CaptureError> {
    require_interactive_desktop()?;
    let bytes = clipboard_dib(frame)?;
    let memory = GlobalMemory::copy(&bytes)?;
    drop(bytes);
    let owner = HiddenWindow::new(w!("STATIC"), ptr::null_mut())?;
    let _clipboard = Clipboard::open(&owner)?;
    if unsafe { EmptyClipboard() } == 0 {
        return Err(win32_error("EmptyClipboard"));
    }
    memory.give_to_clipboard()
}

#[cfg(test)]
mod tests;
