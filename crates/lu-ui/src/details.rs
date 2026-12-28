//! Right side: monitors and everything about the selected wallpaper.

use crate::{
    app::App,
    controls::{choice, kind_name, primary},
    theme,
};
use eframe::egui::{
    Align, Align2, Button, Color32, ComboBox, FontId, Id, Image, Key, Label, Layout, Pos2, Rect,
    RichText, ScrollArea, Sense, Slider, Stroke, StrokeKind, TextEdit, Ui, Vec2,
};
use lu_core::{
    Wallpaper,
    geometry::bounding_box,
    i18n::tr,
    ipc::{Request, State},
    playback::Playback,
    properties::{Control, Property, Values},
    settings::Arrangement,
};
use serde_json::{Value, json};

/// The properties that are being edited.
#[derive(Default)]
pub struct Details {
    /// Wallpaper and monitor they belong to.
    requested: Option<(String, Option<usize>)>,
    properties: Vec<Property>,
    loaded: bool,
}

impl Details {
    pub fn loaded(&mut self, id: String, monitor: Option<usize>, properties: Vec<Property>) {
        // The selection may have changed in the meantime.
        if self.requested == Some((id, monitor)) {
            self.properties = properties;
            self.loaded = true;
        }
    }

    pub fn reload(&mut self) {
        self.requested = None;
    }
}

