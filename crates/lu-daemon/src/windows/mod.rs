//! Everything that is specific to Windows.
//!
//! The main thread owns the engine and all windows. The wallpaper windows are children of
//! Explorer, which means that both share an input queue: if this thread blocks, the desktop
//! blocks. Window procedures therefore only note what happened, the main loop does the work, and
//! everything slow runs on other threads.

mod desktop;
mod feeds;
mod input;
mod logger;
mod media;
mod monitors;
mod program;
mod screensaver;
mod tasks;
mod thumbnail;
mod tray;
mod util;
mod watch;
mod web;

use self::{
    desktop::Desktop,
    input::InputForwarder,
    screensaver::Screensaver,
    tray::Tray,
    util::{pcwstr, quoted, sibling, wide},
    watch::Watcher,
};
use crate::{
    engine::{Engine, Message},
    platform::{Mailbox, Platform, Player, PlayerSpec, View},
    server,
};
use anyhow::{Context, Result, bail};
use lu_core::{
    APP_NAME, Monitor, Settings,
    i18n::{self, tr},
    ipc::{Client, Request},
    paths::Paths,
    settings::InputForward,
};
use std::{
    cell::RefCell,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::{
            Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx},
            Power::POWERBROADCAST_SETTING,
            Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW},
            Threading::CREATE_NO_WINDOW,
        },
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

const TIMER_CHECK: usize = 1;
const TIMER_SAFETY_NET: usize = 2;
const TIMER_MOUSE: usize = 3;
const TIMER_DISPLAY: usize = 4;
const TIMER_SCREENSAVER: usize = 5;

/// Something is waiting in a queue.
const WM_WAKE: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;

/// Changing the resolution causes a whole series of messages.
const DISPLAY_SETTLE_MS: u32 = 500;
const SESSION_LOCK: usize = 7;
const SESSION_UNLOCK: usize = 8;
const RESUMED: usize = 0x12;
const POWER_SETTING_CHANGED: usize = 0x8013;
const TRAY_SELECT: u32 = WM_USER;
const TRAY_KEY_SELECT: u32 = WM_USER + 1;

/// Without this switch the user interface opens, too.
const BACKGROUND: &str = "--background";

/// What the window procedure noted for the main loop.
enum Event {
    TaskbarCreated,
    DisplayChanged,
    PowerSetting(POWERBROADCAST_SETTING),
    Locked(bool),
    Resumed,
    Tray(u32),
    Timer(usize),
    Quit,
}

thread_local! {
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
    static TASKBAR_CREATED: u32 = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
}

enum Mode {
    Normal {
        background: bool,
    },
    Screensaver,
    Preview(isize),
    /// The "Settings" button of the screen saver dialog.
    Configure,
}

impl Mode {
    /// Windows starts screen savers with `/s`, `/p 1234`, `/c:1234` or `/c`.
    fn parse(arguments: &[String]) -> Self {
        let first = arguments
            .first()
            .map(|a| a.to_lowercase())
            .unwrap_or_default();
        let (switch, value) = first.split_once(':').unwrap_or((&first, ""));
        let value = if value.is_empty() {
            arguments.get(1).map_or("", |a| a)
        } else {
            value
        };
        match switch {
            "/s" | "-s" => Self::Screensaver,
            "/p" | "-p" => value.parse().map_or(Self::Configure, Self::Preview),
            "/c" | "-c" => Self::Configure,
            _ => Self::Normal {
                background: arguments.iter().any(|a| a == BACKGROUND),
            },
        }
    }
}

pub fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mode = Mode::parse(&arguments);
    let paths = Paths::new();
    logger::init(&paths.log());
    let settings = Settings::load(&paths);
    i18n::set_language(settings.language);
    if let Err(e) = run(mode, paths, settings) {
        log::error!("{e:#}");
        let text = wide(format!("{e:#}"));
        unsafe {
            MessageBoxW(
                None,
                pcwstr(&text),
                w!("Lu Wallpaper"),
                MB_OK | MB_ICONERROR,
            )
        };
    }
}

