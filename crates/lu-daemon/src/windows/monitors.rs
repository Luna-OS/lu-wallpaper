//! Lists the connected monitors.

use super::util::{from_wide, rect};
use lu_core::{Monitor, model::number_monitors};
use windows::{
    Win32::{
        Foundation::{LPARAM, RECT},
        Graphics::Gdi::{
            DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC,
            HMONITOR, MONITORINFO, MONITORINFOEXW,
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::{EDD_GET_DEVICE_INTERFACE_NAME, MONITORINFOF_PRIMARY},
        },
    },
    core::{BOOL, PCWSTR},
};

pub fn list() -> Vec<Monitor> {
    unsafe extern "system" fn callback(m: HMONITOR, _: HDC, _: *mut RECT, param: LPARAM) -> BOOL {
        let list = unsafe { &mut *(param.0 as *mut Vec<HMONITOR>) };
        list.push(m);
        true.into()
    }
    let mut handles: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(callback),
            LPARAM(&raw mut handles as isize),
        );
    }
    number_monitors(handles.into_iter().filter_map(describe).collect())
}

fn describe(handle: HMONITOR) -> Option<Monitor> {
    let mut info = MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: size_of::<MONITORINFOEXW>() as u32,
            ..Default::default()
        },
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(handle, (&raw mut info).cast()) }.as_bool() {
        return None;
    }
    let mut device = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    let known = unsafe {
        EnumDisplayDevicesW(
            PCWSTR(info.szDevice.as_ptr()),
            0,
            &mut device,
            EDD_GET_DEVICE_INTERFACE_NAME,
        )
    }
    .as_bool();
    let gdi_name = from_wide(&info.szDevice);
    let (id, name) = (from_wide(&device.DeviceID), from_wide(&device.DeviceString));
    let (mut dpi, mut unused) = (96, 0);
    let _ = unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused) };
    Some(Monitor {
        // Virtual displays do not always have a device path.
        id: if known && !id.is_empty() {
            id
        } else {
            gdi_name.clone()
        },
        name: if name.is_empty() { gdi_name } else { name },
        index: 0,
        bounds: rect(info.monitorInfo.rcMonitor),
        work_area: rect(info.monitorInfo.rcWork),
        primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        scale: dpi as f32 / 96.0,
    })
}