impl App {
    pub fn details_panel(&mut self, ui: &mut Ui, state: &State) {
        if state.monitors.len() > 1 {
            self.monitors(ui, state);
            ui.separator();
        }
        let selected = self.selected.as_ref().and_then(|id| state.wallpaper(id));
        let Some(wallpaper) = selected else {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.35);
                ui.label(
                    RichText::new(tr("Wähl links ein Wallpaper aus", "Choose a wallpaper")).weak(),
                );
            });
            return;
        };
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // Keeps clear of the scroll bar.
            ui.set_max_width(ui.available_width() - 8.0);
            self.about(ui, state, wallpaper);
            self.customise(ui, wallpaper);
        });
    }

    // ---- Monitors ----------------------------------------------------------------------------

    fn monitors(&mut self, ui: &mut Ui, state: &State) {
        let mut arrangement = state.settings.arrangement;
        let options = [
            (Arrangement::Per, tr("Einzeln", "Separate")),
            (Arrangement::Span, tr("Über alle", "Span")),
            (Arrangement::Duplicate, tr("Überall gleich", "Duplicate")),
        ];
        if choice(ui, &mut arrangement, &options) {
            self.send(Request::PatchSettings {
                patch: json!({ "arrangement": arrangement }),
            });
        }

        // A small map of the monitors as they are arranged in Windows.
        let whole = bounding_box(state.monitors.iter().map(|m| &m.bounds));
        let (width, height) = (ui.available_width(), 120.0);
        let scale = (width / whole.w as f32).min(height / whole.h as f32);
        let size = Vec2::new(whole.w as f32, whole.h as f32) * scale;
        let (area, _) = ui.allocate_exact_size(Vec2::new(width, size.y), Sense::hover());
        let origin = area.min + Vec2::new((width - size.x) / 2.0, 0.0);
        let accent = theme::accent(ui.visuals().dark_mode);
        for m in &state.monitors {
            let b = m.bounds;
            let rect = Rect::from_min_size(
                origin + Vec2::new((b.x - whole.x) as f32, (b.y - whole.y) as f32) * scale,
                Vec2::new(b.w as f32, b.h as f32) * scale,
            )
            .shrink(2.0);
            let response = ui
                .interact(rect, Id::unique(("monitor", &m.id)), Sense::click())
                .on_hover_text(format!("{}\n{} × {}", m.name, b.w, b.h));
            ui.painter()
                .rect_filled(rect, 4.0, ui.visuals().widgets.inactive.bg_fill);
            let active = state.active_on(&m.id);
            let thumbnail = active
                .and_then(|a| state.wallpaper(&a.id))
                .and_then(|w| w.thumbnail.clone())
                .and_then(|t| self.thumbnails.get(&t).cloned());
            if let Some(texture) = thumbnail {
                // One wallpaper across everything: each monitor shows its part of it.
                let part = if arrangement == Arrangement::Span {
                    share(b, whole)
                } else {
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))
                };
                Image::new(&texture)
                    .uv(part)
                    .maintain_aspect_ratio(false)
                    .corner_radius(4.0)
                    .paint_at(ui, rect);
                ui.painter()
                    .rect_filled(rect, 4.0, Color32::from_black_alpha(70));
            }
            let chosen = !state.is_per_monitor() || self.monitor.is_none_or(|n| n == m.index);
            let stroke = if chosen {
                Stroke::new(2.0, accent)
            } else {
                Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color)
            };
            ui.painter()
                .rect_stroke(rect, 4.0, stroke, StrokeKind::Inside);
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                m.index,
                FontId::proportional(22.0),
                if active.is_some() {
                    Color32::WHITE
                } else {
                    ui.visuals().text_color()
                },
            );
            if response.clicked() && state.is_per_monitor() {
                // A second click selects all of them again.
                self.monitor = if self.monitor == Some(m.index) {
                    None
                } else {
                    Some(m.index)
                };
                if let (Some(_), Some(active)) = (self.monitor, active) {
                    self.selected = Some(active.id.clone());
                }
            }
        }
        if state.is_per_monitor() {
            let text = match self.monitor {
                Some(n) => format!("{} {n}", tr("Ausgewählt: Monitor", "Selected: monitor")),
                None => tr("Ausgewählt: alle Monitore", "Selected: all monitors").into(),
            };
            ui.label(RichText::new(text).small().weak());
        }
    }

    // ---- About the wallpaper -----------------------------------------------------------------

    fn about(&mut self, ui: &mut Ui, state: &State, w: &Wallpaper) {
        if let Some(texture) = w.thumbnail.as_deref().and_then(|t| self.thumbnails.get(t)) {
            let width = ui.available_width();
            ui.add(
                Image::new(texture)
                    .fit_to_exact_size(Vec2::new(width, width * 9.0 / 16.0))
                    .corner_radius(theme::ROUND),
            );
        }
        ui.add(Label::new(RichText::new(&w.title).size(18.0).strong()).wrap());
        let mut line = kind_name(w.kind).to_owned();
        if !w.author.is_empty() {
            line += &format!(" · {}", w.author);
        }
        if w.read_only {
            line += tr(" · aus Lively", " · from Lively");
        }
        ui.label(RichText::new(line).weak());
        if !w.desc.is_empty() {
            ui.add(Label::new(&w.desc).wrap());
        }
        if w.contact.starts_with("https://") || w.contact.starts_with("http://") {
            ui.hyperlink_to(tr("Webseite des Autors", "Author's website"), &w.contact);
        }

        let monitors: Vec<_> = state
            .monitors
            .iter()
            .filter(|m| !state.is_per_monitor() || self.monitor.is_none_or(|n| n == m.index))
            .collect();
        let running = |id: &str| state.active_on(id).filter(|a| a.id == w.id);
        let active = monitors.iter().find_map(|m| running(&m.id));
        if let Some(active) = active {
            if let Some(error) = &active.error {
                ui.colored_label(ui.visuals().error_fg_color, format!("⚠ {error}"));
            } else {
                let status = match (active.ready, active.playback) {
                    (false, _) => tr("Lädt …", "Loading …"),
                    (true, Playback::Playing) => tr("Läuft", "Playing"),
                    (true, Playback::Paused) => tr("Pausiert", "Paused"),
                    (true, Playback::Hidden) => tr("Verdeckt, schläft", "Covered, asleep"),
                };
                ui.label(RichText::new(status).color(theme::accent(ui.visuals().dark_mode)));
            }
        }
        let everywhere = monitors
            .iter()
            .all(|m| running(&m.id).is_some_and(|a| a.error.is_none()));
        let size = Vec2::new(ui.available_width(), 34.0);
        let close = Button::new(tr("Wallpaper schließen", "Close wallpaper"));
        if everywhere && active.is_some() {
            if ui.add_sized(size, close).clicked() {
                let monitor = self.monitor.filter(|_| state.is_per_monitor());
                self.send(Request::CloseWallpaper { monitor });
            }
        } else if primary(ui, tr("Als Wallpaper setzen", "Set as wallpaper"), size).clicked() {
            self.set_wallpaper(&w.id);
        }
    }

    // ---- Properties --------------------------------------------------------------------------

    fn customise(&mut self, ui: &mut Ui, w: &Wallpaper) {
        let wanted = (w.id.clone(), self.monitor);
        if self.details.requested.as_ref() != Some(&wanted) {
            self.send(Request::GetProperties {
                id: wanted.0.clone(),
                monitor: wanted.1,
            });
            self.details = Details {
                requested: Some(wanted.clone()),
                ..Details::default()
            };
        }
        if !self.details.loaded || self.details.properties.is_empty() {
            return;
        }
        ui.separator();
        let mut changes = Values::new();
        let mut reset = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Anpassen", "Customise")).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = Button::new(tr("↺ Standard", "↺ Defaults")).frame(false);
                let hint = tr("Auf Standard zurücksetzen", "Reset to defaults");
                reset = ui.add(button).on_hover_text(hint).clicked();
            });
        });
        for property in &mut self.details.properties {
            if let Some(value) = edit(ui, property) {
                changes.insert(property.name.clone(), value);
            }
        }
        let (id, monitor) = wanted;
        if reset {
            self.send(Request::ResetProperties { id, monitor });
        } else if !changes.is_empty() {
            self.send(Request::SetProperties {
                id,
                monitor,
                values: changes,
            });
        }
    }
}

