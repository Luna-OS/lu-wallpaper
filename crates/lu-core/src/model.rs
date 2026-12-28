//! Wallpaper and monitor descriptions. The on-disk format is Lively's `LivelyInfo.json`.

use crate::{Rect, i18n::tr, json};
use anyhow::{Result, bail};
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Component, Path, PathBuf};

pub const INFO_FILE: &str = "LivelyInfo.json";

/// Order and names are part of the file format: Lively stores the number.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WallpaperType {
    App,
    #[default]
    Web,
    WebAudio,
    Url,
    Bizhawk,
    Unity,
    Godot,
    Video,
    Gif,
    UnityAudio,
    VideoStream,
    Picture,
}

impl WallpaperType {
    pub const ALL: [WallpaperType; 12] = [
        Self::App,
        Self::Web,
        Self::WebAudio,
        Self::Url,
        Self::Bizhawk,
        Self::Unity,
        Self::Godot,
        Self::Video,
        Self::Gif,
        Self::UnityAudio,
        Self::VideoStream,
        Self::Picture,
    ];

    /// Rendered by our own Direct3D pipeline.
    pub fn is_media(self) -> bool {
        matches!(self, Self::Video | Self::Gif | Self::Picture)
    }

    /// `FileName` is an address instead of a file.
    pub fn is_online(self) -> bool {
        matches!(self, Self::Url | Self::VideoStream)
    }

    pub fn is_web(self) -> bool {
        matches!(
            self,
            Self::Web | Self::WebAudio | Self::Url | Self::VideoStream
        )
    }

    /// Starts a foreign program.
    pub fn is_program(self) -> bool {
        matches!(
            self,
            Self::App | Self::Bizhawk | Self::Unity | Self::Godot | Self::UnityAudio
        )
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "wmv" | "avi" | "flv" | "m4v" | "mkv" | "mov" | "mp4" | "mp4v" | "mpeg4" | "mpg"
            | "mpeg" | "webm" | "ogm" | "ogv" | "ogx" => Self::Video,
            "jpg" | "jpeg" | "jfif" | "png" | "bmp" | "tif" | "tiff" | "webp" => Self::Picture,
            "gif" => Self::Gif,
            "html" | "htm" => Self::Web,
            "exe" => Self::App,
            _ => return None,
        })
    }

    fn parse(value: &serde_json::Value) -> Option<Self> {
        if let Some(n) = value.as_u64() {
            return Self::ALL.get(n as usize).copied();
        }
        serde_json::from_value(value.as_str()?.to_lowercase().into()).ok()
    }
}

fn lenient_type<'de, D: Deserializer<'de>>(d: D) -> Result<WallpaperType, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    WallpaperType::parse(&value).ok_or_else(|| {
        serde::de::Error::custom(format!(
            "{} {value}",
            tr("unbekannter Wallpaper-Typ", "unknown wallpaper type")
        ))
    })
}

/// Older files contain `null` for everything that was left empty.
fn nullable<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

mod type_as_number {
    use super::WallpaperType;
    use serde::Serializer;

    pub fn serialize<S: Serializer>(value: &WallpaperType, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u8(*value as u8)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(
    default,
    rename_all(serialize = "PascalCase", deserialize = "lowercase")
)]
pub struct WallpaperInfo {
    #[serde(
        rename(serialize = "AppVersion", deserialize = "appversion"),
        deserialize_with = "nullable"
    )]
    pub app_version: String,
    #[serde(deserialize_with = "nullable")]
    pub title: String,
    pub thumbnail: Option<String>,
    pub preview: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub desc: String,
    #[serde(deserialize_with = "nullable")]
    pub author: String,
    #[serde(deserialize_with = "nullable")]
    pub license: String,
    #[serde(deserialize_with = "nullable")]
    pub contact: String,
    #[serde(
        rename(serialize = "Type", deserialize = "type"),
        serialize_with = "type_as_number::serialize",
        deserialize_with = "lenient_type"
    )]
    pub kind: WallpaperType,
    #[serde(
        rename(serialize = "FileName", deserialize = "filename"),
        deserialize_with = "nullable"
    )]
    pub file_name: String,
    #[serde(deserialize_with = "nullable")]
    pub arguments: String,
    #[serde(
        rename(serialize = "IsAbsolutePath", deserialize = "isabsolutepath"),
        deserialize_with = "nullable"
    )]
    pub is_absolute_path: bool,
    pub id: Option<String>,
    pub tags: Option<Vec<String>>,
    #[serde(deserialize_with = "nullable")]
    pub version: i64,
}

