//! Notices when a wallpaper is covered, without polling.
//!
//! Lively checks all windows twice per second. Here Windows tells us through event hooks when
//! something relevant happened. Moves are only observed for the thread of the foreground window,
//! because a global hook would also fire for every single mouse movement.

use super::util::{class_name, each_window, process_id, process_name, rect};
use lu_core::playback::{AppWindow, SystemState};
use std::cell::{Cell, RefCell};
use windows::Win32::{
    Foundation::{HANDLE, HWND, RECT},
    Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
    System::{
        Power::{
            GetSystemPowerStatus, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
            SYSTEM_POWER_STATUS,
        },
        RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification},
        SystemServices::{
            GUID_ACDC_POWER_SOURCE, GUID_CONSOLE_DISPLAY_STATE, GUID_POWER_SAVING_STATUS,
        },
    },
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
        Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState},
        WindowsAndMessaging::*,
    },
};

/// Delay between an event and the check. Collects bursts and lets animations finish.
const SETTLE_MS: u32 = 80;
/// Catches the rare changes that no event reports.
const SAFETY_NET_MS: u32 = 5000;

thread_local! {
    static TIMER_WINDOW: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static PENDING: Cell<bool> = const { Cell::new(false) };
    static MOVE_HOOK: RefCell<Option<(u32, Hook)>> = const { RefCell::new(None) };
}

/// Desktop, taskbar, start menu, task view ... never count as covering window.
const SHELL_CLASSES: [&str; 11] = [
    "WorkerW",
    "Progman",
    "Windows.UI.Core.CoreWindow",
    "MultitaskingViewFrame",
    "XamlExplorerHostIslandWindow",
    "WindowsDashboard",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "RainmeterMeterWindow",
    "_cls_desk_",
];

struct Hook(HWINEVENTHOOK);

impl Hook {
    fn new(first: u32, last: u32, thread: u32) -> Self {
        Self(unsafe {
            SetWinEventHook(
                first,
                last,
                None,
                Some(on_event),
                0,
                thread,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        })
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        let _ = unsafe { UnhookWinEvent(self.0) };
    }
}

unsafe extern "system" fn on_event(
    _: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    // Carets, cursors and controls inside of windows are irrelevant.
    if object == OBJID_WINDOW.0 && child == 0 && !hwnd.is_invalid() {
        request_check();
    }
}

/// Schedules a check on this thread.
pub fn request_check() {
    if !PENDING.replace(true) {
        unsafe {
            SetTimer(
                Some(TIMER_WINDOW.get()),
                super::TIMER_CHECK,
                SETTLE_MS,
                None,
            )
        };
    }
}

pub struct Watcher {
    _hooks: Vec<Hook>,
    pub locked: bool,
    pub display_off: bool,
}

impl Watcher {
    /// `window` receives the timers and notifications.
    pub fn new(window: HWND) -> Self {
        TIMER_WINDOW.set(window);
        for guid in [
            &GUID_CONSOLE_DISPLAY_STATE,
            &GUID_ACDC_POWER_SOURCE,
            &GUID_POWER_SAVING_STATUS,
        ] {
            let result = unsafe {
                RegisterPowerSettingNotification(
                    HANDLE(window.0),
                    guid,
                    DEVICE_NOTIFY_WINDOW_HANDLE,
                )
            };
            if let Err(e) = result {
                log::warn!("power notification: {e}");
            }
        }
        if let Err(e) = unsafe { WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) } {
            log::warn!("session notification: {e}");
        }
        unsafe { SetTimer(Some(window), super::TIMER_SAFETY_NET, SAFETY_NET_MS, None) };
        request_check();
        Self {
            _hooks: vec![
                Hook::new(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, 0),
                Hook::new(EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND, 0),
                Hook::new(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND, 0),
                Hook::new(EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, 0),
                Hook::new(EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED, 0),
            ],
            locked: false,
            display_off: false,
        }
    }

    /// Handles `PBT_POWERSETTINGCHANGE`.
    pub fn power_setting(&mut self, setting: &POWERBROADCAST_SETTING) {
        if setting.PowerSetting == GUID_CONSOLE_DISPLAY_STATE {
            // 0 = off, 1 = on, 2 = dimmed
            self.display_off = setting.Data[0] == 0;
        }
        request_check();
    }

    pub fn check(&self, with_program_names: bool) -> SystemState {
        PENDING.set(false);
        let foreground = unsafe { GetForegroundWindow() };
        follow(foreground);
        let mut windows = Vec::new();
        each_window(|hwnd| {
            if let Some(rect) = visible_app_rect(hwnd) {
                windows.push(AppWindow {
                    rect,
                    exe: if with_program_names {
                        process_name(process_id(hwnd))
                    } else {
                        String::new()
                    },
                    foreground: hwnd == foreground,
                });
            }
            true
        });
        let mut power = SYSTEM_POWER_STATUS::default();
        let power_known = unsafe { GetSystemPowerStatus(&mut power) }.is_ok();
        SystemState {
            locked: self.locked,
            display_off: self.display_off,
            exclusive_fullscreen: unsafe { SHQueryUserNotificationState() }
                .is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN),
            remote_session: unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0,
            on_battery: power_known && power.ACLineStatus == 0,
            battery_saver: power_known && power.SystemStatusFlag == 1,
            windows,
        }
    }
}

/// Observes moves and size changes of the thread that owns the foreground window. That is how
/// maximising with the title bar button is noticed.
fn follow(foreground: HWND) {
    let thread = unsafe { GetWindowThreadProcessId(foreground, None) };
    MOVE_HOOK.with_borrow_mut(|hook| {
        if hook.as_ref().is_none_or(|(t, _)| *t != thread) {
            *hook = (thread != 0).then(|| {
                (
                    thread,
                    Hook::new(
                        EVENT_OBJECT_LOCATIONCHANGE,
                        EVENT_OBJECT_LOCATIONCHANGE,
                        thread,
                    ),
                )
            });
        }
    });
}

/// Visible bounds if this is a normal application window.
fn visible_app_rect(hwnd: HWND) -> Option<lu_core::Rect> {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let ex = WINDOW_EX_STYLE(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32);
        if ex.contains(WS_EX_TOOLWINDOW)
            || ex.contains(WS_EX_TRANSPARENT)
            || (ex.contains(WS_EX_NOACTIVATE) && !ex.contains(WS_EX_APPWINDOW))
        {
            return None;
        }
        // Windows of other virtual desktops and suspended store apps are cloaked.
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        if cloaked != 0 || GetWindowTextLengthW(hwnd) == 0 {
            return None;
        }
        if SHELL_CLASSES
            .iter()
            .any(|c| c.eq_ignore_ascii_case(&class_name(hwnd)))
        {
            return None;
        }
        // Without the invisible resize border.
        let mut bounds = RECT::default();
        let size = size_of::<RECT>() as u32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut bounds).cast(),
            size,
        )
        .is_err()
        {
            GetWindowRect(hwnd, &mut bounds).ok()?;
        }
        let bounds = rect(bounds);
        (!bounds.is_empty()).then_some(bounds)
    }
}