/// Returns the new value if it was changed.
fn edit(ui: &mut Ui, property: &mut Property) -> Option<Value> {
    let Property {
        name,
        text,
        help,
        control,
    } = property;
    if !text.is_empty()
        && !matches!(
            control,
            Control::Checkbox { .. } | Control::Button { .. } | Control::Label { .. }
        )
    {
        let label = ui.label(text.as_str());
        if !help.is_empty() {
            label.on_hover_text(help.as_str());
        }
    }
    let changed = match control {
        Control::Slider {
            value,
            min,
            max,
            step,
        } => {
            ui.spacing_mut().slider_width = ui.available_width() - 76.0;
            let mut slider = Slider::new(value, *min..=*max);
            if *step > 0.0 {
                slider = slider.step_by(*step);
            }
            ui.add(slider).changed()
        }
        Control::Text { value } => {
            let id = Id::unique(("text", &*name));
            let edit = ui.add(
                TextEdit::singleline(value)
                    .id(id)
                    .desired_width(f32::INFINITY),
            );
            // Not after every single letter, it may be an address.
            edit.lost_focus() || (edit.has_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
        }
        Control::Dropdown { value, items } => {
            let old = *value;
            let current = usize::try_from(*value).ok().and_then(|i| items.get(i));
            ComboBox::from_id_salt(&*name)
                .width(ui.available_width())
                .selected_text(current.map_or("", String::as_str))
                .show_ui(ui, |ui| {
                    for (i, item) in items.iter().enumerate() {
                        ui.selectable_value(value, i as i64, item);
                    }
                });
            old != *value
        }
        Control::FolderDropdown { value, items, .. } => {
            let old = value.clone();
            ComboBox::from_id_salt(&*name)
                .width(ui.available_width())
                .selected_text(value.as_deref().unwrap_or("–"))
                .show_ui(ui, |ui| {
                    for item in items.iter() {
                        ui.selectable_value(value, Some(item.clone()), item);
                    }
                });
            old != *value
        }
        Control::Color { value } => {
            let parsed = Color32::from_hex(value).unwrap_or(Color32::WHITE);
            let mut rgb = [parsed.r(), parsed.g(), parsed.b()];
            let changed = ui.color_edit_button_srgb(&mut rgb).changed();
            if changed {
                *value = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
            }
            changed
        }
        Control::Checkbox { value } => {
            let response = ui.checkbox(value, text.as_str());
            let changed = response.changed();
            if !help.is_empty() {
                response.on_hover_text(help.as_str());
            }
            changed
        }
        Control::Button { value } => {
            return ui
                .button(value.as_str())
                .clicked()
                .then_some(Value::Bool(true));
        }
        Control::Label { value } => {
            ui.add(Label::new(RichText::new(value.as_str()).weak()).wrap());
            false
        }
    };
    changed.then(|| control.value()).flatten()
}

/// Which part of a picture across `whole` belongs to `monitor`, 0..1.
fn share(monitor: lu_core::Rect, whole: lu_core::Rect) -> Rect {
    let (w, h) = (whole.w.max(1) as f32, whole.h.max(1) as f32);
    Rect::from_min_size(
        Pos2::new(
            (monitor.x - whole.x) as f32 / w,
            (monitor.y - whole.y) as f32 / h,
        ),
        Vec2::new(monitor.w as f32 / w, monitor.h as f32 / h),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitors_share_a_picture() {
        // The second monitor is on the left, Windows gives it negative coordinates.
        let main = lu_core::Rect::new(0, 0, 1920, 1080);
        let left = lu_core::Rect::new(-1920, 0, 1920, 1080);
        let whole = bounding_box([&main, &left]);
        let part = |x, right| Rect::from_min_max(Pos2::new(x, 0.0), Pos2::new(right, 1.0));
        assert_eq!(share(left, whole), part(0.0, 0.5));
        assert_eq!(share(main, whole), part(0.5, 1.0));
        assert_eq!(share(main, main), part(0.0, 1.0));
    }
}
