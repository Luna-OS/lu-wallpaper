//! Shows the window of another program (Unity, Godot ...) as wallpaper.
//!
//! The program runs in a job object, so everything it starts ends together with it. A worker
//! thread waits for its window and moves it behind the icons: these calls wait for the foreign
//! program and must not block the main thread.
//!
//! Suspending the process would be the most economical pause, but its window shares an input queue
//! with Explorer, so the whole desktop would freeze. Instead Windows moves it to the efficiency
//! cores with the lowest priority.

use super::{
    desktop::Desktop,
    input,
    tasks::on_main,
    util::{Owned, class_name, each_window, process_id, quoted, wide},
};
use crate::platform::{Player, PlayerEvent, PlayerEvents, PlayerSpec, Reply};
use anyhow::{Context, Result, bail};
use lu_core::{
    Rect,
    i18n::tr,
    ipc::{Response, Seek},
    playback::Playback,
    properties::Property,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WAIT_OBJECT_0, WPARAM},
        Media::Audio::{
            IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume,
            MMDeviceEnumerator, eMultimedia, eRender,
        },
        System::{
            Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_PROCESS_ID_LIST,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
                JobObjectExtendedLimitInformation, QueryInformationJobObject,
                SetInformationJobObject, TerminateJobObject,
            },
            Threading::*,
        },
        UI::WindowsAndMessaging::*,
    },
    core::{HSTRING, Interface, PWSTR, w},
};

/// Large games need a while until their window appears.
const WINDOW_TIMEOUT: Duration = Duration::from_secs(30);

/// Handles are shared by the main thread and the worker.
struct Process {
    job: Owned,
    closing: Owned,
}

impl Process {
    /// Ids of the program and everything it started.
    fn ids(&self) -> Vec<u32> {
        const MAX: usize = 256;
        #[repr(C)]
        struct List {
            header: JOBOBJECT_BASIC_PROCESS_ID_LIST,
            more: [usize; MAX],
        }
        let mut list: List = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            QueryInformationJobObject(
                Some(self.job.0),
                JobObjectBasicProcessIdList,
                (&raw mut list).cast(),
                size_of::<List>() as u32,
                None,
            )
        };
        if ok.is_err() {
            return Vec::new();
        }
        let count = (list.header.NumberOfProcessIdsInList as usize).min(MAX);
        let first = (&raw const list.header.ProcessIdList).cast::<usize>();
        (0..count)
            .map(|i| unsafe { first.add(i).read() } as u32)
            .collect()
    }

    fn is_closing(&self) -> bool {
        unsafe { WaitForSingleObject(self.closing.0, 0) == WAIT_OBJECT_0 }
    }
}

struct Attached {
    window: isize,
    bounds: Rect,
    playing: bool,
}

thread_local! {
    /// Programs whose window is already in place, by player key.
    static ATTACHED: RefCell<HashMap<u64, Attached>> = RefCell::default();
}

pub struct ProgramPlayer {
    key: u64,
    desktop: Desktop,
    process: Arc<Process>,
    bounds: Rect,
    playing: bool,
    volume: u8,
}

impl ProgramPlayer {
    pub fn open(desktop: Desktop, spec: PlayerSpec) -> Result<Self> {
        let path = PathBuf::from(&spec.wallpaper.source);
        if !path.is_file() {
            bail!(
                "{}: {}",
                tr("Datei nicht gefunden", "File not found"),
                path.display()
            );
        }
        let bounds = spec.surfaces.first().copied().context("no surface")?;
        let process = Arc::new(start(&path, &spec.wallpaper.arguments)?);
        let key = spec.events.key;
        let shared = process.clone();
        let events = spec.events;
        std::thread::Builder::new()
            .name("program".into())
            .spawn(move || {
                if let Err(e) = accompany(&shared, desktop, bounds, &events)
                    && !shared.is_closing()
                {
                    events.send(PlayerEvent::Failed(format!("{e:#}")));
                }
            })?;
        Ok(Self {
            key,
            desktop,
            process,
            bounds,
            playing: true,
            volume: spec.volume,
        })
    }

