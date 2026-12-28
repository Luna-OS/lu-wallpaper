//! Passes mouse and keyboard on to interactive wallpapers.
//!
//! The icons lie on top of the wallpaper, so it never receives input itself. Raw input is only
//! registered while an interactive wallpaper is playing: during a game nothing runs here.

use super::desktop::is_desktop;
use lu_core::{Rect, settings::InputForward};
use std::{
    cell::RefCell,
    collections::HashMap,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, WPARAM},
    UI::{
        Input::{
            GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
            RIDEV_INPUTSINK, RIDEV_REMOVE, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
            RegisterRawInputDevices,
        },
        WindowsAndMessaging::*,
    },
};

/// A gaming mouse reports up to 8000 movements per second, a page needs at most 120.
const MOVE_INTERVAL: Duration = Duration::from_millis(8);

const PAGE_GENERIC: u16 = 1;
const MOUSE: u16 = 2;
const KEYBOARD: u16 = 6;

#[derive(Copy, Clone)]
pub struct Target {
    pub hwnd: HWND,
    /// Virtual desktop coordinates.
    pub bounds: Rect,
}

thread_local! {
    static TARGETS: RefCell<HashMap<u64, Target>> = RefCell::default();
}

/// Sets which window of a wallpaper wants input. `None` while it is not playing.
pub fn set_target(key: u64, target: Option<Target>) {
    TARGETS.with_borrow_mut(|targets| match target {
        Some(target) => {
            targets.insert(key, target);
        }
        None => {
            targets.remove(&key);
        }
    });
}

fn targets() -> Vec<Target> {
    TARGETS.with_borrow(|targets| targets.values().copied().collect())
}

pub struct InputForwarder {
    window: HWND,
    mode: InputForward,
    always: bool,
    last_move: Instant,
    /// A movement was skipped, the timer delivers the final position.
    move_pending: bool,
    button_down: bool,
}

impl InputForwarder {
    pub fn new(window: HWND) -> Self {
        Self {
            window,
            mode: InputForward::Off,
            always: false,
            last_move: Instant::now(),
            move_pending: false,
            button_down: false,
        }
    }

