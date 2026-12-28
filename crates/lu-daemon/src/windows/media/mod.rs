//! Player for videos, GIFs and pictures.
//!
//! Each wallpaper has one thread that sleeps until there is something to draw. While the
//! wallpaper is paused it sleeps without any timeout, so it uses no CPU time at all.

mod foundation;
mod gpu;
mod video;

use self::{
    gpu::{Gpu, Output, TextureUse, is_device_lost},
    video::Video,
};
use super::{desktop::Desktop, util::Owned};
use crate::platform::{Player, PlayerEvent, PlayerEvents, PlayerSpec, Reply};
use anyhow::{Context, Result, anyhow, bail};
use fast_image_resize::{ResizeOptions, Resizer};
use lu_core::{
    Rect, WallpaperType,
    fit::{Placement, Scaler, place},
    gifplay::GifPlayer,
    i18n::tr,
    ipc::{Amount, Response, Seek},
    library::open_image,
    pacer::FramePacer,
    playback::Playback,
    properties::{MediaOptions, Property},
};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HWND,
    Graphics::Direct3D11::{ID3D11ShaderResourceView, ID3D11Texture2D},
    Media::MediaFoundation::{
        MF_MEDIA_ENGINE_EVENT, MF_MEDIA_ENGINE_EVENT_ERROR, MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA,
    },
    System::{
        Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
        Threading::{
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW, INFINITE,
            SetEvent, SetWaitableTimer, TIMER_ALL_ACCESS, WaitForMultipleObjects,
            WaitForSingleObject,
        },
    },
    UI::WindowsAndMessaging::{
        PostMessageW, SW_HIDE, SW_SHOWNA, ShowWindow, ShowWindowAsync, WM_CLOSE,
    },
};

/// After this time without playing the decoder is closed and its memory is freed. The last frame
/// stays on the screen, so nobody notices when it continues.
const DEEP_SLEEP: Duration = Duration::from_secs(20);

pub enum Command {
    Playback(Vec<Playback>),
    Volume(u8),
    Options(MediaOptions),
    Resized(Vec<(u32, u32)>),
    Seek(Seek),
    Screenshot(PathBuf, Reply),
    Engine(MF_MEDIA_ENGINE_EVENT),
    Close,
}

/// Queues a command and wakes the thread.
#[derive(Clone)]
pub struct Sender {
    queue: mpsc::Sender<Command>,
    event: Arc<Owned>,
}

impl Sender {
    pub fn send(&self, command: Command) {
        if self.queue.send(command).is_ok() {
            let _ = unsafe { SetEvent(self.event.0) };
        }
    }
}

/// Window handles may be used from any thread.
#[derive(Copy, Clone)]
struct Window(HWND);
unsafe impl Send for Window {}

/// The part that lives on the main thread.
pub struct MediaPlayer {
    desktop: Desktop,
    windows: Vec<HWND>,
    sender: Sender,
}

impl MediaPlayer {
    pub fn open(desktop: Desktop, spec: PlayerSpec) -> Result<Self> {
        let path = PathBuf::from(&spec.wallpaper.source);
        if !path.is_file() {
            bail!(
                "{}: {}",
                tr("Datei nicht gefunden", "File not found"),
                path.display()
            );
        }
        let (queue, receiver) = mpsc::channel();
        let event = Arc::new(Owned(unsafe { CreateEventW(None, false, false, None) }?));
        let sender = Sender { queue, event };
        let mut player = Self {
            desktop,
            windows: Vec::new(),
            sender,
        };
        for surface in &spec.surfaces {
            player.windows.push(desktop.create_window(*surface)?);
        }
        let windows: Vec<Window> = player.windows.iter().map(|w| Window(*w)).collect();
        let sender = player.sender.clone();
        std::thread::Builder::new()
            .name("media".into())
            .spawn(move || {
                let events = spec.events.clone();
                let mut session = Session {
                    kind: spec.wallpaper.kind,
                    path,
                    sizes: spec.surfaces.iter().map(size_of_rect).collect(),
                    playback: vec![Playback::Playing; spec.surfaces.len()],
                    volume: spec.volume,
                    options: MediaOptions::from_properties(&spec.properties),
                    hardware_decoding: spec.hardware_decoding,
                    position: None,
                    windows,
                    receiver,
                    sender,
                    events: spec.events,
                    shown: false,
                };
                // Also needed for the thread that calls Media Foundation.
                let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                if let Err(e) = session.run() {
                    events.send(PlayerEvent::Failed(format!("{e:#}")));
                }
                for window in &session.windows {
                    // Only the thread that created a window may destroy it.
                    let _ = unsafe {
                        PostMessageW(
                            Some(window.0),
                            WM_CLOSE,
                            Default::default(),
                            Default::default(),
                        )
                    };
                }
                drop(session);
                if com.is_ok() {
                    unsafe { CoUninitialize() };
                }
            })?;
        Ok(player)
    }
}

