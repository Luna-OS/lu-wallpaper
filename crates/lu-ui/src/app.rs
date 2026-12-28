//! State of the window and its frame: top bar, dialogs and messages.

use crate::{
    controls::primary,
    details::Details,
    link::{Incoming, Link},
    settings::SettingsPage,
    theme,
    thumbnails::Thumbnails,
};
use eframe::egui::{
    self, Align, Align2, Area, Button, CentralPanel, Color32, Context, CornerRadius, Frame, Id,
    Key, Layout, Margin, Modal, Order, Panel, RichText, Slider, Stroke, TextEdit, Ui, Vec2,
};
use lu_core::{
    APP_NAME, Settings, Wallpaper,
    i18n::{self, tr},
    ipc::{Amount, Request, Response, State, Target},
};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

const MESSAGE_TIME: Duration = Duration::from_secs(7);

pub enum Dialog {
    AddUrl(String),
    /// A package wants to start a program.
    AllowProgram {
        path: PathBuf,
        title: String,
    },
    Delete {
        id: String,
        title: String,
    },
}

struct Message {
    text: String,
    error: bool,
    since: Instant,
}

pub struct App {
    pub link: Link,
    pub state: Option<Arc<State>>,
    pub thumbnails: Thumbnails,
    pub search: String,
    /// Wallpaper whose details are shown.
    pub selected: Option<String>,
    /// Number of the monitor that is being set up, `None` = all.
    pub monitor: Option<usize>,
    pub dialog: Option<Dialog>,
    pub details: Details,
    settings_page: SettingsPage,
    show_settings: bool,
    lost: Option<String>,
    messages: Vec<Message>,
    picked_files: (mpsc::Sender<PathBuf>, mpsc::Receiver<PathBuf>),
    volume: Option<u8>,
}

impl App {
    pub fn new(context: &Context, settings: &Settings) -> Self {
        theme::init(context);
        theme::apply(context, settings.theme);
        Self {
            link: Link::new(context.clone()),
            state: None,
            thumbnails: Thumbnails::new(context.clone()),
            search: String::new(),
            selected: None,
            monitor: None,
            dialog: None,
            details: Details::default(),
            settings_page: SettingsPage::default(),
            show_settings: false,
            lost: None,
            messages: Vec::new(),
            picked_files: mpsc::channel(),
            volume: None,
        }
    }

    pub fn send(&self, request: Request) {
        self.link.send(request);
    }

    pub fn set_wallpaper(&self, id: &str) {
        self.send(Request::SetWallpaper {
            target: Target::Id(id.to_owned()),
            monitor: self.monitor,
        });
    }

    pub fn import(&self, path: PathBuf) {
        self.send(Request::Import {
            path,
            allow_programs: false,
        });
    }

    fn tell(&mut self, text: impl Into<String>, error: bool) {
        self.messages.push(Message {
            text: text.into(),
            error,
            since: Instant::now(),
        });
        // More than that would cover the window.
        let extra = self.messages.len().saturating_sub(4);
        self.messages.drain(..extra);
    }

    fn receive(&mut self, context: &Context) {
        for incoming in self.link.receive().collect::<Vec<_>>() {
            match incoming {
                Incoming::State(state) => self.new_state(context, *state),
                Incoming::Lost(reason) => self.lost = Some(reason),
                Incoming::Answer { request, response } => self.answered(request, response),
            }
        }
        self.thumbnails.receive(context);
        for path in self.picked_files.1.try_iter().collect::<Vec<_>>() {
            self.import(path);
        }
        let dropped = context.input(|i| i.raw.dropped_files.clone());
        for file in dropped {
            self.import(file.path().to_owned());
        }
    }

