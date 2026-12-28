//! Window of Lu Wallpaper. It only talks to the background process and can be closed at any time,
//! the wallpapers keep running without it.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod controls;
mod details;
mod grid;
mod link;
mod settings;
mod setup;
mod theme;
mod thumbnails;

use eframe::egui;
use lu_core::{APP_NAME, Settings, i18n, paths::Paths};
use std::{process::ExitCode, sync::Arc};

fn main() -> ExitCode {
    let settings = Settings::load(&Paths::new());
    i18n::set_language(settings.language);
    if let Some(code) = setup::run(&settings) {
        return code;
    }
    let viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_app_id("lu-wallpaper")
        .with_inner_size([1120.0, 720.0])
        .with_min_inner_size([760.0, 480.0]);
    let result = eframe::run_native(
        APP_NAME,
        options(viewport),
        Box::new(move |cc| Ok(Box::new(app::App::new(&cc.egui_ctx, &settings)))),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn options(mut viewport: egui::ViewportBuilder) -> eframe::NativeOptions {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/icon.png"));
    if let Ok(icon) = icon {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let mut options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        // Do not wake up the big graphics card for a list of pictures.
        setup.power_preference = wgpu::PowerPreference::LowPower;
    }
    options
}
