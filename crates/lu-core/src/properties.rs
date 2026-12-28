//! Customisation: `LivelyProperties.json` for web wallpapers, built-in controls for media.

use crate::{
    color::ColorControls,
    fit::Scaler,
    i18n::{self, tr},
    json,
    model::{Wallpaper, WallpaperType, join_inside},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{fs, path::Path};

pub const PROPERTIES_FILE: &str = "LivelyProperties.json";
const LOCALIZATION_FILE: &str = "LivelyProperties.loc.json";

/// Only the values, in the order of the file.
pub type Values = Map<String, Value>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Property {
    pub name: String,
    pub text: String,
    #[serde(default)]
    pub help: String,
    pub control: Control,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Control {
    Slider {
        value: f64,
        min: f64,
        max: f64,
        step: f64,
    },
    Text {
        value: String,
    },
    /// The value is the index of the item.
    Dropdown {
        value: i64,
        items: Vec<String>,
    },
    /// The value is a file name inside of `folder`, `None` if nothing is selected.
    FolderDropdown {
        value: Option<String>,
        folder: String,
        items: Vec<String>,
    },
    Color {
        value: String,
    },
    Checkbox {
        value: bool,
    },
    Button {
        value: String,
    },
    Label {
        value: String,
    },
}

impl Control {
    /// Current value as it is stored. Buttons and labels have none.
    pub fn value(&self) -> Option<Value> {
        Some(match self {
            Self::Slider { value, .. } => number(*value),
            Self::Text { value } | Self::Color { value } => value.as_str().into(),
            Self::Dropdown { value, .. } => (*value).into(),
            Self::FolderDropdown { value, .. } => value.as_deref().into(),
            Self::Checkbox { value } => (*value).into(),
            Self::Button { .. } | Self::Label { .. } => return None,
        })
    }

    /// Value for `livelyPropertyListener`. Folder dropdowns pass the path relative to the page.
    pub fn script_value(&self) -> Option<Value> {
        match self {
            Self::FolderDropdown {
                value: Some(file),
                folder,
                items,
            } if items.contains(file) => {
                Some(format!("{}/{file}", folder.trim_end_matches(['/', '\\'])).into())
            }
            Self::FolderDropdown { .. } => Some(Value::Null),
            other => other.value(),
        }
    }

    /// Takes over a new value, forced into the allowed range.
    pub fn set(&mut self, new: &Value) -> Result<()> {
        match self {
            Self::Slider {
                value, min, max, ..
            } => {
                let v = as_number(new).context(tr("Zahl erwartet", "Number expected"))?;
                *value = v.clamp(min.min(*max), max.max(*min));
            }
            Self::Text { value } => {
                *value = as_text(new).context(tr("Text erwartet", "Text expected"))?
            }
            Self::Color { value } => {
                let text = as_text(new).context(expected_colour())?;
                let hex = text.strip_prefix('#').unwrap_or(&text);
                let valid =
                    matches!(hex.len(), 3 | 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit());
                if !valid {
                    bail!(expected_colour());
                }
                *value = format!("#{hex}");
            }
            Self::Dropdown { value, items } => {
                let index = as_number(new)
                    .map(|n| n as i64)
                    .or_else(|| {
                        items
                            .iter()
                            .position(|i| Some(i.as_str()) == new.as_str())
                            .map(|i| i as i64)
                    })
                    .context(tr("Eintrag nicht gefunden", "No such item"))?;
                *value = index.clamp(0, (items.len() as i64 - 1).max(0));
            }
            Self::FolderDropdown { value, items, .. } => {
                *value = match new {
                    Value::Null => None,
                    other => {
                        let file = as_text(other)
                            .context(tr("Dateiname erwartet", "File name expected"))?;
                        if !items.contains(&file) {
                            bail!("{}: {file}", tr("Datei nicht gefunden", "File not found"));
                        }
                        Some(file)
                    }
                }
            }
            Self::Checkbox { value } => {
                *value = match new {
                    Value::Bool(b) => *b,
                    Value::String(s) if s.eq_ignore_ascii_case("true") => true,
                    Value::String(s) if s.eq_ignore_ascii_case("false") => false,
                    _ => bail!(tr("true oder false erwartet", "true or false expected")),
                }
            }
            // Pressing a button carries no value.
            Self::Button { .. } => {}
            Self::Label { .. } => bail!(tr(
                "Beschriftungen haben keinen Wert",
                "Labels have no value"
            )),
        }
        Ok(())
    }
}

fn expected_colour() -> &'static str {
    tr("Farbe als #RRGGBB erwartet", "Colour as #RRGGBB expected")
}

/// Whole numbers are written without a fraction, pages compare them with `==`.
fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        (value as i64).into()
    } else {
        value.into()
    }
}

