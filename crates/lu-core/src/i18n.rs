//! German and English texts, written next to each other where they are used.

use crate::settings::Language;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static GERMAN: AtomicBool = AtomicBool::new(false);

/// Sets the language of the whole process.
pub fn set_language(language: Language) {
    let german = match language {
        Language::Auto => system_locale().to_ascii_lowercase().starts_with("de"),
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

#[cfg(windows)]
fn system_locale() -> String {
    // One function is not worth a dependency.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultLocaleName(name: *mut u16, len: i32) -> i32;
    }
    let mut buffer = [0u16; 85];
    let len = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..(len.max(1) - 1) as usize])
}

#[cfg(not(windows))]
fn system_locale() -> String {
    std::env::var("LANG").unwrap_or_default()
}
