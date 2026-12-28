//! Small log file with a size limit.

use std::{fs::File, io::Write, path::Path, sync::Mutex};
use windows::Win32::System::SystemInformation::GetLocalTime;

const MAX_SIZE: u64 = 1024 * 1024;

struct Logger(Mutex<File>);

impl log::Log for Logger {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        let t = unsafe { GetLocalTime() };
        if let Ok(mut file) = self.0.lock() {
            let _ = writeln!(
                file,
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {:5} {}",
                t.wYear,
                t.wMonth,
                t.wDay,
                t.wHour,
                t.wMinute,
                t.wSecond,
                t.wMilliseconds,
                record.level(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}

/// `LU_WALLPAPER_LOG=debug` shows more.
pub fn init(path: &Path) {
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_SIZE) {
        let _ = std::fs::rename(path, path.with_extension("old.log"));
    }
    let Ok(file) = File::options().create(true).append(true).open(path) else {
        return;
    };
    let level = std::env::var("LU_WALLPAPER_LOG")
        .ok()
        .and_then(|l| l.parse().ok())
        .unwrap_or(log::LevelFilter::Info);
    if log::set_boxed_logger(Box::new(Logger(Mutex::new(file)))).is_ok() {
        log::set_max_level(level);
    }
    std::panic::set_hook(Box::new(|info| log::error!("{info}")));
}
