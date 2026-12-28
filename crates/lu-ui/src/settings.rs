//! Settings page.

use crate::controls::{choice, dropdown};
use eframe::egui::{Frame, Margin, RichText, ScrollArea, Slider, TextEdit, Ui, UiBuilder, Vec2};
use lu_core::{
    Settings, VERSION,
    fit::Scaler,
    i18n::tr,
    ipc::{Request, State},
    settings::{InputForward, Language, PauseScope, Theme},
};
use serde_json::{Map, Value, json};

const WIDTH: f32 = 680.0;

#[derive(Default)]
pub struct SettingsPage {
    /// Text of the program list while it is being edited.
    apps: Option<String>,
    icons_hidden: bool,
}

impl SettingsPage {
    pub fn show(&mut self, ui: &mut Ui, state: &State) -> Vec<Request> {
        let mut requests = Vec::new();
        let mut s = state.settings.clone();
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // One column in the middle.
            let margin = ((ui.available_width() - WIDTH) / 2.0).max(0.0);
            let area = ui.max_rect().shrink2(Vec2::new(margin, 0.0));
            let mut column = ui.new_child(UiBuilder::new().max_rect(area));
            let ui_outside = ui;
            let ui = &mut column;
            section(ui, tr("Allgemein", "General"), |ui| {
                ui.checkbox(&mut s.autostart, tr("Mit Windows starten", "Start with Windows"));
                row(ui, tr("Sprache", "Language"), |ui| {
                    let options = [
                        (Language::Auto, tr("Wie Windows", "Like Windows")),
                        (Language::De, "Deutsch"),
                        (Language::En, "English"),
                    ];
                    choice(ui, &mut s.language, &options);
                });
                row(ui, tr("Aussehen", "Appearance"), |ui| {
                    let options = [
                        (Theme::Auto, tr("Wie Windows", "Like Windows")),
                        (Theme::Dark, tr("Dunkel", "Dark")),
                        (Theme::Light, tr("Hell", "Light")),
                    ];
                    choice(ui, &mut s.theme, &options);
                });
                row(ui, tr("Desktop-Symbole", "Desktop icons"), |ui| {
                    let mut hidden = self.icons_hidden;
                    let options = [(false, tr("Zeigen", "Show")), (true, tr("Verstecken", "Hide"))];
                    if choice(ui, &mut hidden, &options) {
                        self.icons_hidden = hidden;
                        requests.push(Request::SetDesktopIcons { visible: !hidden });
                    }
                });
            });

            section(ui, tr("Pausieren", "Pausing"), |ui| {
                hint(
                    ui,
                    tr(
                        "Pausierte Wallpaper brauchen keine Rechenzeit.",
                        "Paused wallpapers need no processing time.",
                    ),
                );
                ui.checkbox(&mut s.pause_covered, tr("Wenn ein Fenster den Desktop verdeckt", "When a window covers the desktop"));
                ui.checkbox(&mut s.pause_focused, tr("Wenn irgendein Programm im Vordergrund ist", "When any program is in front"));
                ui.checkbox(&mut s.pause_on_battery, tr("Im Akkubetrieb", "On battery"));
                ui.checkbox(&mut s.pause_on_battery_saver, tr("Im Energiesparmodus", "While the battery saver is on"));
                ui.checkbox(&mut s.pause_on_remote, tr("Bei Remotedesktop", "During remote desktop sessions"));
                row(ui, tr("Pausiert wird", "What pauses"), |ui| {
                    let options = [
                        (PauseScope::Monitor, tr("der verdeckte Monitor", "the covered monitor")),
                        (PauseScope::All, tr("alles", "everything")),
                    ];
                    choice(ui, &mut s.pause_scope, &options);
                });
                row(ui, tr("Bei diesen Programmen", "For these programs"), |ui| {
                    let mut text = self.apps.take().unwrap_or_else(|| s.pause_apps.join(", "));
                    let edit = ui.add(
                        TextEdit::singleline(&mut text)
                            .hint_text("spiel.exe, obs64.exe")
                            .desired_width(300.0)
                            .margin(Margin::symmetric(10, 7)),
                    );
                    if edit.lost_focus() {
                        s.pause_apps = text.split(',').map(|a| a.trim().to_owned()).collect();
                        // The server cleans up the names, so compare with the same rules.
                        s = s.clone().sanitized();
                    } else if edit.has_focus() {
                        self.apps = Some(text);
                    }
                });
            });

            section(ui, tr("Ton", "Sound"), |ui| {
                ui.checkbox(&mut s.audio_only_on_desktop, tr("Nur, wenn kein Programm im Vordergrund ist", "Only while no program is in front"));
                row(ui, tr("Ton von", "Sound from"), |ui| {
                    let mut options = vec![(None, tr("allen Monitoren", "all monitors").to_owned())];
                    options.extend(state.monitors.iter().map(|m| {
                        (Some(m.id.clone()), format!("{} {} ({})", tr("Monitor", "monitor"), m.index, m.name))
                    }));
                    dropdown(ui, "audio", &mut s.audio_monitor, &options);
                });
                row(ui, tr("Im Bildschirmschoner", "In the screen saver"), |ui| {
                    ui.add(Slider::new(&mut s.screensaver_volume, 0..=100).suffix(" %"));
                });
            });

            section(ui, tr("Bild", "Picture"), |ui| {
                row(ui, tr("Standard-Anpassung", "Default scaling"), |ui| {
                    let options: Vec<_> = [Scaler::Cover, Scaler::Contain, Scaler::Stretch, Scaler::None]
                        .into_iter()
                        .map(|s| (s, s.label()))
                        .collect();
                    choice(ui, &mut s.scaler, &options);
                });
                ui.checkbox(&mut s.hardware_decoding, tr("Videos mit der Grafikkarte dekodieren", "Decode videos with the graphics card"));
            });

            section(ui, tr("Interaktive Wallpaper", "Interactive wallpapers"), |ui| {
                row(ui, tr("Eingaben weitergeben", "Forward input"), |ui| {
                    let options = [
                        (InputForward::Off, tr("Aus", "Off")),
                        (InputForward::Mouse, tr("Maus", "Mouse")),
                        (InputForward::MouseKeyboard, tr("Maus + Tastatur", "Mouse + keyboard")),
                    ];
                    choice(ui, &mut s.input, &options);
                });
                ui.checkbox(&mut s.input_mouse_always, tr("Mausbewegungen auch über Fenstern", "Mouse movement over other windows, too"));
            });

            section(ui, tr("Bibliothek", "Library"), |ui| {
                ui.checkbox(&mut s.show_lively_library, tr("Auch die Wallpaper von Lively anzeigen", "Show the wallpapers of Lively, too"));
            });

            section(ui, tr("Bildschirmschoner", "Screen saver"), |ui| {
                hint(ui, tr(
                    "Rechtsklick auf „Lu Wallpaper.scr“ im Programmordner → Installieren. Danach lässt er sich in Windows auswählen.",
                    "Right-click \"Lu Wallpaper.scr\" in the program folder → Install. After that you can choose it in Windows.",
                ));
                if ui.button(tr("Ausprobieren", "Try it")).clicked() {
                    requests.push(Request::Screensaver);
                }
            });
            ui.label(RichText::new(format!("Lu Wallpaper {VERSION} · GPL-3.0")).small().weak());
            let used = ui.min_rect();
            ui_outside.advance_cursor_after_rect(used);
        });
        if let Some(patch) = difference(&state.settings, &s) {
            requests.push(Request::PatchSettings { patch });
        }
        requests
    }
}

