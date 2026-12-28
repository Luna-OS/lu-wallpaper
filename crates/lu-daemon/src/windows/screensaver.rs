//! Shows the wallpapers as screen saver.
//!
//! Runs in its own process with the same engine, but inside a black window on top of everything
//! instead of the desktop.

use super::{
    desktop::{Desktop, instance},
    monitors, util,
};
use anyhow::{Context, Result, bail};
use lu_core::{Monitor, Settings, geometry::bounding_box};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{BLACK_BRUSH, ClientToScreen, GetStockObject, HBRUSH},
        UI::{
            Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

/// Starting it produces input, too: the click on "Preview" or the last key press.
const GRACE: Duration = Duration::from_millis(1500);

pub struct Screensaver {
    parent: HWND,
    /// Preview in the settings dialog of Windows.
    preview: bool,
    started: Instant,
    last_input: Option<u32>,
}

impl Screensaver {
    /// Covers all monitors.
    pub fn fullscreen() -> Result<Self> {
        let area = bounding_box(monitors::list().iter().map(|m| &m.bounds));
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance(),
            lpszClassName: w!("LuWallpaperScreensaver"),
            hbrBackground: HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0),
            ..Default::default()
        };
        let parent = unsafe {
            RegisterClassW(&class);
            CreateWindowExW(
                WS_EX_TOPMOST,
                class.lpszClassName,
                w!("Lu Wallpaper Screensaver"),
                WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN,
                area.x,
                area.y,
                area.w,
                area.h,
                None,
                None,
                Some(instance()),
                None,
            )
        }?;
        let _ = unsafe { SetForegroundWindow(parent) };
        Ok(Self {
            parent,
            preview: false,
            started: Instant::now(),
            last_input: None,
        })
    }

    /// `parent` is the little screen in the settings dialog.
    pub fn preview(parent: isize) -> Result<Self> {
        let parent = HWND(parent as *mut _);
        if !unsafe { IsWindow(Some(parent)) }.as_bool() {
            bail!("preview window is gone");
        }
        Ok(Self {
            parent,
            preview: true,
            started: Instant::now(),
            last_input: None,
        })
    }

    pub fn desktop(&self) -> Desktop {
        Desktop::inside(self.parent, true)
    }

    pub fn monitors(&self) -> Vec<Monitor> {
        let mut monitors = monitors::list();
        if self.preview {
            monitors.retain(|m| m.primary);
            if let (Some(monitor), Ok(area)) = (monitors.first_mut(), self.preview_area()) {
                monitor.bounds = area;
                monitor.work_area = area;
            }
        }
        monitors
    }

    fn preview_area(&self) -> Result<lu_core::Rect> {
        let mut area = RECT::default();
        let mut origin = POINT::default();
        unsafe {
            GetClientRect(self.parent, &mut area)?;
            ClientToScreen(self.parent, &mut origin)
                .ok()
                .context("ClientToScreen")?;
        }
        Ok(lu_core::Rect {
            x: origin.x,
            y: origin.y,
            ..util::rect(area)
        })
    }

    /// Nothing pauses a screen saver.
    pub fn settings(&self, settings: Settings) -> Settings {
        Settings {
            volume: if self.preview {
                0
            } else {
                settings.screensaver_volume
            },
            audio_only_on_desktop: false,
            pause_covered: false,
            pause_focused: false,
            pause_on_battery: false,
            pause_on_battery_saver: false,
            pause_on_remote: false,
            pause_apps: Vec::new(),
            ..settings
        }
    }

    /// Called several times per second.
    pub fn wants_to_quit(&mut self) -> bool {
        if !unsafe { IsWindow(Some(self.parent)) }.as_bool() {
            return true;
        }
        if self.preview || self.started.elapsed() < GRACE {
            return false;
        }
        let mut info = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
            return false;
        }
        info.dwTime != *self.last_input.get_or_insert(info.dwTime)
    }
}

impl Drop for Screensaver {
    fn drop(&mut self) {
        if !self.preview {
            let _ = unsafe { DestroyWindow(self.parent) };
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        // The wallpaper windows are disabled, so the cursor belongs to this window everywhere.
        WM_SETCURSOR => {
            unsafe { SetCursor(None) };
            LRESULT(1)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}
