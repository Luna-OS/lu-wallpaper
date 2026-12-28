//! Small helpers around the Win32 API.

pub use lu_core::win::{
    Owned, each_window, from_wide, pcwstr, process_id, process_name, quoted, wide,
};
use std::path::PathBuf;
use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::GetClassNameW,
};

pub fn rect(r: RECT) -> lu_core::Rect {
    lu_core::Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

/// A file that is shipped next to the program.
pub fn sibling(name: &str) -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?.with_file_name(name);
    path.is_file().then_some(path)
}
