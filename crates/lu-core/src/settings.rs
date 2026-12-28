//! User settings, stored as `settings.json`.

use crate::{fit::Scaler, json, paths::Paths};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Arrangement {
    /// Every monitor has its own wallpaper.
    #[default]
    Per,
    /// One wallpaper across all monitors.
    Span,
    /// The same wallpaper on every monitor.
    Duplicate,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseScope {
    /// Only the monitor that is covered.
    #[default]
    Monitor,
    All,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputForward {
    Off,
    #[default]
    Mouse,
    MouseKeyboard,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    Auto,
    De,
    En,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Auto,
    Dark,
    Light,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub language: Language,
    pub theme: Theme,
    pub autostart: bool,
    pub arrangement: Arrangement,
    pub scaler: Scaler,
    /// 0 - 100
    pub volume: u8,
    pub audio_only_on_desktop: bool,
    /// Monitor whose wallpaper is audible, `None` = all.
    pub audio_monitor: Option<String>,
    pub pause_covered: bool,
    pub pause_focused: bool,
    pub pause_on_battery: bool,
    pub pause_on_battery_saver: bool,
    pub pause_on_remote: bool,
    pub pause_scope: PauseScope,
    /// Program names (`game.exe`) that pause everything while they are visible.
    pub pause_apps: Vec<String>,
    pub input: InputForward,
    /// Forward mouse movement even while the cursor is over another window.
    pub input_mouse_always: bool,
    pub hardware_decoding: bool,
    /// `None` = default folder.
    pub library_dir: Option<PathBuf>,
    /// Also list the wallpapers of an existing Lively installation.
    pub show_lively_library: bool,
    pub screensaver_volume: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Language::Auto,
            theme: Theme::Auto,
            autostart: false,
            arrangement: Arrangement::Per,
            scaler: Scaler::Cover,
            volume: 75,
            audio_only_on_desktop: true,
            audio_monitor: None,
            pause_covered: true,
            pause_focused: false,
            pause_on_battery: false,
            pause_on_battery_saver: true,
            pause_on_remote: true,
            pause_scope: PauseScope::Monitor,
            pause_apps: Vec::new(),
            input: InputForward::Mouse,
            input_mouse_always: true,
            hardware_decoding: true,
            library_dir: None,
            show_lively_library: true,
            screensaver_volume: 0,
        }
    }
}

impl Settings {
    /// Falls back to the defaults if the file is missing or broken. A broken file is kept as
    /// `settings.broken` so nothing is lost.
    pub fn load(paths: &Paths) -> Self {
        let file = paths.settings();
        if !file.exists() {
            return Self::default();
        }
        match json::read::<Settings>(&file) {
            Ok(s) => s.sanitized(),
            Err(e) => {
                log::error!("settings: {e:#}");
                let _ = std::fs::rename(&file, file.with_extension("broken"));
                Self::default()
            }
        }
    }

    pub fn save(&self, paths: &Paths) -> anyhow::Result<()> {
        json::write(&paths.settings(), self)
    }

    pub fn sanitized(mut self) -> Self {
        self.volume = self.volume.min(100);
        self.screensaver_volume = self.screensaver_volume.min(100);
        for app in &mut self.pause_apps {
            *app = app.trim().to_lowercase();
            if !app.is_empty() && !app.ends_with(".exe") {
                app.push_str(".exe");
            }
        }
        self.pause_apps.sort();
        self.pause_apps.dedup();
        self.pause_apps.retain(|a| !a.is_empty());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_and_missing_fields_are_fine() {
        let s: Settings = serde_json::from_str(r#"{"volume": 10, "from_the_future": 1}"#).unwrap();
        assert_eq!(
            s,
            Settings {
                volume: 10,
                ..Default::default()
            }
        );
    }

    #[test]
    fn broken_file_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        std::fs::write(paths.settings(), "{nope").unwrap();
        assert_eq!(Settings::load(&paths), Settings::default());
        assert!(dir.path().join("settings.broken").exists());
    }

    #[test]
    fn app_names_are_normalised() {
        let s = Settings {
            volume: 200,
            pause_apps: vec![" Game ".into(), "game.exe".into(), "".into()],
            ..Default::default()
        }
        .sanitized();
        assert_eq!(s.pause_apps, ["game.exe"]);
        assert_eq!(s.volume, 100);
    }
}
