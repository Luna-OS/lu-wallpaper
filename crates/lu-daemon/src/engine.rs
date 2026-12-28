//! The heart of the background process: knows what should be shown and makes it so.
//!
//! All methods run on one thread and never block. Everything slow (imports, decoding, disk)
//! happens elsewhere and comes back as a [`Message`].

use crate::{
    platform::{Mailbox, Platform, Player, PlayerEvent, PlayerEvents, PlayerSpec, Reply, View},
    saver::Saver,
};
use anyhow::{Context, Result, anyhow, bail};
use lu_core::{
    Monitor, Rect, Settings, VERSION, Wallpaper,
    geometry::bounding_box,
    i18n::{self, tr},
    ipc::{Active, Request, Response, State, Target},
    json,
    library::{self, ImportError, Library},
    paths::Paths,
    playback::{Playback, SystemState, decide},
    properties::{self, Property, Values},
    settings::Arrangement,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    hash::{BuildHasher, RandomState},
    path::PathBuf,
    sync::mpsc,
};

pub enum Message {
    Request(Request, Reply),
    Subscribe(mpsc::Sender<Response>),
    Player(u64, PlayerEvent),
    /// Windows, power or session changed.
    System(SystemState),
    MonitorsChanged,
    /// Explorer restarted, all wallpaper windows are gone.
    DesktopLost,
    /// A worker finished an import.
    Imported(Result<String, ImportError>, Reply),
    Exported(Result<()>, Reply),
}

/// Which wallpaper belongs where. Unknown monitors stay in the list, so the wallpaper is back as
/// soon as the monitor is plugged in again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Layout {
    per_monitor: BTreeMap<String, String>,
    /// For span and duplicate.
    shared: Option<String>,
}

/// Something that should be running.
#[derive(Clone, Debug, PartialEq)]
struct Slot {
    id: String,
    monitors: Vec<String>,
    surfaces: Vec<Rect>,
}

struct Running {
    slot: Slot,
    key: u64,
    /// `None` if it failed.
    player: Option<Box<dyn Player>>,
    error: Option<String>,
    playback: Vec<Playback>,
    volume: u8,
    interactive: bool,
    ready: bool,
}

pub struct Engine<P: Platform> {
    pub platform: P,
    paths: Paths,
    settings: Settings,
    library: Library,
    monitors: Vec<Monitor>,
    layout: Layout,
    running: Vec<Running>,
    /// Old players stay visible until the new one (by key) shows its first frame.
    retiring: Vec<(u64, Running)>,
    paused: bool,
    system: SystemState,
    /// Customised values by file, also covers files that are not written yet.
    values: HashMap<PathBuf, Values>,
    subscribers: Vec<mpsc::Sender<Response>>,
    mailbox: Mailbox,
    saver: Saver,
    next_key: u64,
    dirty: bool,
    quit: bool,
}

impl<P: Platform> Engine<P> {
    pub fn new(mut platform: P, paths: Paths, settings: Settings, mailbox: Mailbox) -> Self {
        let library = open_library(&paths, &settings);
        let layout = json::read(&paths.layout()).unwrap_or_default();
        let monitors = platform.monitors();
        let mut engine = Self {
            platform,
            library,
            layout,
            monitors,
            paths,
            settings,
            running: Vec::new(),
            retiring: Vec::new(),
            paused: false,
            system: SystemState::default(),
            values: HashMap::new(),
            subscribers: Vec::new(),
            mailbox,
            saver: Saver::new(),
            next_key: 1,
            dirty: false,
            quit: false,
        };
        engine.reconcile();
        // Nobody has subscribed yet.
        engine.dirty = false;
        engine
    }

    pub fn wants_to_quit(&self) -> bool {
        self.quit
    }

    pub fn has_wallpapers(&self) -> bool {
        !self.running.is_empty()
    }

