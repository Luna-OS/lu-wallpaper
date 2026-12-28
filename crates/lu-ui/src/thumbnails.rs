//! Loads preview pictures in the background.

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

const SIZE: (u32, u32) = (480, 270);

pub struct Thumbnails {
    wanted: mpsc::Sender<PathBuf>,
    loaded: mpsc::Receiver<(PathBuf, Option<ColorImage>)>,
    /// `None` while loading or if the file is broken.
    pictures: HashMap<PathBuf, Option<TextureHandle>>,
}

impl Thumbnails {
    pub fn new(context: egui::Context) -> Self {
        let (wanted, queue) = mpsc::channel::<PathBuf>();
        let (sender, loaded) = mpsc::channel();
        thread::spawn(move || {
            for path in queue {
                let picture = load(&path);
                if sender.send((path, picture)).is_err() {
                    return;
                }
                context.request_repaint();
            }
        });
        Self {
            wanted,
            loaded,
            pictures: HashMap::new(),
        }
    }

    pub fn receive(&mut self, context: &egui::Context) {
        for (path, picture) in self.loaded.try_iter() {
            let texture = picture
                .map(|p| context.load_texture(path.to_string_lossy(), p, TextureOptions::LINEAR));
            self.pictures.insert(path, texture);
        }
    }

    pub fn get(&mut self, path: &Path) -> Option<&TextureHandle> {
        if !self.pictures.contains_key(path) {
            self.pictures.insert(path.to_owned(), None);
            let _ = self.wanted.send(path.to_owned());
        }
        self.pictures.get(path)?.as_ref()
    }

    /// Forgets pictures that no longer belong to a wallpaper.
    pub fn keep(&mut self, is_used: impl Fn(&Path) -> bool) {
        self.pictures.retain(|path, _| is_used(path));
    }
}

fn load(path: &Path) -> Option<ColorImage> {
    let image = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let filter = image::imageops::FilterType::Triangle;
    let image = image.resize_to_fill(SIZE.0, SIZE.1, filter).into_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, image.as_raw()))
}