fn run(mode: Mode, paths: Paths, settings: Settings) -> Result<()> {
    let wants_ui = matches!(mode, Mode::Normal { background: false } | Mode::Configure);
    let screensaver_mode = matches!(mode, Mode::Screensaver | Mode::Preview(_));
    if !screensaver_mode && let Ok(mut client) = Client::connect() {
        // Already running.
        if wants_ui {
            client.request(&Request::ShowUi)?;
        }
        return Ok(());
    }
    log::info!("{APP_NAME} {} starting", lu_core::VERSION);
    unsafe {
        // Fails if the manifest already took care of it.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
    }
    let window = create_main_window()?;
    tasks::init(window);
    let (mailbox, inbox) = Mailbox::new(tasks::wake);
    let screensaver = match mode {
        Mode::Screensaver => Some(Screensaver::fullscreen()?),
        Mode::Preview(parent) => Some(Screensaver::preview(parent)?),
        _ => None,
    };
    let settings = match &screensaver {
        Some(s) => s.settings(settings),
        None => settings,
    };
    let mut platform = WindowsPlatform {
        desktop: screensaver.as_ref().map(Screensaver::desktop),
        tray: None,
        input: InputForwarder::new(window),
        browser_data: paths.webview(),
        with_program_names: false,
        screensaver,
    };
    let mut watcher = None;
    if platform.screensaver.is_none() {
        // Fails if another instance was faster.
        server::start(mailbox.clone()).context("pipe")?;
        platform.tray = Some(Tray::new(window));
        watcher = Some(Watcher::new(window));
        if settings.autostart {
            // The folder may have been moved.
            platform.set_autostart(true)?;
        }
        if wants_ui && let Err(e) = platform.show_ui() {
            log::error!("{e:#}");
        }
    } else {
        unsafe { SetTimer(Some(window), TIMER_SCREENSAVER, 100, None) };
    }
    let engine = Engine::new(platform, paths, settings, mailbox);
    let mut app = App {
        window,
        engine,
        inbox,
        watcher,
    };
    app.run();
    // Closes the wallpapers and writes pending settings.
    drop(app);
    if !screensaver_mode {
        desktop::refresh();
    }
    log::info!("bye");
    Ok(())
}

fn create_main_window() -> Result<HWND> {
    let class = WNDCLASSW {
        lpfnWndProc: Some(main_window_proc),
        hInstance: desktop::instance(),
        lpszClassName: w!("LuWallpaperMain"),
        ..Default::default()
    };
    // Not a message-only window, those do not receive broadcasts.
    let window = unsafe {
        RegisterClassW(&class);
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.lpszClassName,
            w!("Lu Wallpaper background process"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(desktop::instance()),
            None,
        )
    }?;
    Ok(window)
}

/// Remembers an event and makes sure that the main loop sees it.
fn note(window: HWND, event: Event) {
    EVENTS.with_borrow_mut(|events| events.push(event));
    let _ = unsafe { PostMessageW(Some(window), WM_WAKE, WPARAM(0), LPARAM(0)) };
}

unsafe extern "system" fn main_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TIMER => note(hwnd, Event::Timer(wparam.0)),
        WM_TRAY => note(hwnd, Event::Tray(lparam.0 as u32 & 0xffff)),
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => note(hwnd, Event::DisplayChanged),
        WM_POWERBROADCAST => match wparam.0 {
            POWER_SETTING_CHANGED if lparam.0 != 0 => {
                let setting = unsafe { *(lparam.0 as *const POWERBROADCAST_SETTING) };
                note(hwnd, Event::PowerSetting(setting));
            }
            RESUMED => note(hwnd, Event::Resumed),
            _ => {}
        },
        WM_WTSSESSION_CHANGE => match wparam.0 {
            SESSION_LOCK => note(hwnd, Event::Locked(true)),
            SESSION_UNLOCK => note(hwnd, Event::Locked(false)),
            _ => {}
        },
        WM_CLOSE => note(hwnd, Event::Quit),
        WM_ENDSESSION if wparam.0 != 0 => note(hwnd, Event::Quit),
        _ if message == TASKBAR_CREATED.with(|m| *m) => note(hwnd, Event::TaskbarCreated),
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    // Also means "yes, you may shut down / suspend".
    LRESULT(1)
}