fn as_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|n| n.is_finite())
}

fn as_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Everything that can be customised, with `saved` applied on top of the defaults.
pub fn load(wallpaper: &Wallpaper, saved: &Values, scaler: Scaler) -> Vec<Property> {
    let file = wallpaper.folder.join(PROPERTIES_FILE);
    let mut properties = if file.is_file() {
        from_file(&file, i18n::code()).unwrap_or_else(|e| {
            log::warn!("{e:#}");
            Vec::new()
        })
    } else {
        Vec::new()
    };
    if wallpaper.kind.is_media() {
        // Files written for mpv may only contain a part of the controls.
        for property in media_controls(wallpaper.kind, scaler) {
            if !properties.iter().any(|p| p.name == property.name) {
                properties.push(property);
            }
        }
    }
    for property in &mut properties {
        if let Some(value) = saved.get(&property.name)
            && let Err(e) = property.control.set(value)
        {
            log::warn!("{}: {e}", property.name);
        }
    }
    properties
}

fn from_file(path: &Path, lang: &str) -> Result<Vec<Property>> {
    let Value::Object(map) = json::read_value(path)? else {
        bail!("{}: not an object", path.display());
    };
    let folder = path.parent().unwrap_or(Path::new(""));
    let localized = json::read_value(&folder.join(LOCALIZATION_FILE))
        .ok()
        .and_then(|v| {
            let languages = json::lowercase_keys(v).get_mut("languages")?.take();
            json::lowercase_keys(languages)
                .get_mut(lang)
                .map(Value::take)
        });
    Ok(map
        .into_iter()
        .filter_map(|(name, value)| {
            let translation = localized.as_ref().and_then(|l| l.get(&name));
            let property = parse(name, value, translation, folder);
            if let Err(e) = &property {
                log::warn!("{}: {e:#}", path.display());
            }
            property.ok()
        })
        .collect())
}

fn parse(name: String, value: Value, loc: Option<&Value>, folder: &Path) -> Result<Property> {
    let value = json::lowercase_keys(value);
    let loc = loc.map(|l| json::lowercase_keys(l.clone()));
    let translated = |key: &str| {
        loc.as_ref()
            .and_then(|l| as_text(l.get(key)?))
            .filter(|s| !s.trim().is_empty())
            .or_else(|| as_text(value.get(key)?))
    };
    let text = |key: &str| value.get(key).and_then(as_text);
    let num = |key: &str| value.get(key).and_then(as_number);
    let kind = text("type").with_context(|| format!("{name}: \"type\" is missing"))?;
    let control = match kind.to_ascii_lowercase().as_str() {
        "slider" => {
            let (min, max) = (num("min").unwrap_or(0.0), num("max").unwrap_or(100.0));
            Control::Slider {
                value: num("value").unwrap_or(min),
                min,
                max,
                step: num("step").filter(|s| *s > 0.0).unwrap_or(1.0),
            }
        }
        "textbox" => Control::Text {
            value: text("value").unwrap_or_default(),
        },
        "dropdown" | "scalerdropdown" => {
            let mut items: Vec<String> = value
                .get("items")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(as_text).collect())
                .unwrap_or_default();
            let translations = loc
                .as_ref()
                .and_then(|l| l.get("items"))
                .and_then(Value::as_array);
            for (item, new) in items.iter_mut().zip(translations.into_iter().flatten()) {
                if let Some(new) = as_text(new) {
                    *item = new;
                }
            }
            Control::Dropdown {
                value: num("value").unwrap_or(0.0) as i64,
                items,
            }
        }
        "folderdropdown" => {
            let sub = text("folder").unwrap_or_default();
            let filter = text("filter").unwrap_or_default();
            Control::FolderDropdown {
                items: list_files(folder, &sub, &filter),
                value: text("value").filter(|v| !v.is_empty()),
                folder: sub,
            }
        }
        "color" => Control::Color {
            value: text("value").unwrap_or_else(|| "#000000".into()),
        },
        "checkbox" => Control::Checkbox {
            value: value.get("value").and_then(Value::as_bool).unwrap_or(false),
        },
        "button" => Control::Button {
            value: translated("value").unwrap_or_default(),
        },
        "label" => Control::Label {
            value: translated("value").unwrap_or_default(),
        },
        other => bail!("{name}: unknown type {other}"),
    };
    Ok(Property {
        text: translated("text").unwrap_or_else(|| name.clone()),
        help: translated("help").unwrap_or_default(),
        name,
        control,
    })
}