    fn update(&self) {
        ATTACHED.with_borrow_mut(|all| {
            let Some(attached) = all.get_mut(&self.key) else {
                return;
            };
            attached.playing = self.playing;
            attached.bounds = self.bounds;
            attached.apply_input(self.key);
        });
    }

    /// Runs on its own thread, the audio service may take a moment.
    fn apply_volume(&self, delay: Duration) {
        set_volume(
            self.process.clone(),
            if self.playing { self.volume } else { 0 },
            delay,
        );
    }
}

impl Attached {
    fn apply_input(&self, key: u64) {
        let hwnd = HWND(self.window as *mut _);
        input::set_target(
            key,
            self.playing.then_some(input::Target {
                hwnd,
                bounds: self.bounds,
            }),
        );
    }
}

fn start(path: &Path, arguments: &str) -> Result<Process> {
    let job = Owned(unsafe { CreateJobObjectW(None, None) }?);
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
    let folder = path.parent().unwrap_or(path);
    let mut command = wide(format!("{} {arguments}", quoted(path)).trim_end());
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESHOWWINDOW,
        wShowWindow: SW_SHOWNOACTIVATE.0 as u16,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )?;
        CreateProcessW(
            &HSTRING::from(path),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false,
            // Nothing may run before the program belongs to the job.
            CREATE_SUSPENDED,
            None,
            &HSTRING::from(folder),
            &startup,
            &mut info,
        )
        .with_context(|| path.display().to_string())?;
        let (main, thread) = (Owned(info.hProcess), Owned(info.hThread));
        if let Err(e) = AssignProcessToJobObject(job.0, main.0) {
            let _ = TerminateProcess(main.0, 1);
            return Err(e).context("job object");
        }
        ResumeThread(thread.0);
        Ok(Process {
            job,
            closing: Owned(CreateEventW(None, true, false, None)?),
        })
    }
}

/// Worker: waits for the window, puts it in place and then watches the program.
fn accompany(
    process: &Arc<Process>,
    desktop: Desktop,
    bounds: Rect,
    events: &PlayerEvents,
) -> Result<()> {
    let ended = || tr("Das Programm wurde beendet", "The program has ended");
    let started = Instant::now();
    let window = loop {
        if process.is_closing() {
            return Ok(());
        }
        let ids = process.ids();
        if ids.is_empty() {
            bail!(ended());
        }
        if let Some(window) = find_window(&ids) {
            break window;
        }
        if started.elapsed() > WINDOW_TIMEOUT {
            bail!(tr(
                "Das Programm hat kein Fenster geöffnet",
                "The program did not open a window"
            ));
        }
        unsafe { WaitForSingleObject(process.closing.0, 50) };
    };
    // Engines often change their window once more right after creating it.
    unsafe { WaitForSingleObject(process.closing.0, 250) };
    if process.is_closing() {
        return Ok(());
    }
    desktop.adopt(window, bounds)?;
    log::info!("adopted window of class {}", class_name(window));
    let owner = Owned(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, process_id(window)) }?);
    let (handle, key, ready) = (window.0 as isize, events.key, events.clone());
    let shared = process.clone();
    on_main(move || {
        if shared.is_closing() {
            return;
        }
        let attached = Attached {
            window: handle,
            bounds,
            playing: true,
        };
        attached.apply_input(key);
        ATTACHED.with_borrow_mut(|all| all.insert(key, attached));
        ready.send(PlayerEvent::Ready);
    });
    unsafe { WaitForMultipleObjects(&[process.closing.0, owner.0], false, INFINITE) };
    if process.is_closing() {
        Ok(())
    } else {
        bail!(ended())
    }
}

fn find_window(ids: &[u32]) -> Option<HWND> {
    let mut found = None;
    each_window(|hwnd| {
        if !ids.contains(&process_id(hwnd)) || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return true;
        }
        match class_name(hwnd).as_str() {
            "ConsoleWindowClass" | "IME" => return true,
            "#32770" => {
                // Old Unity versions ask for resolution and quality first.
                if let Ok(play) =
                    unsafe { FindWindowExW(Some(hwnd), None, w!("Button"), w!("Play!")) }
                {
                    let _ = unsafe { PostMessageW(Some(play), BM_CLICK, WPARAM(0), LPARAM(0)) };
                }
                return true;
            }
            _ => {}
        }
        let mut area = Default::default();
        let sized = unsafe { GetClientRect(hwnd, &mut area) }.is_ok()
            && area.right >= 64
            && area.bottom >= 64;
        if sized {
            found = Some(hwnd);
        }
        !sized
    });
    found
}

