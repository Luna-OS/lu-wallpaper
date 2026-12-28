//! Small helpers around the Win32 API.

use std::{
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT},
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowThreadProcessId},
    },
    core::{BOOL, PCWSTR, PWSTR},
};

/// Zero terminated UTF-16.
pub fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

pub fn pcwstr(wide: &[u16]) -> PCWSTR {
    debug_assert_eq!(wide.last(), Some(&0));
    PCWSTR(wide.as_ptr())
}

/// Text up to the first zero.
pub fn from_wide(buffer: &[u16]) -> String {
    let len = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

pub fn rect(r: RECT) -> lu_core::Rect {
    lu_core::Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

pub fn process_id(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

/// Closes the handle when dropped.
pub struct Owned(pub HANDLE);

unsafe impl Send for Owned {}
unsafe impl Sync for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// File name of a program in lower case, empty if it is not accessible.
pub fn process_name(pid: u32) -> String {
    let query = || {
        let process =
            Owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?);
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(
                process.0,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut len,
            )
        }
        .ok()?;
        let path = PathBuf::from(from_wide(&buffer[..len as usize]));
        Some(path.file_name()?.to_string_lossy().to_lowercase())
    };
    query().unwrap_or_default()
}

/// Calls `f` for every top-level window from front to back until it returns false.
pub fn each_window(mut f: impl FnMut(HWND) -> bool) {
    unsafe extern "system" fn callback(hwnd: HWND, param: LPARAM) -> BOOL {
        let f = unsafe { &mut *(param.0 as *mut &mut dyn FnMut(HWND) -> bool) };
        f(hwnd).into()
    }
    let mut f: &mut dyn FnMut(HWND) -> bool = &mut f;
    // Stopping early is reported as an error, too.
    let _ = unsafe { EnumWindows(Some(callback), LPARAM(&raw mut f as isize)) };
}

/// A file that is shipped next to the program.
pub fn sibling(name: &str) -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?.with_file_name(name);
    path.is_file().then_some(path)
}

/// `"path with spaces"`
pub fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.display())
}