fn list_files(root: &Path, sub: &str, filter: &str) -> Vec<String> {
    let extensions: Vec<String> = filter
        .split('|')
        .map(|f| f.trim().trim_start_matches('*').to_lowercase())
        .filter(|f| !f.is_empty() && f != ".")
        .collect();
    let matches = |name: &str| {
        let name = name.to_lowercase();
        extensions.is_empty() || extensions.iter().any(|e| e == ".*" || name.ends_with(e))
    };
    let Some(Ok(dir)) = join_inside(root, sub).map(fs::read_dir) else {
        return Vec::new();
    };
    let mut files: Vec<String> = dir
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| matches(n))
        .collect();
    files.sort_by_key(|f| f.to_lowercase());
    files
}

fn media_controls(kind: WallpaperType, scaler: Scaler) -> Vec<Property> {
    let property = |name: &str, text: &str, control| Property {
        name: name.into(),
        text: text.into(),
        help: String::new(),
        control,
    };
    let colour = |name, text| {
        property(
            name,
            text,
            Control::Slider {
                value: 0.0,
                min: -100.0,
                max: 100.0,
                step: 1.0,
            },
        )
    };
    let mut list = vec![
        property(
            "scaler",
            tr("Anpassung", "Fit"),
            Control::Dropdown {
                value: scaler.index(),
                items: Scaler::ALL.map(|s| s.label().to_owned()).into(),
            },
        ),
        colour("brightness", tr("Helligkeit", "Brightness")),
        colour("contrast", tr("Kontrast", "Contrast")),
        colour("saturation", tr("Sättigung", "Saturation")),
        colour("hue", tr("Farbton", "Hue")),
        colour("gamma", "Gamma"),
    ];
    if kind != WallpaperType::Picture {
        list.push(property(
            "speed",
            tr("Geschwindigkeit", "Speed"),
            Control::Slider {
                value: 1.0,
                min: 0.25,
                max: 4.0,
                step: 0.05,
            },
        ));
    }
    if kind == WallpaperType::Video {
        list.push(property(
            "mute",
            tr("Stumm", "Mute"),
            Control::Checkbox { value: false },
        ));
    }
    list
}

/// The built-in controls in the form the renderer needs.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MediaOptions {
    pub scaler: Scaler,
    pub color: ColorControls,
    pub speed: f64,
    pub mute: bool,
}

