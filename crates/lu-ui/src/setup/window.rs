//! The window of the setup program. The moon shows the progress.

use super::{Install, Job, files, scene};
use crate::theme;
use anyhow::{Result, anyhow};
use eframe::egui::{
    self, Align, Color32, Context, CornerRadius, FontFamily, FontId, Id, Key, Layout, Rect,
    Response, RichText, Role, Sense, Shadow, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
    ViewportCommand, WidgetInfo, pos2, vec2,
};
use lu_core::{APP_NAME, VERSION, i18n::tr};
use std::{path::PathBuf, sync::mpsc, time::Instant};

const SIZE: Vec2 = vec2(880.0, 550.0);
/// Files are copied in no time. The moon takes at least this long to rise, in seconds.
const MOONRISE: f32 = 2.6;
const TEXT: Color32 = Color32::from_rgb(250, 247, 255);
const SOFT: Color32 = Color32::from_rgb(218, 208, 240);

enum Stage {
    Ready,
    /// How much is done, and the result as soon as there is one.
    Working(f32, Option<Result<(), String>>),
    Done,
    Failed(String),
}

enum Event {
    Progress(f32),
    Finished(Result<(), String>),
    Folder(PathBuf),
}

struct Window {
    job: Job,
    stage: Stage,
    since: Instant,
    started: Instant,
    last_frame: Instant,
    /// Follows the real progress slowly.
    shown: f32,
    scene: scene::Scene,
    events: (mpsc::Sender<Event>, mpsc::Receiver<Event>),
}

pub fn show(job: Job) -> Result<()> {
    let title = match job {
        Job::Install(_) => tr("Lu Wallpaper installieren", "Install Lu Wallpaper"),
        Job::Uninstall { .. } => tr("Lu Wallpaper entfernen", "Remove Lu Wallpaper"),
    };
    let viewport = egui::ViewportBuilder::default()
        .with_title(title)
        .with_app_id("lu-wallpaper-setup")
        .with_inner_size(SIZE)
        .with_resizable(false)
        .with_maximize_button(false)
        .with_decorations(false);
    eframe::run_native(
        title,
        crate::options(viewport),
        Box::new(move |cc| {
            theme::init(&cc.egui_ctx);
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            #[cfg(windows)]
            super::system::round_corners(cc);
            Ok(Box::new(Window {
                job,
                stage: Stage::Ready,
                since: Instant::now(),
                started: Instant::now(),
                last_frame: Instant::now(),
                shown: 0.0,
                scene: scene::Scene::new(),
                events: mpsc::channel(),
            }))
        }),
    )
    .map_err(|e| anyhow!("{e}"))
}

impl eframe::App for Window {
    fn logic(&mut self, context: &Context, _: &mut eframe::Frame) {
        for event in self.events.1.try_iter().collect::<Vec<_>>() {
            match (event, &mut self.stage, &mut self.job) {
                (Event::Progress(p), Stage::Working(done, _), _) => *done = p,
                (Event::Finished(r), Stage::Working(_, result), _) => *result = Some(r),
                (Event::Folder(folder), Stage::Ready, Job::Install(install)) => {
                    install.folder = files::own_folder(folder);
                }
                _ => {}
            }
        }
        let goal = match &self.stage {
            Stage::Ready | Stage::Failed(_) => 0.0,
            Stage::Working(done, _) => *done,
            Stage::Done => 1.0,
        };
        // The time of egui stands still when a slow computer takes long for a picture.
        let passed = std::mem::replace(&mut self.last_frame, Instant::now()).elapsed();
        self.shown = follow(self.shown, goal, passed.as_secs_f32());
        let next = match &self.stage {
            Stage::Working(_, Some(Ok(()))) if self.shown > 0.999 => Some(Stage::Done),
            Stage::Working(_, Some(Err(e))) => Some(Stage::Failed(e.clone())),
            _ => None,
        };
        if let Some(stage) = next {
            self.enter(stage);
        }
        let closing = context.input(|i| i.viewport().close_requested());
        if closing && matches!(self.stage, Stage::Working(..)) {
            context.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        // It is a living picture.
        context.request_repaint();
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let area = ui.ctx().content_rect();
        // Whatever is not a button moves the window.
        let background = ui.interact(area, Id::unique("background"), Sense::click_and_drag());
        if background.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let uninstall = matches!(self.job, Job::Uninstall { .. });
        let night = if uninstall {
            1.0 - self.shown
        } else {
            self.shown
        };
        let wishes = matches!(self.stage, Stage::Done) && !uninstall;
        let time = self.started.elapsed().as_secs_f32();
        self.scene.paint(ui.painter(), area, time, night, wishes);

        self.corner_buttons(ui, area);
        let small = FontId::proportional(12.0);
        ui.painter().text(
            area.left_bottom() + vec2(44.0, -24.0),
            egui::Align2::LEFT_CENTER,
            format!("Version {VERSION}"),
            small,
            SOFT.gamma_multiply(0.65),
        );

        // New text appears softly.
        let appeared = scene::smooth(self.since.elapsed().as_secs_f32() / 0.5);
        let place = Rect::from_min_max(
            area.min + vec2(44.0, 88.0 + 10.0 * (1.0 - appeared)),
            pos2(area.left() + area.width() * 0.56, area.bottom() - 50.0),
        );
        let mut content = ui.new_child(UiBuilder::new().max_rect(place));
        content.set_opacity(appeared);
        content.spacing_mut().item_spacing = vec2(8.0, 6.0);
        content.style_mut().interaction.selectable_labels = false;
        self.content(&mut content);
    }
}

impl Window {
    fn enter(&mut self, stage: Stage) {
        self.stage = stage;
        self.since = Instant::now();
    }