    pub fn handle(&mut self, message: Message) {
        match message {
            Message::Request(request, reply) => {
                if let Some((response, reply)) = self.request(request, reply) {
                    reply(response);
                }
            }
            Message::Subscribe(sender) => {
                if sender.send(self.state_response()).is_ok() {
                    self.subscribers.push(sender);
                }
            }
            Message::Player(key, event) => self.player_event(key, event),
            Message::System(system) => {
                if self.system != system {
                    self.system = system;
                    self.apply_playback();
                }
            }
            Message::MonitorsChanged => {
                let monitors = self.platform.monitors();
                // While switching displays Windows may report none for a moment.
                if !monitors.is_empty() && monitors != self.monitors {
                    self.monitors = monitors;
                    self.reconcile();
                }
            }
            Message::DesktopLost => {
                self.running.clear();
                self.retiring.clear();
                let monitors = self.platform.monitors();
                if !monitors.is_empty() {
                    self.monitors = monitors;
                }
                self.reconcile();
            }
            Message::Imported(result, reply) => {
                let response = match result {
                    Ok(id) => {
                        self.library.rescan();
                        self.dirty = true;
                        Response::Added { id }
                    }
                    Err(ImportError::ContainsProgram(title)) => Response::ConfirmProgram { title },
                    Err(ImportError::Other(e)) => Response::error(&e),
                };
                reply(response);
            }
            Message::Exported(result, reply) => reply(result.into()),
        }
        if std::mem::take(&mut self.dirty) && !self.subscribers.is_empty() {
            let state = self.state_response();
            self.subscribers.retain(|s| s.send(state.clone()).is_ok());
        }
    }

    /// Returns the reply handle together with the answer unless somebody else answers later.
    fn request(&mut self, request: Request, reply: Reply) -> Option<(Response, Reply)> {
        let result = match request {
            Request::GetState | Request::Subscribe => return Some((self.state_response(), reply)),
            Request::Import {
                path,
                allow_programs,
            } => {
                let known = std::path::absolute(&path)
                    .ok()
                    .and_then(|p| self.library.find_source(&p.to_string_lossy()));
                if let Some(known) = known {
                    return Some((
                        Response::Added {
                            id: known.id.clone(),
                        },
                        reply,
                    ));
                }
                let (root, thumbnailer) =
                    (self.library.root().to_owned(), self.platform.thumbnailer());
                self.work(reply, move |reply| {
                    let result = library::import(&root, &path, allow_programs, &thumbnailer);
                    Message::Imported(result, reply)
                });
                return None;
            }
            Request::AddUrl { url } => {
                let known = lu_core::url::normalize(&url)
                    .and_then(|u| self.library.find_source(&u).map(|w| w.id.clone()));
                let id = match known {
                    Some(id) => Ok(id),
                    None => library::add_url(self.library.root(), &url),
                };
                self.library.rescan();
                self.dirty = true;
                return Some((
                    id.map_or_else(|e| Response::error(&e), |id| Response::Added { id }),
                    reply,
                ));
            }
            Request::Export { id, path } => match self.wallpaper(&id) {
                Ok(wallpaper) => {
                    let wallpaper = wallpaper.clone();
                    self.work(reply, move |reply| {
                        Message::Exported(library::export(&wallpaper, &path), reply)
                    });
                    return None;
                }
                Err(e) => Err(e),
            },
            Request::Screenshot { monitor, path } => match self.running_on(monitor) {
                Ok(running) => {
                    if let Some(player) = &mut running.player {
                        player.screenshot(path, reply);
                        return None;
                    }
                    Err(nothing_running())
                }
                Err(e) => Err(e),
            },
            Request::GetProperties { id, monitor } => {
                let result = self
                    .monitor_id(monitor)
                    .and_then(|m| Ok(self.properties(self.wallpaper(&id)?, m.as_deref())));
                return Some((
                    result.map_or_else(
                        |e| Response::error(&e),
                        |properties| Response::Properties { properties },
                    ),
                    reply,
                ));
            }
            Request::SetProperties {
                id,
                monitor,
                values,
            } => self.set_properties(&id, monitor, Some(values)),
            Request::ResetProperties { id, monitor } => self.set_properties(&id, monitor, None),
            Request::SetActiveProperties { monitor, values } => {
                self.set_active_properties(monitor, values)
            }
            Request::SetWallpaper { target, monitor } => self.set_wallpaper(target, monitor),
            Request::CloseWallpaper { monitor } => self.close_wallpaper(monitor),
            Request::Delete { id } => self.delete(&id),
            Request::Seek { monitor, position } => self.running_on(monitor).and_then(|r| {
                r.player
                    .as_mut()
                    .ok_or_else(nothing_running)?
                    .seek(position)
            }),
            Request::PatchSettings { patch } => self.patch_settings(patch),
            Request::SetVolume { volume } => {
                let volume = volume.apply(f64::from(self.settings.volume)).round() as u8;
                self.change_settings(Settings {
                    volume,
                    ..self.settings.clone()
                })
            }
            Request::SetPaused { paused } => {
                self.paused = paused.unwrap_or(!self.paused);
                self.dirty = true;
                self.apply_playback();
                Ok(())
            }
            Request::SetDesktopIcons { visible } => self.platform.set_desktop_icons(visible),
            Request::ShowUi => self.platform.show_ui(),
            Request::Screensaver => self.platform.screensaver(),
            Request::Quit => {
                self.quit = true;
                Ok(())
            }
        };
        Some((result.into(), reply))
    }