fn size_of_rect(r: &Rect) -> (u32, u32) {
    (r.w.max(1) as u32, r.h.max(1) as u32)
}

impl Player for MediaPlayer {
    fn set_playback(&mut self, states: &[Playback]) {
        self.sender.send(Command::Playback(states.to_vec()));
    }

    fn set_volume(&mut self, volume: u8) {
        self.sender.send(Command::Volume(volume));
    }

    fn set_properties(&mut self, all: &[Property], _changed: &[&str]) {
        self.sender
            .send(Command::Options(MediaOptions::from_properties(all)));
    }

    fn move_to(&mut self, surfaces: &[Rect]) {
        for (window, surface) in self.windows.iter().zip(surfaces) {
            self.desktop.move_window(*window, *surface);
        }
        self.sender.send(Command::Resized(
            surfaces.iter().map(size_of_rect).collect(),
        ));
    }

    fn seek(&mut self, position: Seek) -> Result<()> {
        self.sender.send(Command::Seek(position));
        Ok(())
    }

    fn screenshot(&mut self, path: PathBuf, reply: Reply) {
        self.sender.send(Command::Screenshot(path, reply));
    }
}

impl Drop for MediaPlayer {
    fn drop(&mut self) {
        for window in &self.windows {
            let _ = unsafe { ShowWindow(*window, SW_HIDE) };
        }
        // The thread closes the windows once the swap chains are gone.
        self.sender.send(Command::Close);
    }
}

/// State that survives a lost graphics device.
struct Session {
    kind: WallpaperType,
    path: PathBuf,
    sizes: Vec<(u32, u32)>,
    playback: Vec<Playback>,
    volume: u8,
    options: MediaOptions,
    hardware_decoding: bool,
    /// Where to continue after the decoder was closed, in seconds.
    position: Option<f64>,
    windows: Vec<Window>,
    receiver: mpsc::Receiver<Command>,
    sender: Sender,
    events: PlayerEvents,
    shown: bool,
}

/// There is only one per wallpaper, so its size does not matter.
#[allow(clippy::large_enum_variant)]
enum Source {
    Video {
        video: Video,
        loaded: bool,
        pacer: FramePacer,
        playing: bool,
        has_frame: bool,
    },
    Gif {
        player: GifPlayer,
        picture: Picture,
        due: Instant,
        still: bool,
        has_frame: bool,
    },
    /// One texture per output, already scaled to its size.
    Still { pictures: Vec<(Picture, Placement)> },
}

struct Picture {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    size: (u32, u32),
}

impl Picture {
    fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Self> {
        let texture = gpu.texture(size, TextureUse::Picture)?;
        Ok(Self {
            view: gpu.view(&texture)?,
            texture,
            size,
        })
    }
}

struct Scratch {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    size: (u32, u32),
}

/// Everything that belongs to one graphics device.
struct Stage {
    /// Dropped before the device.
    source: Option<Source>,
    outputs: Vec<Output>,
    /// Intermediate targets of videos for the shader pass.
    scratch: Vec<Option<Scratch>>,
    gpu: Gpu,
    /// The current frame has to be drawn again on every output.
    redraw: bool,
    /// An output was left out because it was hidden.
    missed: bool,
    idle_since: Option<Instant>,
}

