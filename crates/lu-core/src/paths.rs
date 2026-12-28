//! Where things are stored.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Paths {
    root: PathBuf,
}

impl Paths {
    /// `%LOCALAPPDATA%\Lu Wallpaper`, or `LU_WALLPAPER_DATA` if set.
    pub fn new() -> Self {
        if let Some(dir) = std::env::var_os("LU_WALLPAPER_DATA") {
            return Self::at(dir);
        }
        let base = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("XDG_DATA_HOME"))
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".local/share")))
            .unwrap_or_else(std::env::temp_dir);
        Self::at(base.join(crate::APP_NAME))
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn settings(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    pub fn layout(&self) -> PathBuf {
        self.root.join("layout.json")
    }

    pub fn library(&self) -> PathBuf {
        self.root.join("Library")
    }

    /// Customised property values.
    pub fn properties(&self) -> PathBuf {
        self.root.join("Properties")
    }

    pub fn webview(&self) -> PathBuf {
        self.root.join("WebView2")
    }

    pub fn log(&self) -> PathBuf {
        self.root.join("lu-wallpaper.log")
    }

    /// Library folder of a Lively installation, if there is one.
    pub fn lively_library() -> Option<PathBuf> {
        let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        let settings = base.join("Lively Wallpaper").join("Settings.json");
        let configured = crate::json::read_value(&settings)
            .ok()
            .and_then(|v| v.get("WallpaperDir")?.as_str().map(PathBuf::from));
        configured
            .into_iter()
            .chain([base.join("Lively Wallpaper").join("Library")])
            .map(|dir| dir.join("wallpapers"))
            .find(|dir| dir.is_dir())
    }
}

impl Default for Paths {
    fn default() -> Self {
        Self::new()
    }
}
