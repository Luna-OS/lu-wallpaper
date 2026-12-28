//! Player for web wallpapers based on WebView2.
//!
//! All pages share one browser process. WebView2 belongs to the thread that created it, so
//! everything here runs on the main thread. Nothing waits: the browser answers through callbacks.
//!
//! A page has three levels: playing, frozen (visible, but animations and media stand still) and
//! suspended (invisible, the browser puts the whole renderer to sleep).

use super::{
    desktop::{Content, Desktop},
    feeds::{self, Needs},
    input,
    tasks::{after, on_main},
    util::{pcwstr, wide},
};
use crate::{
    engine::Message,
    platform::{Player, PlayerEvent, PlayerEvents, PlayerSpec, Reply},
};
use anyhow::{Context, Result, bail};
use lu_core::{
    Rect, Wallpaper,
    i18n::tr,
    ipc::{Response, Seek},
    library::{GENERATED_THUMBNAIL, image_thumbnail},
    model::WebFeatures,
    playback::Playback,
    properties::Property,
    url,
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    Win32::{
        Foundation::{E_POINTER, HWND, RECT},
        Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromRect},
        System::Com::{STGM_CREATE, STGM_WRITE},
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Shell::{SHCreateStreamOnFileEx, ShellExecuteW},
            WindowsAndMessaging::{
                DestroyWindow, FindWindowExW, SW_HIDE, SW_SHOWNA, SW_SHOWNORMAL, ShowWindow,
            },
        },
    },
    core::{BOOL, HRESULT, HSTRING, Interface, PCWSTR, PWSTR, w},
};

const BOOTSTRAP: &str = include_str!("bootstrap.js");
const BROWSER_ARGUMENTS: &str =
    "--autoplay-policy=no-user-gesture-required --disable-features=HardwareMediaKeyHandling";
/// `ERROR_FILE_NOT_FOUND`: there is no WebView2 runtime.
const NOT_INSTALLED: HRESULT = HRESULT(0x8007_0002_u32 as i32);
/// Attempts to open a page while there is no network, e.g. right after login.
const MAX_ATTEMPTS: u32 = 12;
/// The browser may crash this often within [`CRASH_WINDOW`].
const MAX_CRASHES: usize = 3;
const CRASH_WINDOW: Duration = Duration::from_secs(120);

thread_local! {
    static HUB: Hub = Hub::default();
}

#[derive(Default)]
struct Hub {
    environment: RefCell<Environment>,
    /// Song for pages that start later. Songs are only announced when they change.
    track: RefCell<Option<String>>,
    pages: RefCell<Vec<Weak<Page>>>,
}

#[derive(Default)]
enum Environment {
    #[default]
    Missing,
    /// Pages wait for it.
    Starting(Vec<Weak<Page>>),
    Ready(ICoreWebView2Environment),
}

struct Page {
    key: u64,
    desktop: Desktop,
    host: HWND,
    wallpaper: Wallpaper,
    features: WebFeatures,
    browser_data: PathBuf,
    events: PlayerEvents,
    state: RefCell<State>,
}

struct State {
    bounds: Rect,
    volume: u8,
    playback: Playback,
    properties: Vec<Property>,
    view: Option<View>,
    /// The page has finished loading and received its properties.
    loaded: bool,
    /// The host window is visible.
    shown: bool,
    attempts: u32,
    crashes: Vec<Instant>,
    closed: bool,
}

#[derive(Clone)]
struct View {
    controller: ICoreWebView2Controller,
    core: ICoreWebView2,
}

impl View {
    /// Sends `[kind, data]` to the bootstrap script.
    fn send(&self, kind: &str, data: &Value) {
        self.send_raw(&json!([kind, data]).to_string());
    }

    fn send_raw(&self, message: &str) {
        let _ = unsafe { self.core.PostWebMessageAsJson(&HSTRING::from(message)) };
    }
}

pub struct WebPlayer(Rc<Page>);