struct App {
    window: HWND,
    engine: Engine<WindowsPlatform>,
    inbox: mpsc::Receiver<Message>,
    watcher: Option<Watcher>,
}

impl App {
    fn run(&mut self) {
        let mut message = MSG::default();
        while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
            if message.message == WM_INPUT && message.hwnd == self.window {
                self.engine.platform.input.raw_input(message.lParam);
            }
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            if !self.work() {
                break;
            }
        }
    }

    /// Handles everything that has piled up. Returns false when it is time to go.
    fn work(&mut self) -> bool {
        tasks::run_jobs();
        for event in EVENTS.take() {
            if !self.event(event) {
                return false;
            }
        }
        while let Ok(message) = self.inbox.try_recv() {
            self.engine.handle(message);
            if self.engine.wants_to_quit() {
                return false;
            }
        }
        true
    }

    fn event(&mut self, event: Event) -> bool {
        match event {
            Event::TaskbarCreated => {
                if let Some(tray) = &self.engine.platform.tray {
                    tray.add();
                }
                self.check_desktop();
            }
            Event::DisplayChanged => unsafe {
                SetTimer(Some(self.window), TIMER_DISPLAY, DISPLAY_SETTLE_MS, None);
            },
            Event::PowerSetting(setting) => {
                if let Some(watcher) = &mut self.watcher {
                    watcher.power_setting(&setting);
                }
            }
            Event::Locked(locked) => {
                if let Some(watcher) = &mut self.watcher {
                    watcher.locked = locked;
                    watch::request_check();
                }
            }
            Event::Resumed => watch::request_check(),
            Event::Tray(message) => return self.tray(message),
            Event::Timer(id) => return self.timer(id),
            Event::Quit => return false,
        }
        true
    }

    fn timer(&mut self, id: usize) -> bool {
        if tasks::run_timer(id) {
            return true;
        }
        match id {
            TIMER_CHECK => {
                let _ = unsafe { KillTimer(Some(self.window), id) };
                self.check_windows();
            }
            TIMER_SAFETY_NET => {
                self.check_desktop();
                self.check_windows();
            }
            TIMER_MOUSE => self.engine.platform.input.flush(),
            TIMER_DISPLAY => {
                let _ = unsafe { KillTimer(Some(self.window), id) };
                if let Some(desktop) = &self.engine.platform.desktop {
                    desktop.restack();
                }
                self.engine.handle(Message::MonitorsChanged);
                watch::request_check();
            }
            TIMER_SCREENSAVER => {
                if self
                    .engine
                    .platform
                    .screensaver
                    .as_mut()
                    .is_some_and(|s| s.wants_to_quit())
                {
                    return false;
                }
            }
            _ => {}
        }
        true
    }

    fn check_windows(&mut self) {
        if let Some(watcher) = &self.watcher {
            let state = watcher.check(self.engine.platform.with_program_names);
            self.engine.handle(Message::System(state));
        }
    }

    /// Explorer takes our windows with it when it restarts.
    fn check_desktop(&mut self) {
        let platform = &mut self.engine.platform;
        if platform.screensaver.is_some() || platform.desktop.is_some_and(|d| d.is_alive()) {
            return;
        }
        let lost = platform.desktop.take().is_some();
        if lost {
            log::warn!("Explorer has restarted");
        }
        if desktop::is_explorer_running() && self.engine.has_wallpapers() {
            self.engine.handle(Message::DesktopLost);
        }
    }

    fn tray(&mut self, message: u32) -> bool {
        let request = match message {
            TRAY_SELECT | TRAY_KEY_SELECT => Some(Request::ShowUi),
            WM_CONTEXTMENU => self.engine.platform.tray.as_ref().and_then(Tray::menu),
            _ => None,
        };
        if let Some(request) = request {
            self.engine.handle(Message::Request(
                request,
                Box::new(|response| {
                    if let lu_core::ipc::Response::Error { message } = response {
                        log::error!("{message}");
                    }
                }),
            ));
        }
        !self.engine.wants_to_quit()
    }
}