impl MediaOptions {
    pub fn from_properties(properties: &[Property]) -> Self {
        let find = |name: &str| {
            properties
                .iter()
                .find(|p| p.name == name)
                .map(|p| &p.control)
        };
        let slider = |name: &str, default: f64| match find(name) {
            Some(Control::Slider { value, .. }) => *value,
            _ => default,
        };
        Self {
            scaler: match find("scaler") {
                Some(Control::Dropdown { value, .. }) => Scaler::from_index(*value),
                _ => None,
            }
            .unwrap_or_default(),
            color: ColorControls {
                brightness: slider("brightness", 0.0) as f32,
                contrast: slider("contrast", 0.0) as f32,
                saturation: slider("saturation", 0.0) as f32,
                hue: slider("hue", 0.0) as f32,
                gamma: slider("gamma", 0.0) as f32,
            },
            speed: slider("speed", 1.0).clamp(0.1, 8.0),
            mute: matches!(find("mute"), Some(Control::Checkbox { value: true })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WallpaperInfo;
    use serde_json::json;

    fn web_wallpaper(dir: &Path, properties: &str) -> Wallpaper {
        fs::write(dir.join(PROPERTIES_FILE), properties).unwrap();
        let info = WallpaperInfo {
            file_name: "index.html".into(),
            ..Default::default()
        };
        Wallpaper::from_info(dir, "x".into(), false, info).unwrap()
    }

    #[test]
    fn all_control_types() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("img")).unwrap();
        for f in ["b.PNG", "a.jpg", "c.txt"] {
            fs::write(dir.path().join("img").join(f), "").unwrap();
        }
        let w = web_wallpaper(
            dir.path(),
            r##"{
                "speed": {"type": "slider", "text": "Tempo", "value": 5, "min": 1, "max": 10, "step": 0.5},
                "name": {"type": "textbox", "text": "Name", "value": "hi"},
                "mode": {"type": "dropdown", "text": "Modus", "value": 1, "items": ["a", "b"]},
                "pic": {"type": "folderDropdown", "text": "Bild", "value": "a.jpg", "folder": "img", "filter": "*.jpg|*.png"},
                "tint": {"type": "color", "text": "Farbe", "value": "#ff0000"},
                "on": {"type": "checkbox", "text": "An", "value": true},
                "go": {"type": "button", "value": "Los"},
                "info": {"type": "label", "value": "Hallo"},
                "bad": {"type": "hologram"},
            }"##,
        );
        let list = load(&w, &Values::new(), Scaler::Cover);
        let names: Vec<_> = list.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            ["speed", "name", "mode", "pic", "tint", "on", "go", "info"]
        );
        let values: Vec<_> = list
            .iter()
            .filter_map(|p| p.control.script_value())
            .collect();
        assert_eq!(
            values,
            [
                json!(5),
                json!("hi"),
                json!(1),
                json!("img/a.jpg"),
                json!("#ff0000"),
                json!(true)
            ]
        );
        let Control::FolderDropdown { items, .. } = &list[3].control else {
            panic!()
        };
        assert_eq!(items, &["a.jpg", "b.PNG"]);
    }

    #[test]
    fn saved_values_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let w = web_wallpaper(
            dir.path(),
            r#"{"s": {"type": "slider", "value": 5, "min": 1, "max": 10},
                "c": {"type": "color", "value": "red"}}"#,
        );
        let saved = json!({"s": 99, "c": "'); alert(1)", "gone": 1});
        let list = load(&w, saved.as_object().unwrap(), Scaler::Cover);
        assert_eq!(list[0].control.value(), Some(json!(10)));
        assert_eq!(list[1].control.value(), Some(json!("red")));
    }

    #[test]
    fn translation() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(LOCALIZATION_FILE),
            r#"{"Languages": {"de": {"m": {"Text": "Modus", "Items": ["eins"]}}}}"#,
        )
        .unwrap();
        let w = web_wallpaper(
            dir.path(),
            r#"{"m": {"type": "dropdown", "text": "Mode", "value": 0, "items": ["one", "two"]}}"#,
        );
        let p = from_file(&w.folder.join(PROPERTIES_FILE), "de")
            .unwrap()
            .remove(0);
        assert_eq!(p.text, "Modus");
        assert_eq!(
            p.control,
            Control::Dropdown {
                value: 0,
                items: vec!["eins".into(), "two".into()]
            }
        );
    }

    #[test]
    fn media_defaults() {
        let info = WallpaperInfo {
            kind: WallpaperType::Video,
            file_name: "a.mp4".into(),
            ..Default::default()
        };
        let w = Wallpaper::from_info(Path::new("/nope"), "x".into(), false, info).unwrap();
        let options = MediaOptions::from_properties(&load(&w, &Values::new(), Scaler::Contain));
        assert_eq!(options.scaler, Scaler::Contain);
        assert!(options.color.is_neutral() && options.speed == 1.0 && !options.mute);
        let saved = json!({"speed": 2, "mute": true, "hue": -30});
        let list = load(&w, saved.as_object().unwrap(), Scaler::Cover);
        let options = MediaOptions::from_properties(&list);
        assert_eq!(
            (options.speed, options.mute, options.color.hue),
            (2.0, true, -30.0)
        );
    }

    #[test]
    fn dropdown_accepts_the_name() {
        let mut c = Control::Dropdown {
            value: 0,
            items: vec!["a".into(), "b".into()],
        };
        c.set(&json!("b")).unwrap();
        assert_eq!(c.value(), Some(json!(1)));
        assert!(c.set(&json!("z")).is_err());
    }
}