impl WebPlayer {
    pub fn open(desktop: Desktop, browser_data: PathBuf, spec: PlayerSpec) -> Result<Self> {
        let wallpaper = spec.wallpaper;
        if !wallpaper.kind.is_online() && !Path::new(&wallpaper.source).is_file() {
            bail!(
                "{}: {}",
                tr("Datei nicht gefunden", "File not found"),
                wallpaper.source
            );
        }
        let bounds = spec.surfaces.first().copied().context("no surface")?;
        let page = Rc::new(Page {
            key: spec.events.key,
            desktop,
            host: desktop.create_window(bounds, Content::Children)?,
            features: WebFeatures::of(&wallpaper),
            wallpaper,
            browser_data,
            events: spec.events,
            state: RefCell::new(State {
                bounds,
                volume: spec.volume,
                playback: Playback::Playing,
                properties: spec.properties,
                view: None,
                loaded: false,
                shown: false,
                attempts: 0,
                crashes: Vec::new(),
                closed: false,
            }),
        });
        HUB.with(|hub| hub.pages.borrow_mut().push(Rc::downgrade(&page)));
        page.start();
        Ok(Self(page))
    }
}

/// Sends live data to every page that wants it and is playing.
pub fn deliver(kind: &str, data: &Value, wants: fn(&WebFeatures) -> bool) {
    let message = json!([kind, data]).to_string();
    if kind == "track" {
        HUB.with(|hub| hub.track.replace(Some(message.clone())));
    }
    for page in pages() {
        if wants(&page.features)
            && let Some(view) = page.live_view()
        {
            view.send_raw(&message);
        }
    }
}

fn pages() -> Vec<Rc<Page>> {
    HUB.with(|hub| {
        let mut pages = hub.pages.borrow_mut();
        pages.retain(|p| p.strong_count() > 0);
        pages.iter().filter_map(Weak::upgrade).collect()
    })
}

/// Audio analysis and other sources only run while somebody listens.
fn update_feeds() {
    let mut needs = Needs::default();
    for page in pages() {
        if page.live_view().is_some() {
            needs.audio |= page.features.audio;
            needs.system |= page.features.system_information;
            needs.track |= page.features.now_playing;
        }
    }
    feeds::set_needs(needs);
}

fn read_string(read: impl FnOnce(*mut PWSTR) -> windows::core::Result<()>) -> String {
    let mut text = PWSTR::null();
    match read(&mut text) {
        Ok(()) => CoTaskMemPWSTR::from(text).to_string(),
        Err(_) => String::new(),
    }
}