    fn start(&mut self, context: &Context) {
        self.enter(Stage::Working(0.0, None));
        let (job, sender, context) = (self.job.clone(), self.events.0.clone(), context.clone());
        std::thread::spawn(move || {
            let report = |part| {
                let _ = sender.send(Event::Progress(part));
            };
            let result = job.run(&report).map_err(|e| format!("{e:#}"));
            let _ = sender.send(Event::Finished(result));
            context.request_repaint();
        });
    }

    fn corner_buttons(&self, ui: &mut Ui, area: Rect) {
        if matches!(self.stage, Stage::Working(..)) {
            return;
        }
        let button = |ui: &mut Ui, number: f32, name: &str| {
            let center = area.right_top() + vec2(-28.0 - 38.0 * number, 28.0);
            let rect = Rect::from_center_size(center, Vec2::splat(32.0));
            let response = ui.interact(rect, Id::unique(name), Sense::click());
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
            let hover = ui.ctx().animate_bool(response.id, response.hovered());
            ui.painter().circle_filled(
                center,
                15.0,
                Color32::from_white_alpha((hover * 40.0) as u8),
            );
            (response, center, Stroke::new(1.4, SOFT))
        };
        let (close, center, stroke) = button(ui, 0.0, tr("Schließen", "Close"));
        for side in [-1.0, 1.0] {
            let arm = vec2(4.5, 4.5 * side);
            ui.painter()
                .line_segment([center - arm, center + arm], stroke);
        }
        let (minimize, center, stroke) = button(ui, 1.0, tr("Minimieren", "Minimise"));
        let arm = vec2(5.0, 0.0);
        ui.painter()
            .line_segment([center - arm, center + arm], stroke);
        if minimize.clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        if close.clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn content(&mut self, ui: &mut Ui) {
        match (&self.stage, &self.job) {
            (Stage::Ready, Job::Install(_)) => self.welcome(ui),
            (Stage::Ready, Job::Uninstall { .. }) => self.goodbye(ui),
            (Stage::Working(..), job) => {
                let text = match job {
                    Job::Install(_) => tr("Der Mond geht auf …", "The moon is rising …"),
                    Job::Uninstall { .. } => tr("Der Mond geht unter …", "The moon is setting …"),
                };
                title(ui, &format!("{:.0} %", self.shown * 100.0));
                subtitle(ui, text);
            }
            (Stage::Done, Job::Install(_)) => {
                title(ui, tr("Bereit.", "Ready."));
                subtitle(
                    ui,
                    tr(
                        "Lu Wallpaper läuft und wartet im Infobereich neben der Uhr. Zieh ein Video, ein GIF oder ein Bild ins Fenster, und dein Desktop lebt.",
                        "Lu Wallpaper is running and waits next to the clock. Drop a video, a GIF or a picture into the window and your desktop comes to life.",
                    ),
                );
                ui.add_space(26.0);
                if primary(ui, tr("Los geht’s", "Let’s go")) {
                    open_program();
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
            }
            (Stage::Done, Job::Uninstall { .. }) => {
                title(ui, tr("Gute Nacht.", "Good night."));
                subtitle(
                    ui,
                    tr(
                        "Lu Wallpaper ist entfernt. Danke, dass du es ausprobiert hast.",
                        "Lu Wallpaper has been removed. Thanks for trying it.",
                    ),
                );
                ui.add_space(26.0);
                if primary(ui, tr("Schließen", "Close")) {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
            }
            (Stage::Failed(reason), _) => {
                title(ui, tr("Das ging schief.", "That went wrong."));
                subtitle(ui, reason);
                ui.add_space(26.0);
                if primary(ui, tr("Nochmal versuchen", "Try again")) {
                    self.start(&ui.ctx().clone());
                }
            }
        }
    }

    fn welcome(&mut self, ui: &mut Ui) {
        let sender = self.events.0.clone();
        let Job::Install(install) = &mut self.job else {
            return;
        };
        title(ui, APP_NAME);
        let action = match &install.previous {
            None => {
                subtitle(
                    ui,
                    tr("Dein Desktop, aber lebendig.", "Your desktop, but alive."),
                );
                ui.add_space(22.0);
                switch(
                    ui,
                    &mut install.autostart,
                    tr("Mit Windows starten", "Start with Windows"),
                );
                switch(
                    ui,
                    &mut install.desktop_icon,
                    tr("Symbol auf dem Desktop", "Icon on the desktop"),
                );
                tr("Installieren", "Install").to_owned()
            }
            Some(version) if version == VERSION => {
                subtitle(
                    ui,
                    tr(
                        "Diese Version ist schon installiert. Du kannst sie reparieren, deine Wallpaper und Einstellungen bleiben.",
                        "This version is already installed. You can repair it, your wallpapers and settings stay.",
                    ),
                );
                tr("Reparieren", "Repair").to_owned()
            }
            Some(version) => {
                subtitle(
                    ui,
                    &tr(
                        "Version {} ist installiert. Deine Wallpaper und Einstellungen bleiben.",
                        "Version {} is installed. Your wallpapers and settings stay.",
                    )
                    .replace("{}", version),
                );
                format!("{} {VERSION}", tr("Aktualisieren auf", "Update to"))
            }
        };
        ui.add_space(20.0);
        let start = primary(ui, &action);
        ui.add_space(8.0);
        if install.previous.is_none() {
            folder(ui, install, sender);
        }
        if start {
            self.start(&ui.ctx().clone());
        }
    }

    fn goodbye(&mut self, ui: &mut Ui) {
        title(ui, tr("Schon müde?", "Tired already?"));
        subtitle(
            ui,
            tr(
                "Lu Wallpaper wird entfernt, dein normaler Hintergrund kommt zurück.",
                "Lu Wallpaper will be removed, your normal background comes back.",
            ),
        );
        ui.add_space(22.0);
        if let Job::Uninstall { with_data, .. } = &mut self.job {
            switch(
                ui,
                with_data,
                tr(
                    "Auch Bibliothek und Einstellungen löschen",
                    "Delete library and settings, too",
                ),
            );
        }
        ui.add_space(20.0);
        if primary(ui, tr("Entfernen", "Remove")) {
            self.start(&ui.ctx().clone());
        }
    }
}

/// Goes from `shown` towards `goal`, back twice as fast.
fn follow(shown: f32, goal: f32, seconds: f32) -> f32 {
    // Something else has kept the computer busy, do not jump.
    let step = seconds.min(0.5) / MOONRISE;
    shown + (goal - shown).clamp(-2.0 * step, step)
}

#[cfg_attr(not(windows), allow(unused_variables))]
fn folder(ui: &mut Ui, install: &Install, sender: mpsc::Sender<Event>) {
    ui.horizontal(|ui| {
        let small = |text: &str| RichText::new(text).size(12.5);
        let change = small(tr("Ändern", "Change")).color(TEXT).underline();
        // The link comes first in the line of space, the path gets what is left.
        let width = ui.available_width() - 60.0;
        ui.scope(|ui| {
            ui.set_max_width(width);
            let path =
                small(&install.folder.display().to_string()).color(TEXT.gamma_multiply(0.85));
            ui.add(egui::Label::new(path).truncate());
        });
        if ui
            .add(egui::Label::new(change).sense(Sense::click()))
            .clicked()
        {
            #[cfg(windows)]
            {
                let context = ui.ctx().clone();
                // Would block the window.
                std::thread::spawn(move || {
                    if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                        let _ = sender.send(Event::Folder(folder));
                        context.request_repaint();
                    }
                });
            }
        }
    });
}

fn open_program() {
    use lu_core::ipc::{Client, Request};
    if let Ok(mut client) = Client::connect() {
        let _ = client.request(&Request::ShowUi);
    }
}

fn title(ui: &mut Ui, text: &str) {
    let font = FontId::new(50.0, FontFamily::Name(theme::TITLE.into()));
    ui.label(RichText::new(text).font(font).color(TEXT));
}

fn subtitle(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(17.0).color(SOFT));
}

/// The one thing to do. Enter works as well.
fn primary(ui: &mut Ui, text: &str) -> bool {
    let font = FontId::new(17.0, FontFamily::Name(theme::TITLE.into()));
    let text_shape = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, Color32::WHITE);
    let size = vec2(text_shape.size().x + 68.0, 50.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, text));
    let hover = ui.ctx().animate_bool(response.id, response.hovered());
    let round = CornerRadius::same(25);
    let shadow = Shadow {
        offset: [0, 4],
        blur: (18.0 + 14.0 * hover) as u8,
        spread: (1.0 + 2.0 * hover) as u8,
        color: Color32::from_rgba_unmultiplied(150, 96, 255, (90.0 + 70.0 * hover) as u8),
    };
    let fill =
        Color32::from_rgb(124, 80, 240).lerp_to_gamma(Color32::from_rgb(150, 104, 255), hover);
    let rect = rect.expand(if response.is_pointer_button_down_on() {
        -1.0
    } else {
        hover
    });
    ui.painter().add(shadow.as_shape(rect, round));
    ui.painter().rect_filled(rect, round, fill);
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(3.0),
            28.0,
            Stroke::new(2.0, TEXT),
            StrokeKind::Middle,
        );
    }
    ui.painter().galley(
        rect.center() - text_shape.size() / 2.0,
        text_shape,
        Color32::WHITE,
    );
    let nothing_else = ui.memory(|m| m.focused().is_none());
    response.clicked() || (nothing_else && ui.input(|i| i.key_pressed(Key::Enter)))
}