    fn work(&self, reply: Reply, job: impl FnOnce(Reply) -> Message + Send + 'static) {
        let mailbox = self.mailbox.clone();
        let spawned = std::thread::Builder::new()
            .name("worker".into())
            .spawn(move || mailbox.send(job(reply)));
        if let Err(e) = spawned {
            log::error!("worker: {e}");
        }
    }

    // ---- State -------------------------------------------------------------------------------

    fn state_response(&self) -> Response {
        Response::State {
            state: Box::new(State {
                version: VERSION.into(),
                monitors: self.monitors.clone(),
                active: self
                    .running
                    .iter()
                    .map(|r| Active {
                        id: r.slot.id.clone(),
                        monitors: r.slot.monitors.clone(),
                        playback: r.playback.iter().max().copied().unwrap_or(Playback::Hidden),
                        ready: r.ready,
                        error: r.error.clone(),
                    })
                    .collect(),
                library: self.library.wallpapers().to_vec(),
                settings: self.settings.clone(),
                paused: self.paused,
            }),
        }
    }

    fn wallpaper(&self, id: &str) -> Result<&Wallpaper> {
        self.library.get(id).with_context(library::not_found)
    }

    fn is_shared(&self) -> bool {
        self.settings.arrangement != Arrangement::Per
    }

    fn primary(&self) -> Option<&Monitor> {
        self.monitors
            .iter()
            .find(|m| m.primary)
            .or(self.monitors.first())
    }

    /// Resolves the number of a monitor. `None` stays `None`.
    fn monitor_id(&self, number: Option<usize>) -> Result<Option<String>> {
        let Some(number) = number else {
            return Ok(None);
        };
        let monitor = self.monitors.iter().find(|m| m.index == number);
        monitor.map(|m| Some(m.id.clone())).with_context(|| {
            format!(
                "{} {number}",
                tr("Es gibt keinen Monitor", "There is no monitor")
            )
        })
    }

    fn running_on(&mut self, number: Option<usize>) -> Result<&mut Running> {
        let id = match self.monitor_id(number)? {
            Some(id) => Some(id),
            None => self.primary().map(|m| m.id.clone()),
        };
        let position = self
            .running
            .iter()
            .position(|r| id.as_ref().is_some_and(|id| r.slot.monitors.contains(id)))
            .or((number.is_none() && !self.running.is_empty()).then_some(0))
            .ok_or_else(nothing_running)?;
        Ok(&mut self.running[position])
    }

    // ---- Wallpapers --------------------------------------------------------------------------