impl Page {
    fn state<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut self.state.borrow_mut())
    }

    fn view(&self) -> Option<View> {
        self.state.borrow().view.clone()
    }

    fn live_view(&self) -> Option<View> {
        let state = self.state.borrow();
        (state.loaded && state.playback == Playback::Playing).then(|| state.view.clone())?
    }

    fn fail(&self, message: impl std::fmt::Display) {
        if !self.state.borrow().closed {
            self.events.send(PlayerEvent::Failed(message.to_string()));
        }
    }

    // ---- Start -------------------------------------------------------------------------------

    fn start(self: &Rc<Self>) {
        let environment = HUB.with(|hub| {
            let mut environment = hub.environment.borrow_mut();
            match &mut *environment {
                Environment::Ready(environment) => return Some(environment.clone()),
                Environment::Starting(waiting) => waiting.push(Rc::downgrade(self)),
                Environment::Missing => {
                    *environment = Environment::Starting(vec![Rc::downgrade(self)]);
                    drop(environment);
                    start_environment(&self.browser_data);
                }
            }
            None
        });
        if let Some(environment) = environment
            && let Err(e) = self.create_controller(&environment)
        {
            self.fail(format!("WebView2: {e}"));
        }
    }

    fn create_controller(
        self: &Rc<Self>,
        environment: &ICoreWebView2Environment,
    ) -> windows::core::Result<()> {
        let page = Rc::downgrade(self);
        let env = environment.clone();
        let created = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                let controller = result.and_then(|()| controller.ok_or(E_POINTER.into()));
                let Some(page) = page.upgrade().filter(|p| !p.state.borrow().closed) else {
                    if let Ok(controller) = controller {
                        let _ = unsafe { controller.Close() };
                    }
                    return Ok(());
                };
                if let Err(e) = controller.and_then(|c| page.set_up(&env, c)) {
                    page.fail(format!("WebView2: {e}"));
                }
                Ok(())
            },
        ));
        unsafe { environment.CreateCoreWebView2Controller(self.host, &created) }
    }

    fn set_up(
        self: &Rc<Self>,
        environment: &ICoreWebView2Environment,
        controller: ICoreWebView2Controller,
    ) -> windows::core::Result<()> {
        unsafe {
            let core = controller.CoreWebView2()?;
            self.state(|s| {
                s.view = Some(View {
                    controller: controller.clone(),
                    core: core.clone(),
                });
                s.loaded = false;
            });
            self.fit(&controller);
            // White would flash before the page has painted.
            if let Ok(c) = controller.cast::<ICoreWebView2Controller2>() {
                c.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                    A: 255,
                    R: 0,
                    G: 0,
                    B: 0,
                })?;
            }
            let settings = core.Settings()?;
            settings.SetAreDefaultContextMenusEnabled(false)?;
            settings.SetAreDevToolsEnabled(false)?;
            settings.SetIsZoomControlEnabled(false)?;
            settings.SetIsStatusBarEnabled(false)?;
            // alert() would open a window in front of everything.
            settings.SetAreDefaultScriptDialogsEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            if let Ok(s) = settings.cast::<ICoreWebView2Settings3>() {
                s.SetAreBrowserAcceleratorKeysEnabled(false)?;
            }
            self.listen(&core)?;
            core.AddScriptToExecuteOnDocumentCreated(
                &HSTRING::from(BOOTSTRAP),
                &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| {
                    Ok(())
                })),
            )?;
            self.apply_sound();
            self.navigate(environment, &core)
        }
    }

    fn listen(self: &Rc<Self>, core: &ICoreWebView2) -> windows::core::Result<()> {
        let token = &mut 0i64;
        unsafe {
            let page = Rc::downgrade(self);
            core.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                    if let (Some(page), Some(args)) = (page.upgrade(), args) {
                        let mut success = BOOL::default();
                        args.IsSuccess(&mut success)?;
                        let mut status = COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN;
                        args.WebErrorStatus(&mut status)?;
                        page.navigated(success.as_bool(), status);
                    }
                    Ok(())
                })),
                token,
            )?;
            let page = Rc::downgrade(self);
            core.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    if let (Some(page), Some(args)) = (page.upgrade(), args) {
                        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                        args.ProcessFailedKind(&mut kind)?;
                        page.crashed(kind);
                    }
                    Ok(())
                })),
                token,
            )?;
            // Camera, microphone, location, notifications ...
            core.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                    args.map_or(Ok(()), |a| a.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY))
                })),
                token,
            )?;
            core.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(|_, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetHandled(true)?;
                    let mut clicked = BOOL::default();
                    args.IsUserInitiated(&mut clicked)?;
                    let address = read_string(|p| args.Uri(p));
                    if clicked.as_bool()
                        && ["https://", "http://"]
                            .iter()
                            .any(|s| address.starts_with(s))
                    {
                        // Not from within the callback, the shell runs its own message loop.
                        on_main(move || open_in_browser(&address));
                    }
                    Ok(())
                })),
                token,
            )?;
            if let Ok(core) = core.cast::<ICoreWebView2_4>() {
                core.add_DownloadStarting(
                    &DownloadStartingEventHandler::create(Box::new(|_, args| {
                        args.map_or(Ok(()), |a| a.SetCancel(true))
                    })),
                    token,
                )?;
            }
            if let Ok(core) = core.cast::<ICoreWebView2_18>() {
                core.add_LaunchingExternalUriScheme(
                    &LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                        args.map_or(Ok(()), |a| a.SetCancel(true))
                    })),
                    token,
                )?;
            }
        }
        Ok(())
    }

    fn navigate(
        &self,
        environment: &ICoreWebView2Environment,
        core: &ICoreWebView2,
    ) -> windows::core::Result<()> {
        let source = &self.wallpaper.source;
        if self.wallpaper.kind.is_online() {
            let address = HSTRING::from(url::wallpaper_address(source));
            // The embedded YouTube player refuses to start without a referrer.
            if matches!(url::classify(source), url::WebContent::YouTube(_))
                && let Ok(environment) = environment.cast::<ICoreWebView2Environment2>()
                && let Ok(core) = core.cast::<ICoreWebView2_2>()
            {
                return unsafe {
                    let request = environment.CreateWebResourceRequest(
                        &address,
                        w!("GET"),
                        None,
                        w!("Referer: https://localhost/"),
                    )?;
                    core.NavigateWithWebResourceRequest(&request)
                };
            }
            return unsafe { core.Navigate(&address) };
        }
        // Pages may use everything in their own folder and nothing else on the disk.
        let file = Path::new(source);
        let folder = if file.starts_with(&self.wallpaper.folder) {
            &self.wallpaper.folder
        } else {
            file.parent().unwrap_or(file)
        };
        let host = host_name(&self.wallpaper.id);
        let relative = file.strip_prefix(folder).unwrap_or(file);
        unsafe {
            core.cast::<ICoreWebView2_3>()?
                .SetVirtualHostNameToFolderMapping(
                    &HSTRING::from(&host),
                    &HSTRING::from(folder),
                    COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY_CORS,
                )?;
            core.Navigate(&HSTRING::from(format!(
                "https://{host}/{}",
                encode_path(relative)
            )))
        }
    }

    fn navigated(self: &Rc<Self>, success: bool, status: COREWEBVIEW2_WEB_ERROR_STATUS) {
        log::debug!(
            "{}: navigated, success {success}, status {status:?}",
            self.wallpaper.id
        );
        if !success {
            match status {
                // Another navigation took over.
                COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED => return,
                COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED
                | COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED
                | COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT
                | COREWEBVIEW2_WEB_ERROR_STATUS_SERVER_UNREACHABLE
                | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED
                | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET
                | COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT
                    if self.wallpaper.kind.is_online() =>
                {
                    return self.try_again();
                }
                // Error pages such as 404 are shown like in every browser.
                _ => {}
            }
        }
        let first = self.state(|s| {
            s.attempts = 0;
            s.loaded = true;
            !std::mem::replace(&mut s.shown, true)
        });
        self.send_properties(None);
        if first {
            let _ = unsafe { ShowWindow(self.host, SW_SHOWNA) };
            self.events.send(PlayerEvent::Ready);
        }
        self.apply_playback();
        let _ = self
            .wallpaper
            .thumbnail
            .is_none()
            .then(|| self.schedule_thumbnail());
    }

    fn try_again(self: &Rc<Self>) {
        let attempts = self.state(|s| {
            s.attempts += 1;
            s.attempts
        });
        if attempts > MAX_ATTEMPTS {
            return self.fail(tr(
                "Keine Verbindung zum Server",
                "The server is not reachable",
            ));
        }
        let page = Rc::downgrade(self);
        after(
            Duration::from_secs((u64::from(attempts) * 5).min(60)),
            move || {
                if let Some(view) = page.upgrade().and_then(|p| p.view()) {
                    let _ = unsafe { view.core.Reload() };
                }
            },
        );
    }

    fn crashed(self: &Rc<Self>, kind: COREWEBVIEW2_PROCESS_FAILED_KIND) {
        log::warn!(
            "{}: browser process failed, kind {}",
            self.wallpaper.id,
            kind.0
        );
        let browser = kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED;
        // Helper processes are restarted by the browser itself.
        if !browser && kind != COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
            return;
        }
        let crashes = self.state(|s| {
            s.loaded = false;
            s.crashes.retain(|c| c.elapsed() < CRASH_WINDOW);
            s.crashes.push(Instant::now());
            s.crashes.len()
        });
        input::set_target(self.key, None);
        update_feeds();
        if browser {
            HUB.with(|hub| {
                let mut environment = hub.environment.borrow_mut();
                if matches!(*environment, Environment::Ready(_)) {
                    *environment = Environment::Missing;
                }
            });
        }
        if crashes > MAX_CRASHES {
            return self.fail(tr(
                "Die Seite stürzt immer wieder ab",
                "The page keeps crashing",
            ));
        }
        let page = Rc::downgrade(self);
        after(Duration::from_millis(500), move || {
            let Some(page) = page.upgrade().filter(|p| !p.state.borrow().closed) else {
                return;
            };
            if browser {
                let old = page.state(|s| s.view.take());
                if let Some(old) = old {
                    let _ = unsafe { old.controller.Close() };
                }
                page.start();
            } else if let Some(view) = page.view() {
                let _ = unsafe { view.core.Reload() };
            }
        });
    }

    // ---- Changes -----------------------------------------------------------------------------

    /// Adjusts the browser to the size and scaling of the monitor.
    fn fit(&self, controller: &ICoreWebView2Controller) {
        let bounds = self.state.borrow().bounds;
        let area = RECT {
            left: 0,
            top: 0,
            right: bounds.w,
            bottom: bounds.h,
        };
        unsafe {
            if let Ok(c) = controller.cast::<ICoreWebView2Controller3>() {
                // The host window is a child of Explorer, so the browser cannot find out itself.
                let on_screen = RECT {
                    left: bounds.x,
                    top: bounds.y,
                    right: bounds.x + bounds.w,
                    bottom: bounds.y + bounds.h,
                };
                let monitor = MonitorFromRect(&on_screen, MONITOR_DEFAULTTONEAREST);
                let (mut dpi, mut unused) = (96, 0);
                let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused);
                let _ = c.SetShouldDetectMonitorScaleChanges(false);
                let _ = c.SetRasterizationScale(f64::from(dpi) / 96.0);
            }
            let _ = controller.SetBounds(area);
        }
    }

    fn send_properties(&self, changed: Option<&[&str]>) {
        let state = self.state.borrow();
        let Some(view) = state.view.as_ref().filter(|_| state.loaded) else {
            return;
        };
        for p in &state.properties {
            // Buttons have no value and only fire when they are pressed.
            let wanted = match changed {
                Some(changed) => changed.contains(&p.name.as_str()),
                None => p.control.value().is_some(),
            };
            if wanted && let Some(value) = p.control.script_value() {
                view.send("property", &json!([p.name, value]));
            }
        }
    }

    fn apply_sound(&self) {
        let state = self.state.borrow();
        let Some(view) = &state.view else { return };
        let muted = state.volume == 0 || state.playback != Playback::Playing;
        if let Ok(core) = view.core.cast::<ICoreWebView2_8>() {
            let _ = unsafe { core.SetIsMuted(muted) };
        }
        if state.volume > 0 {
            view.send("volume", &json!(f64::from(state.volume) / 100.0));
        }
    }

    fn apply_playback(self: &Rc<Self>) {
        self.apply_sound();
        update_feeds();
        let (view, playback, loaded, bounds) = {
            let s = self.state.borrow();
            (s.view.clone(), s.playback, s.loaded, s.bounds)
        };
        let Some(view) = view.filter(|_| loaded) else {
            return;
        };
        let playing = playback == Playback::Playing;
        let visible = playback != Playback::Hidden;
        if visible {
            // Also wakes a suspended page.
            let _ = unsafe { view.controller.SetIsVisible(true) };
            set_memory_target(&view.core, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
        }
        view.send("freeze", &json!(!playing));
        if self.features.pause_event {
            view.send(
                "playback",
                &json!(json!({ "IsPaused": !playing }).to_string()),
            );
        }
        if playing
            && self.features.now_playing
            && let Some(track) = HUB.with(|hub| hub.track.borrow().clone())
        {
            view.send_raw(&track);
        }
        if !visible {
            let _ = unsafe { view.controller.SetIsVisible(false) };
            set_memory_target(&view.core, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
            if let Ok(core) = view.core.cast::<ICoreWebView2_3>() {
                let handler = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
                let _ = unsafe { core.TrySuspend(&handler) };
            }
        }
        let target = playing.then(|| browser_input_window(self.host)).flatten();
        input::set_target(self.key, target.map(|hwnd| input::Target { hwnd, bounds }));
    }

    // ---- Pictures ----------------------------------------------------------------------------

    fn capture(&self, path: &Path, done: impl FnOnce(Result<()>) + 'static) {
        let state = self.state.borrow();
        let Some(view) = state.view.as_ref().filter(|_| state.loaded) else {
            return done(Err(anyhow::anyhow!(tr(
                "Die Seite lädt noch",
                "The page is still loading"
            ))));
        };
        if state.playback == Playback::Hidden {
            return done(Err(anyhow::anyhow!(tr(
                "Das Wallpaper ist gerade verdeckt und schläft",
                "The wallpaper is covered and asleep"
            ))));
        }
        let jpeg = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"));
        let format = if jpeg {
            COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG
        } else {
            COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG
        };
        let done = Rc::new(RefCell::new(Some(done)));
        let finish = {
            let done = done.clone();
            move |result: Result<()>| {
                if let Some(done) = done.borrow_mut().take() {
                    done(result);
                }
            }
        };
        let started = unsafe {
            SHCreateStreamOnFileEx(
                &HSTRING::from(path),
                (STGM_CREATE | STGM_WRITE).0,
                0,
                true,
                None,
            )
            .and_then(|stream| {
                let keep = stream.clone();
                let finish = finish.clone();
                let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
                    // Closes the file before anybody reads it.
                    drop(keep);
                    finish(result.map_err(Into::into));
                    Ok(())
                }));
                view.core.CapturePreview(format, &stream, &handler)
            })
        };
        if let Err(e) = started {
            finish(Err(e.into()));
        }
    }

    /// Takes a preview for the library a few seconds after the first start.
    fn schedule_thumbnail(self: &Rc<Self>) {
        if self.wallpaper.read_only {
            return;
        }
        let page = Rc::downgrade(self);
        after(Duration::from_secs(4), move || {
            let Some(page) = page.upgrade() else { return };
            let target = page.wallpaper.folder.join(GENERATED_THUMBNAIL);
            if target.exists() || page.state.borrow().closed {
                return;
            }
            let large = page.wallpaper.folder.join("lu-thumbnail.tmp.png");
            let (mailbox, id) = (page.events.mailbox.clone(), page.wallpaper.id.clone());
            page.capture(&large.clone(), move |result| {
                std::thread::spawn(move || {
                    let result = result.and_then(|()| image_thumbnail(&large, &target));
                    let _ = std::fs::remove_file(&large);
                    match result {
                        // Makes the engine look at the library again.
                        Ok(()) => mailbox.send(Message::Imported(Ok(id), Box::new(|_| ()))),
                        Err(e) => log::debug!("thumbnail: {e:#}"),
                    }
                });
            });
        });
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        if let Some(view) = self.state.get_mut().view.take() {
            let _ = unsafe { view.controller.Close() };
        }
        let _ = unsafe { DestroyWindow(self.host) };
    }
}

