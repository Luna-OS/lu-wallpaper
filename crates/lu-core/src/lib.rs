//! Platform independent parts of Lu Wallpaper.
//!
//! Everything in here is plain logic without a single OS call besides file access, so it can be
//! tested on any machine. The Windows specific code lives in the `lu-daemon` crate.

pub mod audio;
pub mod color;
pub mod fit;
pub mod geometry;
pub mod gifplay;
pub mod i18n;
pub mod ipc;
pub mod json;
pub mod library;
pub mod model;
pub mod pacer;
pub mod paths;
pub mod playback;
pub mod properties;
pub mod settings;
pub mod url;

pub use geometry::Rect;
pub use model::{Monitor, Wallpaper, WallpaperInfo, WallpaperType};
pub use settings::Settings;

pub const APP_NAME: &str = "Lu Wallpaper";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
