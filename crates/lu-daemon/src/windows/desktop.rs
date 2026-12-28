//! Puts windows behind the desktop icons.
//!
//! Explorer creates a `WorkerW` window between wallpaper and icons when it receives the
//! undocumented message 0x052C. There are two layouts:
//!
//! * Up to Windows 11 23H2 the `WorkerW` is a top-level window and we become its child.
//! * Since 24H2 ("raised desktop") everything lives inside of `Progman`. Our windows have to be
//!   layered children of `Progman`, below the icons (`SHELLDLL_DefView`) and above `WorkerW`.
//!
//! The screen saver uses the same code with its own window as parent.

use super::util::{class_name, each_window};
use anyhow::{Context, Result, bail};
use lu_core::Rect;
use std::sync::Once;
use windows::{
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::{BLACK_BRUSH, GetStockObject, HBRUSH, MapWindowPoints},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, w},
};

const SPAWN_WORKERW: u32 = 0x052C;
const CLASS: PCWSTR = w!("LuWallpaperHost");
/// Only changes the order.
const KEEP: SET_WINDOW_POS_FLAGS =
    SET_WINDOW_POS_FLAGS(SWP_NOMOVE.0 | SWP_NOSIZE.0 | SWP_NOACTIVATE.0);

/// What is going to draw in a window.
#[derive(Copy, Clone, PartialEq)]
pub enum Content {
    Direct3D,
    /// The windows of the browser.
    Children,
}

#[derive(Copy, Clone, Debug)]
pub struct Desktop {
    parent: HWND,
    /// Icons, only set on the raised desktop.
    icons: Option<HWND>,
    /// Draws the static wallpaper, has to stay below us on the raised desktop.
    background: Option<HWND>,
    /// The windows ignore the mouse, their parent gets it instead.
    passive: bool,
}

/// Window handles may be used from any thread.
unsafe impl Send for Desktop {}

pub fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None) }
        .map(Into::into)
        .unwrap_or_default()
}

fn find_child(parent: HWND, class: PCWSTR) -> Option<HWND> {
    unsafe { FindWindowExW(Some(parent), None, class, None) }.ok()
}

impl Desktop {
    /// Windows go directly into `parent`.
    pub fn inside(parent: HWND, passive: bool) -> Self {
        Self {
            parent,
            icons: None,
            background: None,
            passive,
        }
    }

    pub fn attach() -> Result<Self> {
        let progman = unsafe { FindWindowW(w!("Progman"), None) }.context("Progman not found")?;
        // Explorer needs a moment for the new window, especially right after login.
        for attempt in 0..20 {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            unsafe {
                SendMessageTimeoutW(
                    progman,
                    SPAWN_WORKERW,
                    WPARAM(0xD),
                    LPARAM(1),
                    SMTO_NORMAL,
                    1000,
                    None,
                );
            }
            if let Some(desktop) = Self::find(progman) {
                log::info!("desktop: {desktop:?}");
                return Ok(desktop);
            }
        }
        bail!("WorkerW not found")
    }

    fn find(progman: HWND) -> Option<Self> {
        let style = unsafe { GetWindowLongPtrW(progman, GWL_EXSTYLE) } as u32;
        if style & WS_EX_NOREDIRECTIONBITMAP.0 != 0
            && let Some(icons) = find_child(progman, w!("SHELLDLL_DefView"))
        {
            return Some(Self {
                parent: progman,
                icons: Some(icons),
                background: find_child(progman, w!("WorkerW")),
                passive: false,
            });
        }
        let mut worker = None;
        each_window(|top| {
            if find_child(top, w!("SHELLDLL_DefView")).is_some() {
                // The WorkerW we are looking for is right behind the one with the icons.
                worker = unsafe { FindWindowExW(None, Some(top), w!("WorkerW"), None) }.ok();
                return false;
            }
            true
        });
        worker.map(|worker| Self::inside(worker, false))
    }

    pub fn is_alive(&self) -> bool {
        [Some(self.parent), self.icons, self.background]
            .into_iter()
            .flatten()
            .all(|hwnd| unsafe { IsWindow(Some(hwnd)) }.as_bool())
    }

    /// Explorer sometimes brings its own wallpaper to the front after the settings changed.
    pub fn restack(&self) {
        if let Some(background) = self.background {
            let _ = unsafe { SetWindowPos(background, Some(HWND_BOTTOM), 0, 0, 0, 0, KEEP) };
        }
    }

