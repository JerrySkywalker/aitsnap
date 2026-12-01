// SPDX-License-Identifier: Apache-2.0

use super::{
    CaptureError, Display, HDC, HMONITOR, RECT, Rect, Surface, blit_to, checked_rect,
    get_monitor_info, require_interactive_desktop, select_capture_union, win32_error,
};
use std::ptr;
use windows_sys::{
    Win32::{
        Foundation::POINT,
        Graphics::Gdi::{
            CAPTUREBLT, CreateDCW, DT_RASDISPLAY, DeleteDC, GetClipBox, GetDCOrgEx, GetDeviceCaps,
            GetMapMode, HORZRES, MM_TEXT, SIMPLEREGION, SRCCOPY, TECHNOLOGY, VERTRES,
        },
    },
    core::w,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct MonitorIdentity {
    pub(super) handle: HMONITOR,
    pub(super) name: [u16; 32],
    pub(super) bounds: Rect,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct DisplaySource {
    identity: MonitorIdentity,
    virtual_top_left: (i32, i32),
}

impl DisplaySource {
    pub(super) fn snapshot(
        observed: Vec<(Display, MonitorIdentity)>,
    ) -> Result<(Vec<Display>, Vec<Self>), CaptureError> {
        if observed
            .windows(2)
            .any(|pair| pair[0].1.name == pair[1].1.name)
        {
            return Err(CaptureError::DisplayLayoutChanged);
        }
        let virtual_top_left = (
            observed
                .iter()
                .map(|entry| entry.0.bounds.x)
                .min()
                .ok_or(CaptureError::NoDisplays)?,
            observed
                .iter()
                .map(|entry| entry.0.bounds.y)
                .min()
                .ok_or(CaptureError::NoDisplays)?,
        );
        Ok(observed
            .into_iter()
            .map(|(display, identity)| {
                (
                    display,
                    Self {
                        identity,
                        virtual_top_left,
                    },
                )
            })
            .unzip())
    }
}

pub(super) struct MonitorDc {
    dc: HDC,
    source: DisplaySource,
}

impl MonitorDc {
    pub(super) fn open(source: &DisplaySource) -> Result<Self, CaptureError> {
        // A named display DC targets the specified monitor and is held until
        // all of its clipped transfers are complete.
        let name = &source.identity.name;
        if name[0] == 0 || !name.contains(&0) {
            return Err(CaptureError::DisplayLayoutChanged);
        }
        let dc = unsafe { CreateDCW(w!("DISPLAY"), name.as_ptr(), ptr::null(), ptr::null()) };
        if dc.is_null() {
            return Err(win32_error("CreateDCW"));
        }
        Ok(Self {
            dc,
            source: *source,
        })
    }

    fn viewport(&self) -> Result<DeviceViewport, CaptureError> {
        let handle = self.source.identity.handle;
        let monitor = get_monitor_info(handle)?;
        let identity = MonitorIdentity {
            handle,
            name: monitor.szDevice,
            bounds: checked_rect(monitor.monitorInfo.rcMonitor)?,
        };

        let mut origin = POINT::default();
        if unsafe { GetDCOrgEx(self.dc, &mut origin) } == 0 {
            return Err(win32_error("GetDCOrgEx"));
        }
        let mut clip = RECT::default();
        if unsafe { GetClipBox(self.dc, &mut clip) } != SIMPLEREGION {
            return Err(CaptureError::DisplayLayoutChanged);
        }
        if unsafe { GetMapMode(self.dc) } != MM_TEXT
            || unsafe { GetDeviceCaps(self.dc, TECHNOLOGY as i32) } != DT_RASDISPLAY as i32
        {
            return Err(CaptureError::DisplayLayoutChanged);
        }
        Ok(DeviceViewport {
            identity,
            origin: (origin.x, origin.y),
            extent: (unsafe { GetDeviceCaps(self.dc, HORZRES as i32) }, unsafe {
                GetDeviceCaps(self.dc, VERTRES as i32)
            }),
            clip: checked_rect(clip)?,
        })
    }

    pub(super) fn copy(
        &self,
        bounds: Rect,
        clips: impl IntoIterator<Item = Rect>,
    ) -> Result<super::RgbaFrame, CaptureError> {
        let target = Surface::new(self.dc, bounds)?;
        select_capture_union(&target, bounds, clips)?;
        with_verified_source(
            self.source,
            bounds,
            || self.viewport(),
            |(x, y)| {
                require_interactive_desktop()?;
                blit_to(&target, self.dc, x, y, bounds, SRCCOPY | CAPTUREBLT)
            },
        )?;
        target.into_frame(bounds)
    }
}

impl Drop for MonitorDc {
    fn drop(&mut self) {
        unsafe { DeleteDC(self.dc) };
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DeviceViewport {
    identity: MonitorIdentity,
    origin: (i32, i32),
    extent: (i32, i32),
    clip: Rect,
}

fn with_verified_source<T>(
    source: DisplaySource,
    area: Rect,
    read: impl Fn() -> Result<DeviceViewport, CaptureError>,
    transfer: impl FnOnce((i32, i32)) -> Result<T, CaptureError>,
) -> Result<T, CaptureError> {
    let observed = read()?;
    let device = source.identity.bounds;
    let expected_clip = Rect {
        x: 0,
        y: 0,
        ..device
    };
    // The display DC origin is relative to the physical screen origin. Its
    // local raster must match the physical geometry shown to the user.
    let expected_x = i64::from(device.x) - i64::from(source.virtual_top_left.0);
    let expected_y = i64::from(device.y) - i64::from(source.virtual_top_left.1);
    if observed.identity != source.identity
        || observed.clip != expected_clip
        || i64::from(observed.origin.0) != expected_x
        || i64::from(observed.origin.1) != expected_y
        || i64::from(observed.extent.0) != i64::from(device.width)
        || i64::from(observed.extent.1) != i64::from(device.height)
    {
        return Err(CaptureError::DisplayLayoutChanged);
    }
    let requested = area.edges()?;
    if device
        .edges()?
        .intersection(requested)
        .is_none_or(|inside| inside.rect() != area)
    {
        return Err(CaptureError::OutsideDisplayLayout);
    }

    let x = i32::try_from(i64::from(area.x) - i64::from(device.x))
        .map_err(|_| CaptureError::InvalidRect)?;
    let y = i32::try_from(i64::from(area.y) - i64::from(device.y))
        .map_err(|_| CaptureError::InvalidRect)?;
    let result = transfer((x, y))?;
    if read()? != observed {
        return Err(CaptureError::DisplayLayoutChanged);
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