impl Player for WebPlayer {
    fn set_playback(&mut self, states: &[Playback]) {
        let playback = states.iter().max().copied().unwrap_or(Playback::Playing);
        self.0.state(|s| s.playback = playback);
        self.0.apply_playback();
    }

    fn set_volume(&mut self, volume: u8) {
        self.0.state(|s| s.volume = volume);
        self.0.apply_sound();
    }

    fn set_properties(&mut self, all: &[Property], changed: &[&str]) {
        self.0.state(|s| s.properties = all.to_vec());
        self.0.send_properties(Some(changed));
    }

    fn move_to(&mut self, surfaces: &[Rect]) {
        let Some(bounds) = surfaces.first().copied() else {
            return;
        };
        self.0.state(|s| s.bounds = bounds);
        self.0.desktop.move_window(self.0.host, bounds);
        if let Some(view) = self.0.view() {
            self.0.fit(&view.controller);
        }
        self.0.apply_playback();
    }

    fn seek(&mut self, _: Seek) -> Result<()> {
        bail!(tr("Das geht nur bei Videos", "This only works for videos"))
    }

    fn screenshot(&mut self, path: PathBuf, reply: Reply) {
        self.0
            .capture(&path, |result| reply(Response::from(result)));
    }
}

impl Drop for WebPlayer {
    fn drop(&mut self) {
        self.0.state(|s| {
            s.closed = true;
            s.loaded = false;
        });
        let _ = unsafe { ShowWindow(self.0.host, SW_HIDE) };
        input::set_target(self.0.key, None);
        update_feeds();
    }
}