fn switch(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let row = Layout::left_to_right(Align::Center);
    let label = RichText::new(text).size(15.0).color(TEXT);
    let mut response = ui
        .allocate_ui_with_layout(vec2(ui.available_width(), 32.0), row, |ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::hover());
            ui.add_space(4.0);
            let label = ui.label(label);
            let id = ui.scope_id().with(text);
            let response = ui.interact(rect.union(label.rect), id, Sense::click());
            let part = ui.ctx().animate_bool(id, *on);
            let off = Color32::from_white_alpha(46);
            let fill = off.lerp_to_gamma(Color32::from_rgb(140, 96, 255), part);
            ui.painter().rect_filled(rect, 11.0, fill);
            if response.has_focus() {
                let line = Stroke::new(1.5, TEXT);
                ui.painter()
                    .rect_stroke(rect.expand(3.0), 14.0, line, StrokeKind::Middle);
            }
            let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, part);
            ui.painter()
                .circle_filled(pos2(x, rect.center().y), 7.5, TEXT);
            response
        })
        .inner;
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::Switch, true, *on, text));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moonrise_takes_the_same_time_everywhere() {
        for frames_per_second in [3.0, 30.0, 144.0] {
            let frame = 1.0 / frames_per_second;
            let (mut shown, mut time) = (0.0, 0.0);
            while shown < 0.999 {
                shown = follow(shown, 1.0, frame);
                time += frame;
            }
            assert!((time - MOONRISE).abs() <= 1.01 * frame + 0.01, "{time}");
        }
        assert_eq!(follow(0.01, 0.0, 0.4), 0.0);
    }
}