    fn new_state(&mut self, context: &Context, state: State) {
        let old = self.state.take();
        let settings = &state.settings;
        if old
            .as_ref()
            .is_none_or(|o| o.settings.language != settings.language)
        {
            i18n::set_language(settings.language);
        }
        if old
            .as_ref()
            .is_none_or(|o| o.settings.theme != settings.theme)
        {
            theme::apply(context, settings.theme);
        }
        if old.is_none() {
            // Start with what is on the main monitor.
            let primary = state.monitors.iter().find(|m| m.primary);
            self.monitor = primary
                .filter(|_| state.monitors.len() > 1)
                .map(|m| m.index);
            self.selected = primary
                .and_then(|m| state.active_on(&m.id))
                .map(|a| a.id.clone());
        }
        if !state.monitors.iter().any(|m| Some(m.index) == self.monitor) {
            self.monitor = None;
        }
        if !self
            .selected
            .as_ref()
            .is_some_and(|id| state.wallpaper(id).is_some())
        {
            self.selected = None;
        }
        self.thumbnails.keep(|path| {
            state
                .library
                .iter()
                .any(|w| w.thumbnail.as_deref() == Some(path))
        });
        self.lost = None;
        self.volume = None;
        self.state = Some(Arc::new(state));
    }

    fn answered(&mut self, request: Request, response: Response) {
        match (request, response) {
            (Request::GetProperties { id, monitor }, Response::Properties { properties }) => {
                self.details.loaded(id, monitor, properties);
            }
            (Request::ResetProperties { .. }, Response::Ok) => self.details.reload(),
            (Request::Import { .. } | Request::AddUrl { .. }, Response::Added { id }) => {
                self.search.clear();
                self.show_settings = false;
                self.selected = Some(id);
            }
            (Request::Import { path, .. }, Response::ConfirmProgram { title }) => {
                self.dialog = Some(Dialog::AllowProgram { path, title });
            }
            (Request::Export { path, .. }, Response::Ok) => {
                self.tell(
                    format!("{} {}", tr("Gespeichert:", "Saved:"), path.display()),
                    false,
                );
            }
            (_, Response::Error { message }) => self.tell(message, true),
            _ => {}
        }
    }

    /// Opens the file dialog of Windows on another thread.
    pub fn pick_files(&self, context: &Context) {
        let (sender, context) = (self.picked_files.0.clone(), context.clone());
        std::thread::spawn(move || {
            for path in pick_files() {
                let _ = sender.send(path);
            }
            context.request_repaint();
        });
    }

    pub fn export(&self, wallpaper: &Wallpaper) {
        // The background process does the work, only the dialog has to run here.
        let (id, title) = (wallpaper.id.clone(), wallpaper.title.clone());
        if let Some(path) = pick_target(&format!("{title}.zip")) {
            self.send(Request::Export { id, path });
        }
    }

    // ---- Drawing -----------------------------------------------------------------------------