    fn set_wallpaper(&mut self, target: Target, monitor: Option<usize>) -> Result<()> {
        let monitor = self.monitor_id(monitor)?;
        let id = match target {
            Target::Id(id) => {
                self.wallpaper(&id)?;
                id
            }
            Target::Random => self.random()?,
        };
        if self.is_shared() {
            self.layout.shared = Some(id.clone());
        } else {
            let targets: Vec<String> = match monitor {
                Some(m) => vec![m],
                None => self.monitors.iter().map(|m| m.id.clone()).collect(),
            };
            for m in targets {
                self.layout.per_monitor.insert(m, id.clone());
            }
        }
        // Choosing a wallpaper that failed is a retry.
        self.running
            .retain(|r| r.slot.id != id || r.error.is_none());
        self.save_layout();
        self.reconcile();
        Ok(())
    }

    /// Programs are left out, nobody expects a game to start by chance.
    fn random(&self) -> Result<String> {
        let all: Vec<&Wallpaper> = self
            .library
            .wallpapers()
            .iter()
            .filter(|w| !w.kind.is_program())
            .collect();
        let fresh: Vec<&&Wallpaper> = all
            .iter()
            .filter(|w| !self.running.iter().any(|r| r.slot.id == w.id))
            .collect();
        let pick = |len: usize| RandomState::new().hash_one(self.next_key) as usize % len;
        match (fresh.len(), all.len()) {
            (0, 0) => bail!(tr("Die Bibliothek ist leer", "The library is empty")),
            (0, n) => Ok(all[pick(n)].id.clone()),
            (n, _) => Ok(fresh[pick(n)].id.clone()),
        }
    }

    fn close_wallpaper(&mut self, monitor: Option<usize>) -> Result<()> {
        match self.monitor_id(monitor)? {
            Some(m) if !self.is_shared() => {
                self.layout.per_monitor.remove(&m);
            }
            _ if self.is_shared() => self.layout.shared = None,
            _ => self.layout.per_monitor.clear(),
        }
        self.save_layout();
        self.reconcile();
        Ok(())
    }

    fn delete(&mut self, id: &str) -> Result<()> {
        let wallpaper = self.wallpaper(id)?;
        if wallpaper.read_only {
            // Produces the explanation.
            return self.library.delete(id);
        }
        // The files are locked while the wallpaper is running.
        self.layout.per_monitor.retain(|_, w| w != id);
        self.layout.shared.take_if(|w| w == id);
        self.save_layout();
        self.reconcile();
        self.retiring.retain(|(_, r)| r.slot.id != id);
        self.library.delete(id)?;
        let folder = self.paths.properties().join(file_name(id));
        self.values.retain(|path, _| !path.starts_with(&folder));
        let _ = std::fs::remove_dir_all(folder);
        self.dirty = true;
        Ok(())
    }

    fn save_layout(&self) {
        self.saver
            .save(self.paths.layout(), serde_json::to_value(&self.layout).ok());
    }

    fn wanted(&self) -> Vec<Slot> {
        let all = || {
            self.monitors
                .iter()
                .map(|m| m.id.clone())
                .collect::<Vec<_>>()
        };
        let single = |m: &Monitor, id: &String| Slot {
            id: id.clone(),
            monitors: vec![m.id.clone()],
            surfaces: vec![m.bounds],
        };
        match (self.settings.arrangement, &self.layout.shared) {
            (Arrangement::Per, _) => self
                .monitors
                .iter()
                .filter_map(|m| Some(single(m, self.layout.per_monitor.get(&m.id)?)))
                .collect(),
            (_, None) => Vec::new(),
            (Arrangement::Span, Some(id)) => vec![Slot {
                id: id.clone(),
                monitors: all(),
                surfaces: vec![bounding_box(self.monitors.iter().map(|m| &m.bounds))],
            }],
            (Arrangement::Duplicate, Some(id)) => {
                if self.library.get(id).is_some_and(|w| w.kind.is_media()) {
                    vec![Slot {
                        id: id.clone(),
                        monitors: all(),
                        surfaces: self.monitors.iter().map(|m| m.bounds).collect(),
                    }]
                } else {
                    self.monitors.iter().map(|m| single(m, id)).collect()
                }
            }
        }
    }