    /// Creates a hidden window for a wallpaper. It is shown with its first frame.
    pub fn create_window(&self, bounds: Rect, content: Content) -> Result<HWND> {
        static REGISTER: Once = Once::new();
        REGISTER.call_once(|| {
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance(),
                lpszClassName: CLASS,
                hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
                hbrBackground: HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0),
                ..Default::default()
            };
            unsafe { RegisterClassW(&class) };
        });
        let at = self.to_parent(bounds);
        let variant = std::env::var("LU_WALLPAPER_EXPERIMENT").unwrap_or_default();
        let layered = match (self.icons.is_some(), content) {
            (false, _) => WINDOW_EX_STYLE(0),
            (true, Content::Direct3D) if variant == "plain" => WINDOW_EX_STYLE(0),
            (true, Content::Direct3D) if variant == "composition" => WS_EX_NOREDIRECTIONBITMAP,
            (true, Content::Direct3D) if variant == "composition-layered" => {
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED
            }
            (true, _) => WS_EX_LAYERED,
        };
        let disabled = if self.passive {
            WS_DISABLED
        } else {
            WINDOW_STYLE(0)
        };
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOPARENTNOTIFY | layered,
                CLASS,
                w!("Lu Wallpaper"),
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS | disabled,
                at.x,
                at.y,
                at.w,
                at.h,
                Some(self.parent),
                None,
                Some(instance()),
                None,
            )
        }
        .context("wallpaper window")?;
        self.arrange(hwnd);
        Ok(hwnd)
    }

    /// Takes over the window of another program.
    pub fn adopt(&self, hwnd: HWND, bounds: Rect) -> Result<()> {
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let frame = WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX;
            let style = (style & !(frame | WS_POPUP).0) | WS_CHILD.0;
            SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let frame = WS_EX_DLGMODALFRAME | WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE | WS_EX_APPWINDOW;
            let mut ex = (ex & !frame.0) | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0;
            if self.icons.is_some() {
                ex |= WS_EX_LAYERED.0;
            }
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
            SetParent(hwnd, Some(self.parent)).context("SetParent")?;
        }
        self.arrange(hwnd);
        self.move_window(hwnd, bounds);
        let _ = unsafe { ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE) };
        Ok(())
    }

    /// Puts the window between icons and background.
    fn arrange(&self, hwnd: HWND) {
        let Some(icons) = self.icons else { return };
        unsafe {
            if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_LAYERED.0 != 0 {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            }
            let _ = SetWindowPos(hwnd, Some(icons), 0, 0, 0, 0, KEEP);
        }
        self.restack();
    }

    pub fn move_window(&self, hwnd: HWND, bounds: Rect) {
        let at = self.to_parent(bounds);
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                None,
                at.x,
                at.y,
                at.w,
                at.h,
                // Never waits for the program that owns the window.
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS,
            )
        };
    }

    fn to_parent(self, bounds: Rect) -> Rect {
        let mut origin = [POINT {
            x: bounds.x,
            y: bounds.y,
        }];
        unsafe { MapWindowPoints(None, Some(self.parent), &mut origin) };
        Rect {
            x: origin[0].x,
            y: origin[0].y,
            ..bounds
        }
    }
}

pub fn is_explorer_running() -> bool {
    unsafe { FindWindowW(w!("Progman"), None) }.is_ok()
}

/// Removes the last frame of a closed wallpaper by drawing the normal desktop again.
pub fn refresh() {
    unsafe {
        let _ = SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, None, SPIF_UPDATEINIFILE);
    }
}

fn icon_list() -> Option<HWND> {
    let mut list = None;
    each_window(|top| {
        list = find_child(top, w!("SHELLDLL_DefView"))
            .and_then(|view| find_child(view, w!("SysListView32")));
        list.is_none()
    });
    list
}

pub fn show_icons(visible: bool) -> Result<()> {
    let list = icon_list().context("desktop icons not found")?;
    let _ = unsafe { ShowWindowAsync(list, if visible { SW_SHOWNA } else { SW_HIDE }) };
    Ok(())
}

/// Whether a window belongs to the desktop itself (icons, wallpaper).
pub fn is_desktop(hwnd: HWND) -> bool {
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    matches!(class_name(root).as_str(), "Progman" | "WorkerW")
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        // Everything is painted by Direct3D or the browser.
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}
