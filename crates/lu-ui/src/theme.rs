//! Colours, spacing and fonts.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke,
    TextStyle, Theme, ThemePreference, Vec2, Visuals,
};
use lu_core::settings;
use std::sync::Arc;

pub const ROUND: CornerRadius = CornerRadius::same(8);

/// Violet like the evening sky of the icon.
pub fn accent(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(139, 108, 246)
    } else {
        Color32::from_rgb(109, 70, 220)
    }
}

pub fn init(context: &egui::Context) {
    context.set_fonts(fonts());
    for theme in [Theme::Dark, Theme::Light] {
        context.set_visuals_of(theme, visuals(theme == Theme::Dark));
    }
    context.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(12.0, 6.0);
        style.spacing.interact_size.y = 30.0;
        style.spacing.menu_margin = Margin::same(6);
        style.spacing.slider_width = 150.0;
        style.spacing.icon_width = 18.0;
        for (text, size) in [
            (TextStyle::Body, 14.0),
            (TextStyle::Button, 14.0),
            (TextStyle::Small, 12.0),
            (TextStyle::Heading, 20.0),
        ] {
            style.text_styles.insert(text, FontId::proportional(size));
        }
    });
}

pub fn apply(context: &egui::Context, theme: settings::Theme) {
    context.set_theme(match theme {
        settings::Theme::Auto => ThemePreference::System,
        settings::Theme::Dark => ThemePreference::Dark,
        settings::Theme::Light => ThemePreference::Light,
    });
}

/// The font of Windows if it is there, the built-in one otherwise.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let folder = std::env::var_os("WINDIR").map(|w| std::path::Path::new(&w).join("Fonts"));
    if let Some(data) = folder.and_then(|f| std::fs::read(f.join("segoeui.ttf")).ok()) {
        fonts
            .font_data
            .insert("segoe".into(), Arc::new(FontData::from_owned(data)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe".into());
    }
    fonts
}

fn visuals(dark: bool) -> Visuals {
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    let accent = accent(dark);
    let (background, surface, raised, hovered, line, text) = if dark {
        (
            Color32::from_rgb(20, 18, 28),
            Color32::from_rgb(28, 25, 39),
            Color32::from_rgb(42, 38, 58),
            Color32::from_rgb(55, 50, 76),
            Color32::from_rgb(52, 47, 71),
            Color32::from_rgb(233, 230, 243),
        )
    } else {
        (
            Color32::from_rgb(246, 244, 251),
            Color32::WHITE,
            Color32::from_rgb(236, 232, 247),
            Color32::from_rgb(224, 218, 243),
            Color32::from_rgb(220, 215, 234),
            Color32::from_rgb(35, 30, 51),
        )
    };
    v.panel_fill = background;
    v.window_fill = surface;
    v.faint_bg_color = surface;
    v.extreme_bg_color = if dark {
        Color32::from_rgb(14, 12, 20)
    } else {
        Color32::from_rgb(240, 237, 248)
    };
    v.window_stroke = Stroke::new(1.0, line);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = ROUND;
    v.hyperlink_color = accent;
    v.selection.bg_fill = accent.gamma_multiply(if dark { 0.55 } else { 0.30 });
    v.selection.stroke = Stroke::new(1.0, text);
    v.slider_trailing_fill = true;
    for (widget, fill) in [
        (&mut v.widgets.noninteractive, surface),
        (&mut v.widgets.inactive, raised),
        (&mut v.widgets.hovered, hovered),
        (&mut v.widgets.active, hovered),
        (&mut v.widgets.open, hovered),
    ] {
        widget.corner_radius = ROUND;
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::NONE;
        widget.fg_stroke = Stroke::new(1.0, text);
        widget.expansion = 0.0;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, line);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, accent);
    v
}