fn start_environment(browser_data: &Path) {
    let options = CoreWebView2EnvironmentOptions::default();
    unsafe { options.set_additional_browser_arguments(BROWSER_ARGUMENTS.into()) };
    let options: ICoreWebView2EnvironmentOptions = options.into();
    let ready =
        CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(|result, environment| {
            environment_ready(result.and_then(|()| environment.ok_or(E_POINTER.into())));
            Ok(())
        }));
    let started = unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            &HSTRING::from(browser_data),
            &options,
            &ready,
        )
    };
    if let Err(e) = started {
        // Not right away, the caller has not finished yet.
        after(Duration::ZERO, || environment_ready(Err(e)));
    }
}

fn environment_ready(result: windows::core::Result<ICoreWebView2Environment>) {
    let new = match &result {
        Ok(environment) => Environment::Ready(environment.clone()),
        Err(_) => Environment::Missing,
    };
    let old = HUB.with(|hub| hub.environment.replace(new));
    let Environment::Starting(waiting) = old else {
        return;
    };
    for page in waiting.iter().filter_map(Weak::upgrade) {
        match &result {
            Ok(_) => page.start(),
            Err(e) if e.code() == NOT_INSTALLED => page.fail(tr(
                "Für Web-Wallpaper fehlt die WebView2-Laufzeit von Microsoft: https://go.microsoft.com/fwlink/p/?LinkId=2124703",
                "Web wallpapers need the WebView2 runtime by Microsoft: https://go.microsoft.com/fwlink/p/?LinkId=2124703",
            )),
            Err(e) => page.fail(format!("WebView2: {e}")),
        }
    }
}