    /// Starts what is missing, moves what moved and closes what is no longer wanted.
    fn reconcile(&mut self) {
        let wanted = self.wanted();
        let mut old = std::mem::take(&mut self.running);
        let had_wallpaper = !old.is_empty() || !self.retiring.is_empty();
        for slot in wanted {
            let reusable = old.iter().position(|r| {
                r.slot.id == slot.id
                    && r.slot.monitors == slot.monitors
                    && r.slot.surfaces.len() == slot.surfaces.len()
            });
            if let Some(i) = reusable {
                let mut running = old.remove(i);
                if running.slot.surfaces != slot.surfaces {
                    if let Some(player) = &mut running.player {
                        player.move_to(&slot.surfaces);
                    }
                    running.slot = slot;
                }
                self.running.push(running);
            } else {
                let running = self.start(slot);
                self.running.push(running);
            }
        }
        for old in old {
            let successor = self.running.iter().find(|new| {
                new.player.is_some()
                    && new
                        .slot
                        .monitors
                        .iter()
                        .any(|m| old.slot.monitors.contains(m))
            });
            if let Some(successor) = successor {
                self.retiring.push((successor.key, old));
            }
        }
        // Players whose successor is itself gone by now.
        let keys: Vec<u64> = self.running.iter().map(|r| r.key).collect();
        self.retiring.retain(|(key, _)| keys.contains(key));
        if had_wallpaper && self.running.is_empty() {
            self.platform.refresh_desktop();
        }
        self.dirty = true;
        self.apply_playback();
    }

    fn start(&mut self, slot: Slot) -> Running {
        let key = self.next_key;
        self.next_key += 1;
        let mut running = Running {
            playback: vec![Playback::Playing; slot.surfaces.len()],
            slot,
            key,
            player: None,
            error: None,
            // Silent until `apply_playback` decides who is audible.
            volume: 0,
            interactive: false,
            ready: false,
        };
        let result = self
            .wallpaper(&running.slot.id)
            .cloned()
            .and_then(|wallpaper| {
                running.interactive = !wallpaper.kind.is_media();
                let properties = self.properties(
                    &wallpaper,
                    running.slot.monitors.first().map(String::as_str),
                );
                log::info!("starting {} ({:?})", wallpaper.id, wallpaper.kind);
                self.platform.open(PlayerSpec {
                    wallpaper,
                    surfaces: running.slot.surfaces.clone(),
                    properties,
                    volume: running.volume,
                    hardware_decoding: self.settings.hardware_decoding,
                    events: PlayerEvents {
                        mailbox: self.mailbox.clone(),
                        key,
                    },
                })
            });
        match result {
            Ok(player) => running.player = Some(player),
            Err(e) => {
                log::error!("{}: {e:#}", running.slot.id);
                running.error = Some(format!("{e:#}"));
            }
        }
        running
    }

    fn player_event(&mut self, key: u64, event: PlayerEvent) {
        self.retiring.retain(|(successor, _)| *successor != key);
        let Some(running) = self.running.iter_mut().find(|r| r.key == key) else {
            return;
        };
        self.dirty = true;
        match event {
            PlayerEvent::Ready => running.ready = true,
            PlayerEvent::Failed(message) => {
                log::error!("{}: {message}", running.slot.id);
                running.player = None;
                running.ready = false;
                running.error = Some(message);
                self.update_platform();
            }
        }
    }

    // ---- Playback ----------------------------------------------------------------------------

    fn apply_playback(&mut self) {
        let decisions = decide(&self.settings, self.paused, &self.system, &self.monitors);
        for running in &mut self.running {
            let on: Vec<_> = self
                .monitors
                .iter()
                .zip(&decisions)
                .filter(|(m, _)| running.slot.monitors.contains(&m.id))
                .map(|(_, d)| d)
                .collect();
            let states: Vec<Playback> = if running.slot.surfaces.len() == on.len() {
                on.iter().map(|d| d.playback).collect()
            } else {
                // One surface across several monitors runs as long as any of them is free.
                vec![
                    on.iter()
                        .map(|d| d.playback)
                        .max()
                        .unwrap_or(Playback::Hidden),
                ]
            };
            let volume = if on.iter().any(|d| d.audible) {
                self.settings.volume
            } else {
                0
            };
            let Some(player) = &mut running.player else {
                continue;
            };
            if states != running.playback {
                player.set_playback(&states);
                running.playback = states;
                self.dirty = true;
            }
            if volume != running.volume {
                player.set_volume(volume);
                running.volume = volume;
            }
        }
        self.update_platform();
    }