    pub fn configure(&mut self, mode: InputForward, always: bool) {
        self.always = always;
        if mode == self.mode {
            return;
        }
        let wants = |mode: InputForward, usage: u16| match mode {
            InputForward::Off => false,
            InputForward::Mouse => usage == MOUSE,
            InputForward::MouseKeyboard => true,
        };
        for usage in [MOUSE, KEYBOARD] {
            let (old, new) = (wants(self.mode, usage), wants(mode, usage));
            if old == new {
                continue;
            }
            let device = RAWINPUTDEVICE {
                usUsagePage: PAGE_GENERIC,
                usUsage: usage,
                dwFlags: if new { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
                hwndTarget: if new { self.window } else { HWND::default() },
            };
            let size = size_of::<RAWINPUTDEVICE>() as u32;
            if let Err(e) = unsafe { RegisterRawInputDevices(&[device], size) } {
                log::warn!("raw input: {e}");
            }
        }
        self.mode = mode;
        self.button_down = false;
    }

    /// Handles `WM_INPUT`.
    pub fn raw_input(&mut self, handle: LPARAM) {
        let mut data = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        let read = unsafe {
            GetRawInputData(
                HRAWINPUT(handle.0 as *mut _),
                RID_INPUT,
                Some((&raw mut data).cast()),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if read == 0 || read == u32::MAX {
            return;
        }
        match data.header.dwType {
            t if t == RIM_TYPEMOUSE.0 => {
                let mouse = unsafe { data.data.mouse };
                let buttons = unsafe { mouse.Anonymous.Anonymous };
                let wheel = buttons.usButtonData as i16;
                self.mouse(u32::from(buttons.usButtonFlags), wheel);
            }
            t if t == RIM_TYPEKEYBOARD.0 => {
                let key = unsafe { data.data.keyboard };
                if !is_desktop(unsafe { GetForegroundWindow() }) {
                    return;
                }
                let released = u32::from(key.Flags) & RI_KEY_BREAK != 0;
                let extended = u32::from(key.Flags) & RI_KEY_E0 != 0;
                let mut param = 1u32 | u32::from(key.MakeCode) << 16 | u32::from(extended) << 24;
                if released {
                    param |= 0b11 << 30;
                }
                for target in targets() {
                    post(
                        target.hwnd,
                        key.Message,
                        WPARAM(key.VKey.into()),
                        LPARAM(param as isize),
                    );
                }
            }
            _ => {}
        }
    }

    fn mouse(&mut self, flags: u32, wheel: i16) {
        if flags == 0 {
            if self.last_move.elapsed() < MOVE_INTERVAL {
                if !self.move_pending {
                    self.move_pending = true;
                    unsafe { SetTimer(Some(self.window), super::TIMER_MOUSE, 10, None) };
                }
                return;
            }
            self.send_move();
            return;
        }
        let Some((x, y, over_desktop)) = cursor() else {
            return;
        };
        const MK_LBUTTON: usize = 1;
        const MK_RBUTTON: usize = 2;
        let (message, param) = match flags {
            f if f & RI_MOUSE_LEFT_BUTTON_DOWN != 0 => (WM_LBUTTONDOWN, MK_LBUTTON),
            f if f & RI_MOUSE_LEFT_BUTTON_UP != 0 => (WM_LBUTTONUP, 0),
            f if f & RI_MOUSE_RIGHT_BUTTON_DOWN != 0 => (WM_RBUTTONDOWN, MK_RBUTTON),
            f if f & RI_MOUSE_RIGHT_BUTTON_UP != 0 => (WM_RBUTTONUP, 0),
            f if f & RI_MOUSE_WHEEL != 0 => (WM_MOUSEWHEEL, (wheel as u16 as usize) << 16),
            _ => return,
        };
        // A release always goes through if the wallpaper has seen the press.
        let release = matches!(message, WM_LBUTTONUP | WM_RBUTTONUP);
        if !over_desktop && !(release && self.button_down) {
            return;
        }
        if message != WM_MOUSEWHEEL {
            self.button_down = !release;
        }
        for t in targets().iter().filter(|t| t.bounds.contains(x, y)) {
            // The wheel is the only message with screen coordinates.
            let at = if message == WM_MOUSEWHEEL {
                (x, y)
            } else {
                local(t, x, y)
            };
            post(t.hwnd, message, WPARAM(param), pack(at));
        }
    }

    /// Called by the timer for a skipped movement.
    pub fn flush(&mut self) {
        let _ = unsafe { KillTimer(Some(self.window), super::TIMER_MOUSE) };
        if self.move_pending {
            self.send_move();
        }
    }

    fn send_move(&mut self) {
        self.move_pending = false;
        self.last_move = Instant::now();
        let Some((x, y, over_desktop)) = cursor() else {
            return;
        };
        if !over_desktop && !self.always && !self.button_down {
            return;
        }
        let buttons = usize::from(self.button_down);
        for t in targets().iter().filter(|t| t.bounds.contains(x, y)) {
            post(t.hwnd, WM_MOUSEMOVE, WPARAM(buttons), pack(local(t, x, y)));
        }
    }
}

fn cursor() -> Option<(i32, i32, bool)> {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.ok()?;
    Some((p.x, p.y, is_desktop(unsafe { WindowFromPoint(p) })))
}

fn local(target: &Target, x: i32, y: i32) -> (i32, i32) {
    (x - target.bounds.x, y - target.bounds.y)
}

fn pack((x, y): (i32, i32)) -> LPARAM {
    LPARAM(((y as u32) << 16 | (x as u32 & 0xffff)) as i32 as isize)
}

fn post(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) {
    // Posting never waits for the browser.
    let _ = unsafe { PostMessageW(Some(hwnd), message, wparam, lparam) };
}
