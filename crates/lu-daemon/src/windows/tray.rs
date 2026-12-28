//! Icon in the notification area.

use super::{desktop::instance, util::wide};
use lu_core::{
    APP_NAME,
    i18n::tr,
    ipc::{Request, Target},
};
use windows::{
    Win32::{
        Foundation::{HWND, POINT},
        UI::{
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
                NIM_SETVERSION, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
            },
            WindowsAndMessaging::*,
        },
    },
    core::PCWSTR,
};

const ID: u32 = 1;
/// Resource id that `winresource` uses for the program icon.
const ICON: u16 = 1;

pub struct Tray {
    data: NOTIFYICONDATAW,
    paused: bool,
}

impl Tray {
    pub fn new(window: HWND) -> Self {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: super::WM_TRAY,
            hIcon: unsafe {
                LoadIconW(Some(instance()), PCWSTR(ICON as usize as *const u16))
                    .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            }
            .unwrap_or_default(),
            ..Default::default()
        };
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let mut tray = Self {
            data,
            paused: false,
        };
        tray.set_tip();
        tray.add();
        tray
    }

    /// Also needed again after Explorer restarted.
    pub fn add(&self) {
        unsafe {
            // Right after login the taskbar may not exist yet. `TaskbarCreated` follows then.
            let _ = Shell_NotifyIconW(NIM_ADD, &self.data);
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &self.data);
        }
    }

    fn set_tip(&mut self) {
        let tip = if self.paused {
            format!("{APP_NAME} - {}", tr("pausiert", "paused"))
        } else {
            APP_NAME.to_owned()
        };
        self.data.szTip = [0; 128];
        for (to, from) in self.data.szTip.iter_mut().zip(wide(&tip)) {
            *to = from;
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        if paused != self.paused {
            self.paused = paused;
            self.set_tip();
            let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data) };
        }
    }

    /// Opens the context menu and returns what was chosen.
    pub fn menu(&self) -> Option<Request> {
        let pause = if self.paused {
            tr("Fortsetzen", "Resume")
        } else {
            tr("Pausieren", "Pause")
        };
        let entries: [Option<(&str, Request)>; 7] = [
            Some((tr("Öffnen", "Open"), Request::ShowUi)),
            None,
            Some((
                tr("Zufälliges Wallpaper", "Random wallpaper"),
                Request::SetWallpaper {
                    target: Target::Random,
                    monitor: None,
                },
            )),
            Some((pause, Request::SetPaused { paused: None })),
            Some((
                tr("Alle Wallpaper schließen", "Close all wallpapers"),
                Request::CloseWallpaper { monitor: None },
            )),
            None,
            Some((tr("Beenden", "Quit"), Request::Quit)),
        ];
        let chosen = unsafe {
            let menu = CreatePopupMenu().ok()?;
            for (i, entry) in entries.iter().enumerate() {
                let _ = match entry {
                    Some((text, _)) => {
                        AppendMenuW(menu, MF_STRING, i + 1, PCWSTR(wide(text).as_ptr()))
                    }
                    None => AppendMenuW(menu, MF_SEPARATOR, 0, None),
                };
            }
            let _ = SetMenuDefaultItem(menu, 1, 0);
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            // Otherwise the menu would stay open when clicking elsewhere.
            let _ = SetForegroundWindow(self.data.hWnd);
            let chosen = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                p.x,
                p.y,
                None,
                self.data.hWnd,
                None,
            );
            let _ = DestroyMenu(menu);
            chosen.0
        };
        entries
            .into_iter()
            .nth((chosen as usize).checked_sub(1)?)?
            .map(|(_, request)| request)
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data) };
    }
}
