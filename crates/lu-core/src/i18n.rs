//! German and English texts, written next to each other where they are used.

use crate::settings::Language;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static GERMAN: AtomicBool = AtomicBool::new(false);

/// Sets the language of the whole process. `system` is the locale of the system (`de-DE`).
pub fn set_language(language: Language, system: &str) {
    let german = match language {
        Language::Auto => system.to_ascii_lowercase().starts_with("de"),
        Language::De => true,
        Language::En => false,
    };
    GERMAN.store(german, Relaxed);
}

pub fn tr<'a>(de: &'a str, en: &'a str) -> &'a str {
    if GERMAN.load(Relaxed) { de } else { en }
}

/// Two letter code as used in `LivelyProperties.loc.json`.
pub fn code() -> &'static str {
    tr("de", "en")
}