    fn top_bar(&mut self, ui: &mut Ui, state: &State) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("🌙")
                    .size(20.0)
                    .color(theme::accent(ui.visuals().dark_mode)),
            );
            ui.label(RichText::new(APP_NAME).size(17.0).strong());
            ui.add_space(12.0);
            if self.show_settings {
                if ui.button(tr("⬅ Zurück", "⬅ Back")).clicked() {
                    self.show_settings = false;
                }
            } else {
                let hint = tr("🔍 Suchen", "🔍 Search");
                ui.add(
                    TextEdit::singleline(&mut self.search)
                        .hint_text(hint)
                        .desired_width(200.0)
                        .margin(Margin::symmetric(10, 7)),
                );
                ui.menu_button(tr("➕ Hinzufügen", "➕ Add"), |ui| {
                    if ui
                        .button(tr("📂 Datei oder Paket …", "📂 File or package …"))
                        .clicked()
                    {
                        self.pick_files(ui.ctx());
                    }
                    if ui.button(tr("🌐 Adresse …", "🌐 Address …")).clicked() {
                        self.dialog = Some(Dialog::AddUrl(String::new()));
                    }
                });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let gear = Button::new("⚙").selected(self.show_settings);
                if ui
                    .add(gear)
                    .on_hover_text(tr("Einstellungen", "Settings"))
                    .clicked()
                {
                    self.show_settings = !self.show_settings;
                }
                let (symbol, hint) = if state.paused {
                    ("▶", tr("Fortsetzen", "Resume"))
                } else {
                    ("⏸", tr("Alles pausieren", "Pause everything"))
                };
                if ui
                    .add(Button::new(symbol).selected(state.paused))
                    .on_hover_text(hint)
                    .clicked()
                {
                    self.send(Request::SetPaused {
                        paused: Some(!state.paused),
                    });
                }
                let mut volume = self.volume.unwrap_or(state.settings.volume);
                ui.spacing_mut().slider_width = 100.0;
                let slider = Slider::new(&mut volume, 0..=100).show_value(false);
                if ui
                    .add(slider)
                    .on_hover_text(format!("{volume} %"))
                    .changed()
                {
                    self.volume = Some(volume);
                    self.send(Request::SetVolume {
                        volume: Amount::To(volume.into()),
                    });
                }
                ui.label(if volume == 0 { "🔇" } else { "🔊" });
            });
        });
    }

    fn dialogs(&mut self, context: &Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let mut open = true;
        let frame = Frame::window(&context.global_style()).inner_margin(Margin::same(20));
        let modal = Modal::new(Id::unique("dialog")).frame(frame).show(context, |ui| {
            ui.set_width(400.0);
            let confirm = match &mut dialog {
                Dialog::AddUrl(address) => {
                    ui.heading(tr("Adresse hinzufügen", "Add an address"));
                    ui.label(tr(
                        "Webseite, YouTube-Video oder Shadertoy-Shader:",
                        "Web page, YouTube video or Shadertoy shader:",
                    ));
                    let edit = ui.add(
                        TextEdit::singleline(address)
                            .hint_text("https://")
                            .desired_width(f32::INFINITY)
                            .margin(Margin::symmetric(10, 7)),
                    );
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if !enter {
                        edit.request_focus();
                    }
                    if enter && !address.trim().is_empty() {
                        self.send(Request::AddUrl { url: address.clone() });
                        open = false;
                    }
                    tr("Hinzufügen", "Add")
                }
                Dialog::AllowProgram { title, .. } => {
                    ui.heading(tr("Das ist ein Programm", "This is a program"));
                    ui.label(
                        tr(
                            "„{}“ startet ein Programm auf deinem PC. Es darf dort alles, was du auch darfst. Füge es nur hinzu, wenn du der Quelle vertraust.",
                            "\"{}\" starts a program on your PC. It can do everything you can. Only add it if you trust the source.",
                        )
                        .replace("{}", title),
                    );
                    tr("Ich vertraue der Quelle", "I trust the source")
                }
                Dialog::Delete { title, .. } => {
                    ui.heading(tr("Wallpaper löschen?", "Delete wallpaper?"));
                    ui.label(
                        tr(
                            "„{}“ wird mit seinen Dateien aus der Bibliothek gelöscht.",
                            "\"{}\" and its files are deleted from the library.",
                        )
                        .replace("{}", title),
                    );
                    tr("Löschen", "Delete")
                }
            };
            ui.add_space(4.0);
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if primary(ui, confirm, Vec2::ZERO).clicked() {
                    self.send(match &dialog {
                        Dialog::AddUrl(url) => Request::AddUrl { url: url.clone() },
                        Dialog::AllowProgram { path, .. } => {
                            Request::Import { path: path.clone(), allow_programs: true }
                        }
                        Dialog::Delete { id, .. } => Request::Delete { id: id.clone() },
                    });
                    open = false;
                }
                if ui.button(tr("Abbrechen", "Cancel")).clicked() {
                    open = false;
                }
            });
        });
        if open && !modal.should_close() {
            self.dialog = Some(dialog);
        }
    }

    fn messages(&mut self, context: &Context) {
        self.messages.retain(|m| m.since.elapsed() < MESSAGE_TIME);
        if self.messages.is_empty() {
            return;
        }
        context.request_repaint_after(Duration::from_millis(500));
        let mut closed = None;
        Area::new(Id::unique("messages"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, [0.0, -16.0])
            .show(context, |ui| {
                for (i, message) in self.messages.iter().enumerate() {
                    let colour = if message.error {
                        ui.visuals().error_fg_color
                    } else {
                        theme::accent(ui.visuals().dark_mode)
                    };
                    Frame::popup(ui.style())
                        .stroke(Stroke::new(1.0, colour))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_max_width(520.0);
                            ui.horizontal_top(|ui| {
                                ui.label(
                                    RichText::new(if message.error { "⚠" } else { "✔" })
                                        .color(colour),
                                );
                                ui.label(&message.text);
                                if ui.small_button("✖").clicked() {
                                    closed = Some(i);
                                }
                            });
                        });
                }
            });
        if let Some(i) = closed {
            self.messages.remove(i);
        }
    }

    fn waiting(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.35);
            match &self.lost {
                Some(reason) => {
                    ui.heading(tr(
                        "Der Hintergrundprozess läuft nicht",
                        "The background process is not running",
                    ));
                    ui.label(RichText::new(reason).weak());
                    ui.add_space(8.0);
                    if primary(ui, tr("Starten", "Start"), Vec2::new(160.0, 34.0)).clicked() {
                        self.lost = None;
                        self.state = None;
                        self.link.subscribe();
                    }
                }
                None => {
                    ui.spinner();
                }
            }
        });
    }

    /// Shown while files are dragged over the window.
    fn drop_hint(context: &Context) {
        if context.input(|i| i.raw.hovered_files.is_empty()) {
            return;
        }
        let area = context.content_rect();
        let painter =
            context.layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("drop")));
        painter.rect_filled(area, 0.0, Color32::from_black_alpha(170));
        painter.rect_stroke(
            area.shrink(24.0),
            CornerRadius::same(16),
            Stroke::new(2.0, theme::accent(true)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            area.center(),
            Align2::CENTER_CENTER,
            tr("Zum Hinzufügen loslassen", "Drop to add"),
            egui::FontId::proportional(24.0),
            Color32::WHITE,
        );
    }
}

