//! Platform without any output. Used for tests and to work on the UI on other systems.

use crate::platform::{Platform, Player, PlayerEvent, PlayerSpec, Reply, View};
use anyhow::Result;
use lu_core::{
    Monitor, Rect,
    ipc::{Response, Seek},
    playback::Playback,
    properties::Property,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// Everything that happened, in order.
pub type Journal = Arc<Mutex<Vec<String>>>;

#[derive(Default)]
pub struct NullPlatform {
    pub monitors: Vec<Monitor>,
    pub journal: Journal,
}

fn note(journal: &Journal, line: String) {
    log::info!("{line}");
    journal.lock().unwrap().push(line);
}

pub fn monitor(number: usize, bounds: Rect) -> Monitor {
    Monitor {
        id: format!("monitor-{number}"),
        name: format!("Test {number}"),
        index: number,
        bounds,
        work_area: Rect {
            h: bounds.h - 40,
            ..bounds
        },
        primary: number == 1,
        scale: 1.0,
    }
}

impl Platform for NullPlatform {
    fn monitors(&mut self) -> Vec<Monitor> {
        self.monitors.clone()
    }

    fn open(&mut self, spec: PlayerSpec) -> Result<Box<dyn Player>> {
        let name = spec.wallpaper.title.clone();
        anyhow::ensure!(name != "broken", "broken wallpaper");
        note(
            &self.journal,
            format!("open {name} x{}", spec.surfaces.len()),
        );
        spec.events.send(PlayerEvent::Ready);
        Ok(Box::new(NullPlayer {
            name,
            journal: self.journal.clone(),
        }))
    }

    fn set_autostart(&mut self, on: bool) -> Result<()> {
        note(&self.journal, format!("autostart {on}"));
        Ok(())
    }

    fn set_desktop_icons(&mut self, visible: bool) -> Result<()> {
        note(&self.journal, format!("icons {visible}"));
        Ok(())
    }

    fn show_ui(&mut self) -> Result<()> {
        note(&self.journal, "ui".into());
        Ok(())
    }

    fn screensaver(&mut self) -> Result<()> {
        note(&self.journal, "screensaver".into());
        Ok(())
    }

    fn thumbnailer(&self) -> fn(&Path, &Path) -> Result<()> {
        |_, _| Ok(())
    }

    fn update(&mut self, _: &View) {}

    fn refresh_desktop(&mut self) {
        note(&self.journal, "refresh".into());
    }
}

struct NullPlayer {
    name: String,
    journal: Journal,
}

impl NullPlayer {
    fn note(&self, what: String) {
        note(&self.journal, format!("{} {what}", self.name));
    }
}

impl Player for NullPlayer {
    fn set_playback(&mut self, states: &[Playback]) {
        self.note(format!("{states:?}"));
    }

    fn set_volume(&mut self, volume: u8) {
        self.note(format!("volume {volume}"));
    }

    fn set_properties(&mut self, all: &[Property], changed: &[&str]) {
        for p in all.iter().filter(|p| changed.contains(&p.name.as_str())) {
            self.note(format!(
                "{}={}",
                p.name,
                p.control.value().unwrap_or_default()
            ));
        }
    }

    fn move_to(&mut self, surfaces: &[Rect]) {
        self.note(format!("move {}", surfaces[0].w));
    }

    fn seek(&mut self, position: Seek) -> Result<()> {
        self.note(format!("seek {position:?}"));
        Ok(())
    }

    fn screenshot(&mut self, _: PathBuf, reply: Reply) {
        reply(Response::Ok);
    }
}

impl Drop for NullPlayer {
    fn drop(&mut self) {
        self.note("closed".into());
    }
}