impl Session {
    fn run(&mut self) -> Result<()> {
        let _mf = (self.kind == WallpaperType::Video)
            .then(foundation::MediaFoundation::start)
            .transpose()?;
        let mut losses = 0;
        loop {
            let started = Instant::now();
            match self.stage() {
                Err(e) if is_device_lost(&e) && losses < 10 => {
                    // A driver update takes a while, a card that fails all the time gives up.
                    losses = if started.elapsed() > Duration::from_secs(60) {
                        1
                    } else {
                        losses + 1
                    };
                    log::warn!("graphics device lost: {e:#}");
                    std::thread::sleep(Duration::from_secs(1));
                }
                result => return result,
            }
        }
    }

    /// Runs until the wallpaper is closed or something breaks.
    fn stage(&mut self) -> Result<()> {
        let gpu = Gpu::new(self.kind == WallpaperType::Video && self.hardware_decoding)?;
        let outputs = self
            .windows
            .iter()
            .zip(&self.sizes)
            .map(|(w, size)| Output::new(&gpu, w.0, *size))
            .collect::<Result<Vec<_>>>()?;
        let mut stage = Stage {
            source: None,
            scratch: outputs.iter().map(|_| None).collect(),
            outputs,
            gpu,
            redraw: true,
            missed: false,
            idle_since: None,
        };
        let timer = Owned(unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
            // Before Windows 10 1803.
            .or_else(|_| CreateWaitableTimerExW(None, None, 0, TIMER_ALL_ACCESS.0))?
        });
        loop {
            // Collect everything first, so a burst of slider changes costs one redraw.
            loop {
                match self.receiver.try_recv() {
                    Ok(Command::Close) | Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                    Ok(command) => self.command(command, &mut stage)?,
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            let sleep = self.step(&mut stage)?;
            self.wait(&timer, sleep);
        }
    }

    fn wait(&self, timer: &Owned, sleep: Option<Duration>) {
        let event = self.sender.event.0;
        unsafe {
            match sleep {
                None => {
                    WaitForSingleObject(event, INFINITE);
                }
                Some(sleep) => {
                    // Negative = relative, in 100 ns.
                    let due = -((sleep.as_nanos() / 100).clamp(1, i64::MAX as u128) as i64);
                    if SetWaitableTimer(timer.0, &due, 0, None, None, false).is_ok() {
                        WaitForMultipleObjects(&[event, timer.0], false, INFINITE);
                    } else {
                        WaitForSingleObject(event, sleep.as_millis().clamp(1, 1000) as u32);
                    }
                }
            }
        }
    }

    fn overall(&self) -> Playback {
        self.playback
            .iter()
            .max()
            .copied()
            .unwrap_or(Playback::Hidden)
    }

    /// Volume after the mute switch.
    fn effective_volume(&self) -> u8 {
        if self.options.mute { 0 } else { self.volume }
    }

    fn command(&mut self, command: Command, stage: &mut Stage) -> Result<()> {
        match command {
            Command::Playback(states) => {
                let appeared = states
                    .iter()
                    .zip(&self.playback)
                    .any(|(new, old)| *new > Playback::Hidden && *old == Playback::Hidden);
                if appeared && std::mem::take(&mut stage.missed) {
                    stage.redraw = true;
                }
                self.playback = states;
            }
            Command::Volume(volume) => {
                self.volume = volume;
                self.volume_changed(stage);
            }
            Command::Options(options) => {
                let old = std::mem::replace(&mut self.options, options);
                stage.redraw = true;
                if let Some(Source::Video { video, .. }) = &stage.source
                    && old.speed != options.speed
                {
                    video.set_speed(options.speed);
                }
                if old.scaler != options.scaler && self.kind == WallpaperType::Picture {
                    // The picture was scaled for the old setting.
                    stage.source = None;
                }
                if old.mute != options.mute {
                    self.volume_changed(stage);
                }
            }
            Command::Resized(sizes) => {
                for (output, size) in stage.outputs.iter_mut().zip(&sizes) {
                    output.resize(&stage.gpu, *size)?;
                }
                stage.scratch.fill_with(|| None);
                if self.kind == WallpaperType::Picture {
                    stage.source = None;
                }
                self.sizes = sizes;
                stage.redraw = true;
            }
            Command::Seek(target) => self.seek(target, stage)?,
            Command::Screenshot(path, reply) => {
                // Pictures are removed from memory after a while.
                if stage.source.is_none() {
                    self.open(stage)?;
                }
                let result = self.capture(stage, &path);
                reply(match result {
                    Ok(()) => Response::Ok,
                    Err(e) => Response::error(&e),
                });
            }
            Command::Engine(event) => self.engine_event(event, stage)?,
            Command::Close => {}
        }
        Ok(())
    }

    fn volume_changed(&mut self, stage: &mut Stage) {
        let volume = self.effective_volume();
        if let Some(Source::Video { video, .. }) = &stage.source {
            if volume > 0 && !video.has_audio {
                // It was opened without the audio track, so open it again.
                self.position = Some(video.position());
                stage.source = None;
            } else {
                video.set_volume(volume);
            }
        }
    }

    fn seek(&mut self, target: Seek, stage: &mut Stage) -> Result<()> {
        match &mut stage.source {
            Some(Source::Video { video, pacer, .. }) => {
                if let Some(duration) = video.duration() {
                    let percent = target.apply(video.position() / duration * 100.0);
                    // The very end would immediately loop.
                    video.seek((duration * percent / 100.0).min(duration - 0.1).max(0.0))?;
                    pacer.reset();
                }
            }
            Some(Source::Gif { player, due, .. }) if target == Amount::To(0.0) => {
                player.rewind()?;
                *due = Instant::now();
            }
            _ => {}
        }
        Ok(())
    }

    fn engine_event(&mut self, event: MF_MEDIA_ENGINE_EVENT, stage: &mut Stage) -> Result<()> {
        let volume = self.effective_volume();
        let Some(Source::Video { video, loaded, .. }) = &mut stage.source else {
            return Ok(());
        };
        if event == MF_MEDIA_ENGINE_EVENT_ERROR {
            return Err(video.error());
        }
        if event == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA && !*loaded {
            video.loaded()?;
            *loaded = true;
            video.set_volume(volume);
            video.set_speed(self.options.speed);
            if let Some(position) = self.position.take() {
                video.seek(position)?;
            }
            log::info!(
                "video {}x{}, audio: {}",
                video.size.0,
                video.size.1,
                video.has_audio
            );
        }
        Ok(())
    }

    fn open(&mut self, stage: &mut Stage) -> Result<()> {
        let gpu = &stage.gpu;
        stage.source = Some(match self.kind {
            WallpaperType::Video => Source::Video {
                video: Video::open(
                    gpu,
                    &self.path,
                    self.effective_volume() > 0,
                    self.sender.clone(),
                )?,
                loaded: false,
                pacer: FramePacer::default(),
                playing: false,
                has_frame: false,
            },
            WallpaperType::Gif => {
                let player = GifPlayer::new(std::fs::read(&self.path)?)?;
                let picture = Picture::new(gpu, player.size())?;
                Source::Gif {
                    player,
                    picture,
                    due: Instant::now(),
                    still: false,
                    has_frame: false,
                }
            }
            _ => Source::Still {
                pictures: self.load_picture(gpu)?,
            },
        });
        stage.redraw = true;
        Ok(())
    }

    /// Scales the picture to the exact size of each output. That looks better than leaving it to
    /// the graphics card and needs less memory than the original.
    fn load_picture(&self, gpu: &Gpu) -> Result<Vec<(Picture, Placement)>> {
        let image = open_image(&self.path)?.into_rgba8();
        let source = image.dimensions();
        let view = fast_image_resize::images::ImageRef::new(
            source.0,
            source.1,
            image.as_raw(),
            fast_image_resize::PixelType::U8x4,
        )?;
        let mut resizer = Resizer::new();
        self.sizes
            .iter()
            .map(|size| {
                let p = place(source, *size, self.options.scaler);
                let (w, h) = (f64::from(source.0), f64::from(source.1));
                let (left, top) = (f64::from(p.left) * w, f64::from(p.top) * h);
                let crop = ResizeOptions::new().crop(
                    left,
                    top,
                    (f64::from(p.right) * w - left).min(w - left),
                    (f64::from(p.bottom) * h - top).min(h - top),
                );
                let target = (p.dst.w as u32, p.dst.h as u32);
                let mut scaled = fast_image_resize::images::Image::new(
                    target.0,
                    target.1,
                    fast_image_resize::PixelType::U8x4,
                );
                resizer.resize(&view, &mut scaled, &crop)?;
                let picture = Picture::new(gpu, target)?;
                gpu.upload(&picture.texture, scaled.buffer(), target);
                let placement = Placement {
                    left: 0.0,
                    top: 0.0,
                    right: 1.0,
                    bottom: 1.0,
                    ..p
                };
                Ok((picture, placement))
            })
            .collect()
    }

    /// Does whatever is due and returns how long to sleep, `None` = until the next command.
    fn step(&mut self, stage: &mut Stage) -> Result<Option<Duration>> {
        let overall = self.overall();
        let playing = overall == Playback::Playing && self.kind != WallpaperType::Picture;
        let must_draw = !self.shown || (stage.redraw && overall != Playback::Hidden);
        if !playing && !must_draw {
            return Ok(self.sleep(stage));
        }
        stage.idle_since = None;
        if stage.source.is_none() {
            self.open(stage)?;
        }
        let Some(source) = &mut stage.source else {
            return Ok(None);
        };
        let (new_frame, can_draw, sleep) = match source {
            Source::Video {
                video,
                loaded,
                pacer,
                playing: is_playing,
                has_frame,
            } => {
                if !*loaded {
                    return Ok(None);
                }
                // The first frame is needed in any case.
                let run = playing || !*has_frame;
                if run != *is_playing {
                    if run {
                        video.play()?
                    } else {
                        video.pause()?
                    }
                    *is_playing = run;
                }
                match video.tick() {
                    Some(pts) => {
                        *has_frame = true;
                        (true, true, Some(pacer.frame_shown(pts, self.options.speed)))
                    }
                    None => (false, *has_frame, run.then(|| pacer.no_frame())),
                }
            }
            Source::Gif {
                player,
                picture,
                due,
                still,
                has_frame,
            } => {
                let now = Instant::now();
                let run = (playing || !*has_frame) && !*still;
                if run && now >= *due {
                    match player.advance()? {
                        Some(delay) => {
                            stage
                                .gpu
                                .upload(&picture.texture, player.canvas(), picture.size);
                            // Catch up after a hiccup instead of rushing through all frames.
                            let next = (*due).max(now.checked_sub(delay).unwrap_or(now));
                            *due = next + delay.div_f64(self.options.speed);
                            *has_frame = true;
                            (
                                true,
                                true,
                                Some(due.saturating_duration_since(Instant::now())),
                            )
                        }
                        None => {
                            *still = true;
                            (false, *has_frame, None)
                        }
                    }
                } else {
                    (
                        false,
                        *has_frame,
                        run.then(|| due.saturating_duration_since(now)),
                    )
                }
            }
            Source::Still { .. } => (false, true, None),
        };
        // A paused video keeps its frame, so it can still be redrawn with other colours.
        if new_frame || (stage.redraw && can_draw) {
            self.draw(stage)?;
        }
        // Still something to draw, but not playing: look into `sleep` right away.
        Ok(if new_frame || playing || must_draw && stage.redraw {
            sleep
        } else {
            self.sleep(stage)
        })
    }

    /// Nothing moves. First stops the decoder, later closes it.
    fn sleep(&mut self, stage: &mut Stage) -> Option<Duration> {
        let first = stage.idle_since.is_none();
        let since = *stage.idle_since.get_or_insert_with(Instant::now);
        match &mut stage.source {
            None => return None,
            Some(Source::Video { video, playing, .. }) if *playing => {
                let _ = video.pause();
                *playing = false;
            }
            _ => {}
        }
        if first {
            stage.gpu.trim();
        }
        let left = DEEP_SLEEP.saturating_sub(since.elapsed());
        if !left.is_zero() {
            return Some(left);
        }
        if let Some(Source::Video {
            video,
            loaded: true,
            ..
        }) = &stage.source
        {
            self.position = Some(video.position());
        }
        // An animation simply starts over.
        stage.source = None;
        stage.scratch.fill_with(|| None);
        stage.gpu.trim();
        log::debug!("deep sleep");
        None
    }

    fn draw(&mut self, stage: &mut Stage) -> Result<()> {
        let everything = std::mem::take(&mut stage.redraw) || !self.shown;
        for i in 0..stage.outputs.len() {
            let state = self.playback.get(i).copied().unwrap_or(Playback::Playing);
            if self.shown && state == Playback::Hidden {
                stage.missed = true;
                continue;
            }
            // Another output is playing while this one is frozen.
            if state == Playback::Paused && !everything {
                continue;
            }
            let target = stage.outputs[i].buffer()?;
            self.paint(stage, i, &target)?;
            stage.outputs[i].present()?;
        }
        if !self.shown {
            self.shown = true;
            for window in &self.windows {
                let _ = unsafe { ShowWindowAsync(window.0, SW_SHOWNA) };
            }
            self.events.send(PlayerEvent::Ready);
        }
        Ok(())
    }

    /// Draws the current frame for output `i`.
    fn paint(&self, stage: &mut Stage, i: usize, target: &ID3D11Texture2D) -> Result<()> {
        let size = stage.outputs[i].size;
        let color = self.options.color;
        match stage.source.as_ref().context("no source")? {
            Source::Video { video, .. } => {
                let placement = place(video.size, size, self.options.scaler);
                let distorts = placement.distorts(video.size);
                if color.is_neutral() && !distorts {
                    return video.copy_frame(target, &placement);
                }
                // The media engine never changes the shape of a video, it adds black bars instead.
                // So it only copies the frame as it is and the shader does the stretching.
                let between = if distorts { video.size } else { size };
                let full = place(between, between, Scaler::Stretch);
                let (first, second) = if distorts {
                    (full, placement)
                } else {
                    (placement, full)
                };
                if stage.scratch[i].as_ref().is_none_or(|s| s.size != between) {
                    let texture = stage.gpu.texture(between, TextureUse::Target)?;
                    stage.scratch[i] = Some(Scratch {
                        view: stage.gpu.view(&texture)?,
                        texture,
                        size: between,
                    });
                }
                let scratch = stage.scratch[i].as_ref().context("scratch")?;
                video.copy_frame(&scratch.texture, &first)?;
                stage
                    .gpu
                    .draw(&scratch.view, target, &second, &color.matrix(), !distorts)
            }
            Source::Gif { picture, .. } => {
                let placement = place(picture.size, size, self.options.scaler);
                // Hard pixels, like Lively. Most animated wallpapers are pixel art.
                stage
                    .gpu
                    .draw(&picture.view, target, &placement, &color.matrix(), true)
            }
            Source::Still { pictures } => {
                let (picture, placement) = &pictures[i];
                stage
                    .gpu
                    .draw(&picture.view, target, placement, &color.matrix(), true)
            }
        }
    }

    fn capture(&self, stage: &mut Stage, path: &std::path::Path) -> Result<()> {
        if let Some(
            Source::Video {
                has_frame: false, ..
            }
            | Source::Gif {
                has_frame: false, ..
            },
        ) = stage.source
        {
            return Err(anyhow!(tr(
                "Das Wallpaper lädt noch",
                "The wallpaper is still loading"
            )));
        }
        let size = stage.outputs.first().context("no output")?.size;
        let texture = stage.gpu.texture(size, TextureUse::Target)?;
        self.paint(stage, 0, &texture)?;
        stage.gpu.save(&texture, size, path)
    }
}
