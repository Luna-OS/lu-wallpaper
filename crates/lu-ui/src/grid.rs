//! The library.

use crate::{
    app::{App, Dialog},
    controls::{kind_name, primary},
    theme,
};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Id, Image, Key, Label, Rect, RichText, ScrollArea, Sense,
    Stroke, StrokeKind, Ui, UiBuilder, Vec2, text::LayoutJob,
};
use lu_core::{
    Wallpaper,
    i18n::tr,
    ipc::{Request, State},
};

const MIN_WIDTH: f32 = 200.0;
const GAP: f32 = 14.0;
const CAPTION: f32 = 30.0;

impl App {
    pub fn grid(&mut self, ui: &mut Ui, state: &State) {
        let search = self.search.trim().to_lowercase();
        let found: Vec<&Wallpaper> = state
            .library
            .iter()
            .filter(|w| {
                search.is_empty()
                    || [w.title.as_str(), &w.author, kind_name(w.kind)]
                        .iter()
                        .any(|text| text.to_lowercase().contains(&search))
            })
            .collect();
        if found.is_empty() {
            return self.empty(ui, !state.library.is_empty());
        }
        ScrollArea::vertical()
            .auto_shrink(false)
            .show_viewport(ui, |ui, visible| {
                let width = ui.available_width() - 6.0;
                let columns = ((width + GAP) / (MIN_WIDTH + GAP)).floor().max(1.0);
                let card_width = (width - GAP * (columns - 1.0)) / columns;
                let card = Vec2::new(card_width, (card_width * 9.0 / 16.0).round() + CAPTION);
                let row_height = card.y + GAP;
                let columns = columns as usize;
                let rows = found.len().div_ceil(columns);
                let origin = ui.max_rect().min;
                ui.set_height(rows as f32 * row_height);
                // Only what can be seen is drawn, so thousands of wallpapers are no problem.
                let first = (visible.top() / row_height).floor().max(0.0) as usize;
                let last = ((visible.bottom() / row_height).ceil() as usize).min(rows);
                for row in first..last {
                    for (column, wallpaper) in
                        found.iter().skip(row * columns).take(columns).enumerate()
                    {
                        let offset =
                            Vec2::new(column as f32 * (card.x + GAP), row as f32 * row_height);
                        self.card(
                            ui,
                            state,
                            wallpaper,
                            Rect::from_min_size(origin + offset, card),
                        );
                    }
                }
            });
    }

