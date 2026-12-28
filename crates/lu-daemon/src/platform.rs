//! What the engine needs from the operating system.

use anyhow::Result;
use lu_core::{
    Monitor, Rect, Settings, Wallpaper,
    ipc::{Response, Seek},
    playback::Playback,
    properties::Property,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

pub type Reply = Box<dyn FnOnce(Response) + Send>;

/// Everything a player needs to start.
pub struct PlayerSpec {
    pub wallpaper: Wallpaper,
    /// Where to draw, in virtual desktop coordinates. Media players show the same frame on every
    /// surface, so a duplicated video is decoded only once.
    pub surfaces: Vec<Rect>,
    pub properties: Vec<Property>,
    /// 0 - 100
    pub volume: u8,
    pub hardware_decoding: bool,
    pub events: PlayerEvents,
}

/// A running wallpaper. Dropping it closes it.
pub trait Player {
    /// One state per surface.
    fn set_playback(&mut self, states: &[Playback]);
    fn set_volume(&mut self, volume: u8);
    /// `all` is the complete list, `changed` the names that are new.
    fn set_properties(&mut self, all: &[Property], changed: &[&str]);
    fn move_to(&mut self, surfaces: &[Rect]);
    fn seek(&mut self, position: Seek) -> Result<()>;
    fn screenshot(&mut self, path: PathBuf, reply: Reply);
}

pub trait Platform {
    fn monitors(&mut self) -> Vec<Monitor>;
    fn open(&mut self, spec: PlayerSpec) -> Result<Box<dyn Player>>;
    fn set_autostart(&mut self, on: bool) -> Result<()>;
    fn set_desktop_icons(&mut self, visible: bool) -> Result<()>;
    fn show_ui(&mut self) -> Result<()>;
    fn screensaver(&mut self) -> Result<()>;
    /// Creates a preview image. Runs on a worker thread.
    fn thumbnailer(&self) -> fn(&Path, &Path) -> Result<()>;
    /// Called after every change of settings, playback or running wallpapers.
    fn update(&mut self, view: &View);
    /// The last wallpaper is gone, show the normal desktop again.
    fn refresh_desktop(&mut self);
}

/// Short summary for tray icon and input forwarding.
pub struct View<'a> {
    pub settings: &'a Settings,
    pub paused: bool,
    /// Whether a wallpaper that reacts to the mouse is playing right now.
    pub interactive: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlayerEvent {
    /// The first frame is on the screen.
    Ready,
    /// Could not start or stopped unexpectedly.
    Failed(String),
}

/// Lets a player report back from any thread.
#[derive(Clone)]
pub struct PlayerEvents {
    pub mailbox: Mailbox,
    pub key: u64,
}

impl PlayerEvents {
    pub fn send(&self, event: PlayerEvent) {
        self.mailbox
            .send(crate::engine::Message::Player(self.key, event));
    }
}

/// Sends messages to the engine from any thread.
#[derive(Clone)]
pub struct Mailbox {
    sender: mpsc::Sender<crate::engine::Message>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Mailbox {
    /// `wake` has to make sure that the engine thread looks into the receiver.
    pub fn new(
        wake: impl Fn() + Send + Sync + 'static,
    ) -> (Self, mpsc::Receiver<crate::engine::Message>) {
        let (sender, receiver) = mpsc::channel();
        (
            Self {
                sender,
                wake: Arc::new(wake),
            },
            receiver,
        )
    }

    pub fn send(&self, message: crate::engine::Message) {
        // Fails only while shutting down.
        if self.sender.send(message).is_ok() {
            (self.wake)();
        }
    }
}