fn set_memory_target(core: &ICoreWebView2, level: COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL) {
    if let Ok(core) = core.cast::<ICoreWebView2_19>() {
        let _ = unsafe { core.SetMemoryUsageTargetLevel(level) };
    }
}

/// The window of the browser that handles mouse and keyboard.
fn browser_input_window(host: HWND) -> Option<HWND> {
    unsafe {
        let outer = FindWindowExW(Some(host), None, w!("Chrome_WidgetWin_0"), None).ok()?;
        FindWindowExW(Some(outer), None, w!("Chrome_WidgetWin_1"), None).ok()
    }
}

fn open_in_browser(address: &str) {
    let address = wide(address);
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            pcwstr(&address),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

/// Every wallpaper gets its own origin, so they cannot read each other's storage.
fn host_name(id: &str) -> String {
    format!("w{:016x}.localhost", crate::engine::stable_hash(id))
}

fn encode_path(path: &Path) -> String {
    let mut out = String::new();
    for (i, part) in path.iter().enumerate() {
        if i > 0 {
            out.push('/');
        }
        for byte in part.to_string_lossy().bytes() {
            if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
                out.push(byte as char);
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_become_addresses() {
        assert_eq!(
            encode_path(Path::new(r"a b\ü#.html")),
            "a%20b/%C3%BC%23.html"
        );
    }
}