struct WindowsPlatform {
    desktop: Option<Desktop>,
    tray: Option<Tray>,
    input: InputForwarder,
    browser_data: PathBuf,
    with_program_names: bool,
    /// Last, because the players live inside of its window.
    screensaver: Option<Screensaver>,
}

impl WindowsPlatform {
    fn desktop(&mut self) -> Result<Desktop> {
        match self.desktop {
            Some(desktop) if desktop.is_alive() => Ok(desktop),
            _ => {
                let desktop = Desktop::attach()?;
                self.desktop = Some(desktop);
                Ok(desktop)
            }
        }
    }
}

impl Platform for WindowsPlatform {
    fn monitors(&mut self) -> Vec<Monitor> {
        match &self.screensaver {
            Some(screensaver) => screensaver.monitors(),
            None => monitors::list(),
        }
    }

    fn open(&mut self, spec: PlayerSpec) -> Result<Box<dyn Player>> {
        let desktop = self.desktop()?;
        let kind = spec.wallpaper.kind;
        Ok(if kind.is_media() {
            Box::new(media::MediaPlayer::open(desktop, spec)?)
        } else if kind.is_web() {
            Box::new(web::WebPlayer::open(
                desktop,
                self.browser_data.clone(),
                spec,
            )?)
        } else {
            Box::new(program::ProgramPlayer::open(desktop, spec)?)
        })
    }

    fn set_autostart(&mut self, on: bool) -> Result<()> {
        const KEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
        let name = wide(APP_NAME);
        if on {
            let command = wide(format!(
                "{} {BACKGROUND}",
                quoted(&std::env::current_exe()?)
            ));
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    KEY,
                    pcwstr(&name),
                    REG_SZ.0,
                    Some(command.as_ptr().cast()),
                    size_of_val(&*command) as u32,
                )
            }
            .ok()?;
        } else {
            // Fails if there is no entry, which is just as good.
            let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, pcwstr(&name)) };
        }
        Ok(())
    }

    fn set_desktop_icons(&mut self, visible: bool) -> Result<()> {
        desktop::show_icons(visible)
    }

    fn show_ui(&mut self) -> Result<()> {
        // The window title is the name of the program.
        if let Ok(window) = unsafe { FindWindowW(None, w!("Lu Wallpaper")) } {
            unsafe {
                if IsIconic(window).as_bool() {
                    let _ = ShowWindowAsync(window, SW_RESTORE);
                }
                let _ = SetForegroundWindow(window);
            }
            return Ok(());
        }
        let Some(program) = sibling("lu-wallpaper-ui.exe") else {
            bail!(tr(
                "lu-wallpaper-ui.exe fehlt",
                "lu-wallpaper-ui.exe is missing"
            ));
        };
        Command::new(program).spawn()?;
        Ok(())
    }

    fn screensaver(&mut self) -> Result<()> {
        Command::new(std::env::current_exe()?)
            .arg("/s")
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()?;
        Ok(())
    }

    fn thumbnailer(&self) -> fn(&Path, &Path) -> Result<()> {
        thumbnail::create
    }

    fn update(&mut self, view: &View) {
        self.with_program_names = !view.settings.pause_apps.is_empty();
        if let Some(tray) = &mut self.tray {
            tray.set_paused(view.paused);
        }
        let mode = if view.interactive && self.screensaver.is_none() {
            view.settings.input
        } else {
            InputForward::Off
        };
        self.input.configure(mode, view.settings.input_mouse_always);
    }

    fn refresh_desktop(&mut self) {
        if self.screensaver.is_none() {
            // The windows need a moment to disappear.
            tasks::after(Duration::from_millis(100), desktop::refresh);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Mode {
        Mode::parse(&arguments.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn screen_saver_arguments() {
        assert!(matches!(parse(&["/S"]), Mode::Screensaver));
        assert!(matches!(parse(&["/p", "123"]), Mode::Preview(123)));
        assert!(matches!(parse(&["/p:123"]), Mode::Preview(123)));
        assert!(matches!(parse(&["/c:99"]), Mode::Configure));
        assert!(matches!(parse(&[]), Mode::Normal { background: false }));
        assert!(matches!(
            parse(&["--background"]),
            Mode::Normal { background: true }
        ));
    }
}