/// Only what has changed.
fn difference(old: &Settings, new: &Settings) -> Option<Value> {
    let (Ok(Value::Object(old)), Ok(Value::Object(new))) =
        (serde_json::to_value(old), serde_json::to_value(new))
    else {
        return None;
    };
    let patch: Map<String, Value> = new
        .into_iter()
        .filter(|(k, v)| old.get(k) != Some(v))
        .collect();
    (!patch.is_empty()).then(|| json!(patch))
}

fn section(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) {
    Frame::group(ui.style())
        .fill(ui.visuals().window_fill)
        .inner_margin(Margin::same(16))
        .outer_margin(Margin {
            bottom: 4,
            ..Margin::ZERO
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).size(16.0).strong());
            content(ui);
        });
}

fn row(ui: &mut Ui, label: &str, content: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            [180.0, ui.spacing().interact_size.y].into(),
            eframe::egui::Layout::left_to_right(eframe::egui::Align::Center),
            |ui| {
                ui.set_min_width(180.0);
                ui.label(label);
            },
        );
        content(ui);
    });
}

fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).weak());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changes_are_sent() {
        let old = Settings::default();
        assert_eq!(difference(&old, &old), None);
        let new = Settings {
            volume: 3,
            autostart: true,
            ..old.clone()
        };
        assert_eq!(
            difference(&old, &new),
            Some(json!({ "autostart": true, "volume": 3 }))
        );
    }
}