impl WallpaperInfo {
    pub fn load(folder: &Path) -> Result<Self> {
        Self::from_value(json::read_value(&folder.join(INFO_FILE))?)
    }

    pub fn from_value(value: serde_json::Value) -> Result<Self> {
        Ok(serde_json::from_value(json::lowercase_keys(value))?)
    }

    pub fn save(&self, folder: &Path) -> Result<()> {
        json::write(&folder.join(INFO_FILE), self)
    }
}

/// Joins a path from a wallpaper file to its folder without ever leaving the folder.
pub fn join_inside(folder: &Path, relative: &str) -> Option<PathBuf> {
    let relative = relative.replace('\\', "/");
    let mut path = folder.to_owned();
    let mut any = false;
    for part in Path::new(&relative).components() {
        match part {
            // `C:` is a normal component on Unix but a drive on Windows.
            Component::Normal(p) if !p.to_string_lossy().contains(':') => {
                path.push(p);
                any = true;
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    any.then_some(path)
}

/// A wallpaper in the library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wallpaper {
    /// Folder name, prefixed with `lively:` if it belongs to a Lively installation.
    pub id: String,
    pub folder: PathBuf,
    pub title: String,
    pub author: String,
    pub desc: String,
    pub contact: String,
    pub license: String,
    pub kind: WallpaperType,
    /// File or address that gets opened.
    pub source: String,
    pub arguments: String,
    pub thumbnail: Option<PathBuf>,
    /// Belongs to Lively, so we never modify or delete it.
    pub read_only: bool,
    pub customizable: bool,
}

impl Wallpaper {
    pub fn load(folder: &Path, id: String, read_only: bool) -> Result<Self> {
        let info = WallpaperInfo::load(folder)?;
        Self::from_info(folder, id, read_only, info)
    }

    pub fn from_info(
        folder: &Path,
        id: String,
        read_only: bool,
        info: WallpaperInfo,
    ) -> Result<Self> {
        let source = if info.kind.is_online() {
            match crate::url::normalize(&info.file_name) {
                Some(url) => url,
                None => bail!(
                    "{}: {}",
                    tr("Ungültige Adresse", "Invalid address"),
                    info.file_name
                ),
            }
        } else if info.is_absolute_path {
            info.file_name.clone()
        } else {
            match join_inside(folder, &info.file_name) {
                Some(path) => path.to_string_lossy().into_owned(),
                None => bail!(
                    "{}: {:?}",
                    tr("Ungültiger Dateiname", "Invalid file name"),
                    info.file_name
                ),
            }
        };
        // The animated preview is a GIF and only useful if there is no still image.
        let thumbnail = [&info.thumbnail, &info.preview]
            .into_iter()
            .flatten()
            .filter_map(|name| {
                if info.is_absolute_path && Path::new(name).is_absolute() {
                    Some(PathBuf::from(name))
                } else {
                    join_inside(folder, name)
                }
            })
            .chain([folder.join(crate::library::GENERATED_THUMBNAIL)])
            .find(|p| p.is_file());
        let title = if info.title.trim().is_empty() {
            Path::new(&source)
                .file_stem()
                .map_or_else(|| source.clone(), |s| s.to_string_lossy().into_owned())
        } else {
            info.title.trim().to_owned()
        };
        Ok(Self {
            id,
            customizable: info.kind.is_media()
                || folder.join(crate::properties::PROPERTIES_FILE).is_file(),
            folder: folder.to_owned(),
            title,
            author: info.author,
            desc: info.desc,
            contact: info.contact,
            license: info.license,
            kind: info.kind,
            source,
            arguments: info.arguments,
            thumbnail,
            read_only,
        })
    }
}

/// Switches in `Arguments` that turn on parts of the JavaScript API.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct WebFeatures {
    pub audio: bool,
    pub system_information: bool,
    pub now_playing: bool,
    pub pause_event: bool,
}

impl WebFeatures {
    pub fn of(wallpaper: &Wallpaper) -> Self {
        let mut f = Self {
            audio: wallpaper.kind == WallpaperType::WebAudio,
            ..Self::default()
        };
        let mut words = wallpaper.arguments.split_whitespace().peekable();
        while let Some(word) = words.next() {
            let Some(name) = word.strip_prefix("--") else {
                continue;
            };
            let name = name.strip_prefix("wallpaper-").unwrap_or(name);
            // `--audio` and `--audio true` both switch it on.
            let on = !words
                .peek()
                .is_some_and(|v| v.eq_ignore_ascii_case("false"));
            match name.to_ascii_lowercase().as_str() {
                "audio" => f.audio = on,
                "system-information" => f.system_information = on,
                "system-nowplaying" => f.now_playing = on,
                "pause-event" => f.pause_event = on,
                _ => {}
            }
        }
        f
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Monitor {
    /// Stable device path, survives reboots and re-plugging.
    pub id: String,
    pub name: String,
    /// 1-based position, left to right. Used by the CLI.
    pub index: usize,
    pub bounds: Rect,
    /// Without the taskbar.
    pub work_area: Rect,
    pub primary: bool,
    pub scale: f32,
}

/// Sorts by position and assigns the indexes.
pub fn number_monitors(mut monitors: Vec<Monitor>) -> Vec<Monitor> {
    monitors.sort_by_key(|m| (m.bounds.x, m.bounds.y));
    for (i, m) in monitors.iter_mut().enumerate() {
        m.index = i + 1;
    }
    monitors
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wallpaper(value: serde_json::Value) -> Result<Wallpaper> {
        let info = WallpaperInfo::from_value(value)?;
        Wallpaper::from_info(Path::new("/lib/abc"), "abc".into(), false, info)
    }

    #[test]
    fn reads_lively_files() {
        let w = wallpaper(json!({
            "AppVersion": "1.0", "Title": "Rain", "Thumbnail": "t.jpg", "Preview": null,
            "Desc": null, "Author": "x", "License": null, "Contact": null, "Type": 1,
            "FileName": "index.html", "Arguments": "--audio true --system-information",
            "IsAbsolutePath": false, "Tags": null, "Version": 2
        }))
        .unwrap();
        assert_eq!((w.kind, w.title.as_str()), (WallpaperType::Web, "Rain"));
        assert!(Path::new(&w.source).ends_with("abc/index.html"));
        assert_eq!(
            WebFeatures::of(&w),
            WebFeatures {
                audio: true,
                system_information: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn type_as_name_and_other_capitalisation() {
        let w = wallpaper(json!({"title": "", "TYPE": "Video", "fileName": "clip.mp4"})).unwrap();
        assert_eq!((w.kind, w.title.as_str()), (WallpaperType::Video, "clip"));
        assert!(wallpaper(json!({"Type": 99, "FileName": "x"})).is_err());
    }

    #[test]
    fn writes_what_lively_reads() {
        let info = WallpaperInfo {
            title: "A".into(),
            kind: WallpaperType::Picture,
            file_name: "a.png".into(),
            ..Default::default()
        };
        let value = serde_json::to_value(&info).unwrap();
        assert_eq!(value["Type"], 11);
        for key in [
            "AppVersion",
            "FileName",
            "IsAbsolutePath",
            "Title",
            "Arguments",
        ] {
            assert!(value.get(key).is_some(), "{key} fehlt");
        }
        assert_eq!(WallpaperInfo::from_value(value).unwrap(), info);
    }

    #[test]
    fn files_cannot_escape_the_folder() {
        for name in [
            "../x.html",
            "..\\x.html",
            "/etc/passwd",
            "C:\\x.exe",
            "a/../../b",
            "",
            ".",
        ] {
            assert!(
                wallpaper(json!({"Type": 1, "FileName": name})).is_err(),
                "{name:?}"
            );
        }
        assert_eq!(
            join_inside(Path::new("/f"), "a\\b.png"),
            Some("/f/a/b.png".into())
        );
    }

    #[test]
    fn audio_can_be_switched_off() {
        let mut w = wallpaper(json!({"Type": 2, "FileName": "i.html"})).unwrap();
        assert!(WebFeatures::of(&w).audio);
        w.arguments = "--wallpaper-audio false --pause-event true".into();
        let f = WebFeatures::of(&w);
        assert!(!f.audio && f.pause_event);
    }

    #[test]
    fn numbers_monitors_left_to_right() {
        let m = |id: &str, x| Monitor {
            id: id.into(),
            name: id.into(),
            index: 0,
            bounds: Rect::new(x, 0, 10, 10),
            work_area: Rect::new(x, 0, 10, 10),
            primary: x == 0,
            scale: 1.0,
        };
        let sorted = number_monitors(vec![m("b", 0), m("c", 10), m("a", -10)]);
        let ids: Vec<_> = sorted.iter().map(|m| (m.id.as_str(), m.index)).collect();
        assert_eq!(ids, [("a", 1), ("b", 2), ("c", 3)]);
    }
}