    fn empty(&mut self, ui: &mut Ui, searching: bool) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            if searching {
                ui.heading(tr("Nichts gefunden", "Nothing found"));
                return;
            }
            ui.label(RichText::new("🌙").size(48.0));
            ui.heading(tr("Noch keine Wallpaper", "No wallpapers yet"));
            ui.label(tr(
                "Zieh ein Video, GIF, Bild, eine HTML-Datei oder ein ZIP-Paket von Lively hier rein.",
                "Drop a video, GIF, picture, HTML file or a ZIP package of Lively here.",
            ));
            ui.add_space(8.0);
            if primary(ui, tr("Datei auswählen", "Choose a file"), Vec2::new(180.0, 34.0)).clicked() {
                self.pick_files(ui.ctx());
            }
        });
    }

    fn card(&mut self, ui: &mut Ui, state: &State, w: &Wallpaper, area: Rect) {
        let response = ui.interact(area, Id::unique(("card", &w.id)), Sense::click());
        let selected = self.selected.as_deref() == Some(w.id.as_str());
        let accent = theme::accent(ui.visuals().dark_mode);
        let picture = Rect::from_min_max(area.min, area.max - Vec2::new(0.0, CAPTION));

        ui.painter()
            .rect_filled(picture, theme::ROUND, ui.visuals().widgets.inactive.bg_fill);
        match w.thumbnail.as_deref().and_then(|t| self.thumbnails.get(t)) {
            Some(texture) => {
                Image::new(texture)
                    .corner_radius(theme::ROUND)
                    .maintain_aspect_ratio(false)
                    .paint_at(ui, picture);
            }
            None => {
                ui.painter().text(
                    picture.center(),
                    Align2::CENTER_CENTER,
                    kind_name(w.kind),
                    FontId::proportional(18.0),
                    ui.visuals().weak_text_color(),
                );
            }
        }

        let badge = |ui: &Ui, text: &str, right: bool, fill: Color32| {
            let text = ui.painter().layout_job(LayoutJob::simple_singleline(
                text.to_owned(),
                FontId::proportional(11.5),
                Color32::WHITE,
            ));
            let size = text.size() + Vec2::new(12.0, 5.0);
            let corner = if right {
                picture.right_top() + Vec2::new(-size.x - 6.0, 6.0)
            } else {
                picture.left_top() + Vec2::new(6.0, 6.0)
            };
            let rect = Rect::from_min_size(corner, size);
            ui.painter().rect_filled(rect, 6.0, fill);
            ui.painter()
                .galley(rect.min + Vec2::new(6.0, 2.5), text, Color32::WHITE);
        };
        badge(ui, kind_name(w.kind), true, Color32::from_black_alpha(150));
        let on: Vec<String> = state
            .monitors
            .iter()
            .filter(|m| state.active_on(&m.id).is_some_and(|a| a.id == w.id))
            .map(|m| m.index.to_string())
            .collect();
        if !on.is_empty() {
            let text = if state.monitors.len() > 1 {
                format!("▶ {}", on.join(" + "))
            } else {
                tr("▶ aktiv", "▶ active").to_owned()
            };
            badge(ui, &text, false, accent);
        }

        let stroke = if selected {
            Some(Stroke::new(2.5, accent))
        } else if response.hovered() || response.has_focus() {
            Some(Stroke::new(1.5, accent.gamma_multiply(0.7)))
        } else {
            None
        };
        if let Some(stroke) = stroke {
            ui.painter()
                .rect_stroke(picture, theme::ROUND, stroke, StrokeKind::Outside);
        }

        let caption = Rect::from_min_max(picture.left_bottom() + Vec2::new(2.0, 2.0), area.max);
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(caption)
                .layout(egui::Layout::left_to_right(Align::Center)),
            |ui| {
                let title = RichText::new(&w.title);
                ui.add(
                    Label::new(if selected { title.strong() } else { title })
                        .truncate()
                        .selectable(false),
                );
            },
        );

        if response.clicked() || response.secondary_clicked() {
            self.selected = Some(w.id.clone());
        }
        let enter = response.has_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if response.double_clicked() || enter {
            self.set_wallpaper(&w.id);
        }
        response.context_menu(|ui| self.card_menu(ui, state, w));
    }

    fn card_menu(&mut self, ui: &mut Ui, state: &State, w: &Wallpaper) {
        let set = |app: &Self, monitor| {
            app.send(Request::SetWallpaper {
                target: lu_core::ipc::Target::Id(w.id.clone()),
                monitor,
            });
        };
        if state.monitors.len() > 1 && state.is_per_monitor() {
            for m in &state.monitors {
                let text = format!("{} {}", tr("Auf Monitor", "On monitor"), m.index);
                if ui.button(text).clicked() {
                    set(self, Some(m.index));
                }
            }
            if ui
                .button(tr("Auf allen Monitoren", "On all monitors"))
                .clicked()
            {
                set(self, None);
            }
        } else if ui
            .button(tr("Als Wallpaper setzen", "Set as wallpaper"))
            .clicked()
        {
            set(self, None);
        }
        ui.separator();
        if ui.button(tr("Ordner öffnen", "Open folder")).clicked() {
            open_folder(&w.folder);
        }
        if ui
            .button(tr("Als Paket speichern …", "Save as package …"))
            .clicked()
        {
            self.export(w);
        }
        if !w.read_only && ui.button(tr("Löschen …", "Delete …")).clicked() {
            self.dialog = Some(Dialog::Delete {
                id: w.id.clone(),
                title: w.title.clone(),
            });
        }
    }
}

fn open_folder(folder: &std::path::Path) {
    let program = if cfg!(windows) {
        "explorer.exe"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program).arg(folder).spawn();
}