    fn update_platform(&mut self) {
        let interactive = self.running.iter().any(|r| {
            r.interactive && r.player.is_some() && r.playback.contains(&Playback::Playing)
        });
        self.platform.update(&View {
            settings: &self.settings,
            paused: self.paused,
            interactive,
        });
    }

    // ---- Properties --------------------------------------------------------------------------

    /// File with the customised values. Every monitor has its own as long as they are separate.
    fn values_file(&self, id: &str, monitor: Option<&str>) -> PathBuf {
        let name = match self.settings.arrangement {
            Arrangement::Span => "span".to_owned(),
            Arrangement::Duplicate => "duplicate".to_owned(),
            Arrangement::Per => {
                let monitor = monitor
                    .or(self.primary().map(|m| m.id.as_str()))
                    .unwrap_or_default();
                format!("{:016x}", stable_hash(monitor))
            }
        };
        self.paths
            .properties()
            .join(file_name(id))
            .join(name + ".json")
    }

    fn saved_values(&self, file: &PathBuf) -> Values {
        match self.values.get(file) {
            Some(values) => values.clone(),
            None => json::read(file).unwrap_or_default(),
        }
    }

    fn properties(&self, wallpaper: &Wallpaper, monitor: Option<&str>) -> Vec<Property> {
        let saved = self.saved_values(&self.values_file(&wallpaper.id, monitor));
        properties::load(wallpaper, &saved, self.settings.scaler)
    }

    /// `new = None` goes back to the defaults.
    fn set_properties(
        &mut self,
        id: &str,
        monitor: Option<usize>,
        new: Option<Values>,
    ) -> Result<()> {
        let wallpaper = self.wallpaper(id)?.clone();
        let monitor = self.monitor_id(monitor)?;
        // Without a number the change applies to every monitor.
        let targets: Vec<Option<String>> = if monitor.is_some() || self.is_shared() {
            vec![monitor]
        } else {
            self.monitors.iter().map(|m| Some(m.id.clone())).collect()
        };
        for monitor in targets {
            let file = self.values_file(id, monitor.as_deref());
            let mut saved = self.saved_values(&file);
            let before = properties::load(&wallpaper, &saved, self.settings.scaler);
            match &new {
                Some(new) => {
                    for (name, value) in new {
                        let property =
                            before.iter().find(|p| p.name == *name).with_context(|| {
                                format!(
                                    "{}: {name}",
                                    tr("Unbekannte Eigenschaft", "Unknown property")
                                )
                            })?;
                        let mut control = property.control.clone();
                        control.set(value).with_context(|| name.clone())?;
                        if let Some(value) = control.value() {
                            saved.insert(name.clone(), value);
                        }
                    }
                }
                None => saved.clear(),
            }
            let after = properties::load(&wallpaper, &saved, self.settings.scaler);
            let changed: Vec<&str> = match &new {
                // Includes buttons, which never change their value.
                Some(new) => new.keys().map(String::as_str).collect(),
                None => after.iter().map(|p| p.name.as_str()).collect(),
            };
            for running in self.running.iter_mut().filter(|r| {
                r.slot.id == id && monitor.as_ref().is_none_or(|m| r.slot.monitors.contains(m))
            }) {
                if let Some(player) = &mut running.player {
                    player.set_properties(&after, &changed);
                }
            }
            let value = (!saved.is_empty()).then(|| Value::Object(saved.clone()));
            self.saver.save(file.clone(), value);
            self.values.insert(file, saved);
        }
        Ok(())
    }