/// Efficiency mode for a covered program, normal speed for a visible one.
fn set_efficiency(process: &Process, slow: bool) {
    for id in process.ids() {
        unsafe {
            let Ok(handle) = OpenProcess(PROCESS_SET_INFORMATION, false, id).map(Owned) else {
                continue;
            };
            let state = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                StateMask: if slow {
                    PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                } else {
                    0
                },
            };
            let _ = SetProcessInformation(
                handle.0,
                ProcessPowerThrottling,
                (&raw const state).cast(),
                size_of_val(&state) as u32,
            );
            let class = if slow {
                IDLE_PRIORITY_CLASS
            } else {
                NORMAL_PRIORITY_CLASS
            };
            let _ = SetPriorityClass(handle.0, class);
        }
    }
}

fn set_volume(process: Arc<Process>, volume: u8, delay: Duration) {
    let result = std::thread::Builder::new()
        .name("volume".into())
        .spawn(move || {
            if unsafe { WaitForSingleObject(process.closing.0, delay.as_millis() as u32) }
                == WAIT_OBJECT_0
            {
                return;
            }
            if let Err(e) = apply_volume(&process.ids(), volume) {
                log::debug!("volume: {e:#}");
            }
        });
    if let Err(e) = result {
        log::warn!("volume: {e}");
    }
}

/// Sets the volume like the volume mixer of Windows does.
fn apply_volume(ids: &[u32], volume: u8) -> Result<()> {
    unsafe {
        // The thread ends right after this, and COM with it.
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        for i in 0..sessions.GetCount()? {
            let session: IAudioSessionControl2 = sessions.GetSession(i)?.cast()?;
            if ids.contains(&session.GetProcessId()?) {
                let control: ISimpleAudioVolume = session.cast()?;
                control.SetMasterVolume(f32::from(volume) / 100.0, std::ptr::null())?;
                control.SetMute(volume == 0, std::ptr::null())?;
            }
        }
    }
    Ok(())
}

impl Player for ProgramPlayer {
    fn set_playback(&mut self, states: &[Playback]) {
        let playing = states.contains(&Playback::Playing);
        if playing != self.playing {
            self.playing = playing;
            set_efficiency(&self.process, !playing);
            self.apply_volume(Duration::ZERO);
            self.update();
        }
    }

    fn set_volume(&mut self, volume: u8) {
        self.volume = volume;
        self.apply_volume(Duration::ZERO);
        // The program may open its audio device later.
        self.apply_volume(Duration::from_secs(5));
    }

    fn set_properties(&mut self, _: &[Property], _: &[&str]) {}

    fn move_to(&mut self, surfaces: &[Rect]) {
        let Some(bounds) = surfaces.first().copied() else {
            return;
        };
        self.bounds = bounds;
        self.update();
        let window = ATTACHED.with_borrow(|all| all.get(&self.key).map(|a| a.window));
        if let Some(window) = window {
            self.desktop.move_window(HWND(window as *mut _), bounds);
        }
    }

    fn seek(&mut self, _: Seek) -> Result<()> {
        bail!(tr("Das geht nur bei Videos", "This only works for videos"))
    }

    fn screenshot(&mut self, _: PathBuf, reply: Reply) {
        reply(Response::Error {
            message: tr(
                "Von Programmen kann kein Bild aufgenommen werden",
                "Programs cannot be captured",
            )
            .into(),
        });
    }
}

impl Drop for ProgramPlayer {
    fn drop(&mut self) {
        input::set_target(self.key, None);
        ATTACHED.with_borrow_mut(|all| all.remove(&self.key));
        unsafe {
            let _ = SetEvent(self.process.closing.0);
            let _ = TerminateJobObject(self.process.job.0, 0);
        }
    }
}
