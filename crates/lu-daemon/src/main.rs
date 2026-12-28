#![cfg_attr(windows, windows_subsystem = "windows")]

mod engine;
#[cfg(any(test, not(windows)))]
mod null;
mod platform;
mod saver;
mod server;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
use crate::windows::system_locale;

#[cfg(not(windows))]
fn system_locale() -> String {
    std::env::var("LANG").unwrap_or_default()
}

#[cfg(windows)]
fn main() {
    crate::windows::main();
}

/// There is no wallpaper output on other systems, but the whole engine runs, so UI and CLI can
/// be developed and tested there.
#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    use lu_core::{Rect, Settings, i18n, paths::Paths};

    struct Stderr;
    impl log::Log for Stderr {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, record: &log::Record) {
            eprintln!("[{}] {}", record.level(), record.args());
        }
        fn flush(&self) {}
    }
    log::set_logger(&Stderr).map(|()| log::set_max_level(log::LevelFilter::Info)).ok();

    let paths = Paths::new();
    let settings = Settings::load(&paths);
    i18n::set_language(settings.language, &system_locale());
    let (mailbox, inbox) = platform::Mailbox::new(|| ());
    server::start(mailbox.clone())?;
    let platform = null::NullPlatform {
        monitors: vec![
            null::monitor(1, Rect::new(0, 0, 2560, 1440)),
            null::monitor(2, Rect::new(2560, 180, 1920, 1080)),
        ],
        ..Default::default()
    };
    let mut engine = engine::Engine::new(platform, paths, settings, mailbox);
    for message in inbox {
        engine.handle(message);
        if engine.wants_to_quit() {
            break;
        }
    }
    Ok(())
}
