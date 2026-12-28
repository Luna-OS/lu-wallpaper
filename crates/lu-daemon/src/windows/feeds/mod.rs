//! Live data for web wallpapers: sound, system load and the current song.
//!
//! Every source is a thread that only exists while a playing page asks for it.

mod audio;
mod system;
mod track;

use super::{tasks::on_main, util::Owned, web};
use lu_core::model::WebFeatures;
use serde_json::Value;
use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use windows::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::{
        Com::{COINIT_MULTITHREADED, CoInitializeEx},
        Threading::{CreateEventW, SetEvent, WaitForSingleObject},
    },
};

#[derive(Default, Copy, Clone, PartialEq)]
pub struct Needs {
    pub audio: bool,
    pub system: bool,
    pub track: bool,
}

/// Tells a source when to end.
#[derive(Clone)]
struct Stop(Arc<Owned>);

impl Stop {
    /// Sleeps. Returns true if the source has to end.
    fn wait(&self, time: Duration) -> bool {
        unsafe { WaitForSingleObject(self.0.0, time.as_millis() as u32) == WAIT_OBJECT_0 }
    }
}

/// Ends its thread when dropped.
struct Feed(Stop);

impl Drop for Feed {
    fn drop(&mut self) {
        let _ = unsafe { SetEvent(self.0.0.0) };
    }
}

impl Feed {
    fn start(name: &str, run: fn(&Stop) -> anyhow::Result<()>) -> Option<Self> {
        let stop = Stop(Arc::new(Owned(
            unsafe { CreateEventW(None, true, false, None) }.ok()?,
        )));
        let inner = stop.clone();
        let label = name.to_owned();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                // Never uninitialised, WinRT objects may still be on their way out.
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                loop {
                    match run(&inner) {
                        Ok(()) => return,
                        Err(e) => log::warn!("{label}: {e:#}"),
                    }
                    // For example no sound card. Maybe one is plugged in later.
                    if inner.wait(Duration::from_secs(5)) {
                        return;
                    }
                }
            })
            .ok()?;
        log::debug!("{name} feed started");
        Some(Self(stop))
    }
}

#[derive(Default)]
struct Feeds {
    audio: Option<Feed>,
    system: Option<Feed>,
    track: Option<Feed>,
}

thread_local! {
    static FEEDS: RefCell<Feeds> = RefCell::default();
}

pub fn set_needs(needs: Needs) {
    fn switch(feed: &mut Option<Feed>, on: bool, start: impl FnOnce() -> Option<Feed>) {
        match (on, feed.is_some()) {
            (true, false) => *feed = start(),
            (false, true) => *feed = None,
            _ => {}
        }
    }
    FEEDS.with_borrow_mut(|feeds| {
        switch(&mut feeds.audio, needs.audio, || {
            Feed::start("audio", audio::run)
        });
        switch(&mut feeds.system, needs.system, || {
            Feed::start("system", system::run)
        });
        switch(&mut feeds.track, needs.track, || {
            Feed::start("track", track::run)
        });
    });
}

/// Hands data over to the pages. Skips data while the main thread is still busy with the last one.
struct Courier {
    kind: &'static str,
    wants: fn(&WebFeatures) -> bool,
    on_its_way: Arc<AtomicBool>,
}

impl Courier {
    fn new(kind: &'static str, wants: fn(&WebFeatures) -> bool) -> Self {
        Self {
            kind,
            wants,
            on_its_way: Arc::default(),
        }
    }

    /// Returns false if the data was skipped.
    fn send(&self, data: Value) -> bool {
        if self.on_its_way.swap(true, Ordering::AcqRel) {
            return false;
        }
        let (kind, wants, on_its_way) = (self.kind, self.wants, self.on_its_way.clone());
        on_main(move || {
            on_its_way.store(false, Ordering::Release);
            web::deliver(kind, &data, wants);
        });
        true
    }
}