    fn set_active_properties(&mut self, monitor: Option<usize>, values: Values) -> Result<()> {
        if monitor.is_some() {
            let id = self.running_on(monitor)?.slot.id.clone();
            return self.set_properties(&id, monitor, Some(values));
        }
        let targets: Vec<(String, Option<usize>)> = self
            .running
            .iter()
            .map(|r| {
                let number = self
                    .monitors
                    .iter()
                    .find(|m| r.slot.monitors.contains(&m.id))
                    .map(|m| m.index);
                (r.slot.id.clone(), number)
            })
            .collect();
        if targets.is_empty() {
            return Err(nothing_running());
        }
        for (id, number) in targets {
            self.set_properties(&id, number, Some(values.clone()))?;
        }
        Ok(())
    }

    // ---- Settings ----------------------------------------------------------------------------

    fn patch_settings(&mut self, patch: Value) -> Result<()> {
        let Value::Object(patch) = patch else {
            bail!("patch is not an object")
        };
        let mut value = serde_json::to_value(&self.settings)?;
        for (key, new) in patch {
            let slot = value.get_mut(&key).with_context(|| {
                format!("{}: {key}", tr("Unbekannte Einstellung", "Unknown setting"))
            })?;
            *slot = new;
        }
        self.change_settings(serde_json::from_value(value)?)
    }

    fn change_settings(&mut self, new: Settings) -> Result<()> {
        let new = new.sanitized();
        if new == self.settings {
            return Ok(());
        }
        if new.autostart != self.settings.autostart {
            self.platform.set_autostart(new.autostart)?;
        }
        let old = std::mem::replace(&mut self.settings, new);
        self.dirty = true;
        self.saver.save(
            self.paths.settings(),
            serde_json::to_value(&self.settings).ok(),
        );

        if old.language != self.settings.language {
            i18n::set_language(self.settings.language);
        }
        if (&old.library_dir, old.show_lively_library)
            != (
                &self.settings.library_dir,
                self.settings.show_lively_library,
            )
        {
            self.library = open_library(&self.paths, &self.settings);
        }
        if old.arrangement != self.settings.arrangement {
            self.adopt_layout(old.arrangement);
        }
        if old.hardware_decoding != self.settings.hardware_decoding {
            // Only takes effect when a video is opened.
            let library = &self.library;
            self.running
                .retain(|r| library.get(&r.slot.id).is_none_or(|w| !w.kind.is_media()));
        }
        self.reconcile();
        if old.scaler != self.settings.scaler {
            self.reapply_scaler();
        }
        Ok(())
    }

    /// Keeps showing something sensible after switching between separate and shared wallpapers.
    fn adopt_layout(&mut self, old: Arrangement) {
        if old == Arrangement::Per {
            let primary = self.primary().map(|m| m.id.clone()).unwrap_or_default();
            let current = self
                .layout
                .per_monitor
                .get(&primary)
                .or(self.layout.per_monitor.values().next())
                .cloned();
            self.layout.shared = current.or(self.layout.shared.take());
        } else if self.settings.arrangement == Arrangement::Per
            && let Some(shared) = &self.layout.shared
        {
            for m in &self.monitors {
                self.layout.per_monitor.insert(m.id.clone(), shared.clone());
            }
        }
        self.save_layout();
    }

    fn reapply_scaler(&mut self) {
        let updates: Vec<(usize, Vec<Property>)> = self
            .running
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                let wallpaper = self.library.get(&r.slot.id).filter(|w| w.kind.is_media())?;
                Some((
                    i,
                    self.properties(wallpaper, r.slot.monitors.first().map(String::as_str)),
                ))
            })
            .collect();
        for (i, properties) in updates {
            if let Some(player) = &mut self.running[i].player {
                player.set_properties(&properties, &["scaler"]);
            }
        }
    }
}

fn open_library(paths: &Paths, settings: &Settings) -> Library {
    let root = settings
        .library_dir
        .clone()
        .unwrap_or_else(|| paths.library());
    let lively = settings
        .show_lively_library
        .then(Paths::lively_library)
        .flatten();
    Library::open(root, lively)
}

fn nothing_running() -> anyhow::Error {
    anyhow!(tr(
        "Dort läuft kein Wallpaper",
        "No wallpaper is running there"
    ))
}

/// Ids can contain a colon, which is not allowed in Windows file names.
fn file_name(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// FNV-1a. The hasher of the standard library may change between releases, file names must not.
pub fn stable_hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests;
