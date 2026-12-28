//! Widgets that are used in several places.

use crate::theme;
use eframe::egui::{Button, Color32, ComboBox, Response, RichText, Ui, Vec2};
use lu_core::{WallpaperType, i18n::tr};

/// The one button that matters most.
pub fn primary_button(ui: &mut Ui, text: &str) -> Response {
    let size = Vec2::new(ui.available_width(), 34.0);
    primary(ui, text, size)
}

pub fn primary(ui: &mut Ui, text: &str, size: Vec2) -> Response {
    let fill = theme::accent(ui.visuals().dark_mode);
    ui.add(
        Button::new(RichText::new(text).color(Color32::WHITE).strong())
            .fill(fill)
            .min_size(size),
    )
}

/// A few options next to each other. Returns true if the choice has changed.
pub fn choice<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (option, text) in options {
            changed |= ui.selectable_value(value, *option, *text).changed();
        }
    });
    changed
}

/// Drop-down list. Returns true if the choice has changed.
pub fn dropdown<T: PartialEq + Clone>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    options: &[(T, String)],
) -> bool {
    let current = options
        .iter()
        .find(|(v, _)| v == value)
        .map_or("", |(_, text)| text);
    let mut changed = false;
    ComboBox::from_id_salt(id)
        .selected_text(current)
        .width(200.0)
        .truncate()
        .show_ui(ui, |ui| {
            for (option, text) in options {
                changed |= ui.selectable_value(value, option.clone(), text).changed();
            }
        });
    changed
}

pub fn kind_name(kind: WallpaperType) -> &'static str {
    match kind {
        WallpaperType::Video => "Video",
        WallpaperType::Gif => "GIF",
        WallpaperType::Picture => tr("Bild", "Picture"),
        WallpaperType::Web => tr("Webseite", "Web page"),
        WallpaperType::WebAudio => tr("Webseite mit Ton", "Audio page"),
        WallpaperType::Url => "Online",
        WallpaperType::VideoStream => "Stream",
        WallpaperType::Unity | WallpaperType::UnityAudio => "Unity",
        WallpaperType::Godot => "Godot",
        WallpaperType::App | WallpaperType::Bizhawk => tr("Programm", "Program"),
    }
}