impl eframe::App for App {
    fn logic(&mut self, context: &Context, _: &mut eframe::Frame) {
        self.receive(context);
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let context = ui.ctx().clone();
        let margin = Margin::symmetric(16, 10);
        let state = self.state.clone().filter(|_| self.lost.is_none());
        let Some(state) = state else {
            CentralPanel::default().show(ui, |ui| self.waiting(ui));
            return;
        };
        let bar = Frame::side_top_panel(ui.style())
            .fill(ui.visuals().window_fill)
            .inner_margin(margin);
        Panel::top("bar")
            .frame(bar)
            .show(ui, |ui| self.top_bar(ui, &state));
        if self.dialog.is_none() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.show_settings = false;
        }
        if self.show_settings {
            CentralPanel::default().show(ui, |ui| {
                let requests = self.settings_page.show(ui, &state);
                requests.into_iter().for_each(|r| self.link.send(r));
            });
        } else {
            let side = Frame::side_top_panel(ui.style())
                .fill(ui.visuals().window_fill)
                .inner_margin(Margin::same(14));
            Panel::right("details")
                .frame(side)
                .resizable(false)
                .exact_size(330.0)
                .show(ui, |ui| self.details_panel(ui, &state));
            CentralPanel::default().show(ui, |ui| self.grid(ui, &state));
        }
        self.dialogs(&context);
        self.messages(&context);
        Self::drop_hint(&context);
    }
}

#[cfg(windows)]
fn pick_files() -> Vec<PathBuf> {
    rfd::FileDialog::new()
        .add_filter(
            tr("Alle Wallpaper", "All wallpapers"),
            &[
                "mp4", "mkv", "webm", "avi", "mov", "wmv", "m4v", "mpg", "mpeg", "ogv", "flv",
                "gif", "jpg", "jpeg", "jfif", "png", "bmp", "tif", "tiff", "webp", "html", "htm",
                "zip", "exe",
            ],
        )
        .add_filter(tr("Alle Dateien", "All files"), &["*"])
        .pick_files()
        .unwrap_or_default()
}

#[cfg(windows)]
fn pick_target(name: &str) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_file_name(name)
        .add_filter("ZIP", &["zip"])
        .save_file()
}

/// There is no dialog without extra dependencies. Drag and drop works.
#[cfg(not(windows))]
fn pick_files() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(not(windows))]
fn pick_target(name: &str) -> Option<PathBuf> {
    Some(std::env::temp_dir().join(name))
}
