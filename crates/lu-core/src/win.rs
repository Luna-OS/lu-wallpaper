//! Small helpers around the Win32 API that several programs need.

use crate::{APP_NAME, ipc::BACKGROUND};
use anyhow::Result;
use std::{
    ffi::OsStr,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, LPARAM},
        System::{
            Registry::{
                HKEY_CURRENT_USER, REG_DWORD, REG_SZ, REG_VALUE_TYPE, RRF_RT_REG_SZ,
                RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW,
            },
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId},
    },
    core::{BOOL, PCWSTR, PWSTR},
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Zero terminated UTF-16.
pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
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

/// `"path with spaces"`
pub fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.display())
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

pub fn process_id(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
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

/// Window with this title that belongs to this program (file name in lower case).
pub fn find_window(title: &str, program: &str) -> Option<HWND> {
    let mut found = None;
    each_window(|hwnd| {
        let mut buffer = [0u16; 256];
        let len = unsafe { GetWindowTextW(hwnd, &mut buffer) }.max(0) as usize;
        if String::from_utf16_lossy(&buffer[..len]) == title
            && process_name(process_id(hwnd)) == program
        {
            found = Some(hwnd);
        }
        found.is_none()
    });
    found
}

/// Text from the registry of the current user.
pub fn read_text(key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut buffer = [0u16; 2048];
    let mut size = size_of_val(&buffer) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            pcwstr(&key),
            pcwstr(&name),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    Some(from_wide(&buffer))
}

pub fn write_text(key: &str, name: &str, value: impl AsRef<OsStr>) -> Result<()> {
    let value = wide(value);
    let bytes = unsafe { std::slice::from_raw_parts(value.as_ptr().cast(), value.len() * 2) };
    write_value(key, name, REG_SZ, bytes)
}

pub fn write_number(key: &str, name: &str, value: u32) -> Result<()> {
    write_value(key, name, REG_DWORD, &value.to_le_bytes())
}

fn write_value(key: &str, name: &str, kind: REG_VALUE_TYPE, bytes: &[u8]) -> Result<()> {
    let (key, name) = (wide(key), wide(name));
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            pcwstr(&key),
            pcwstr(&name),
            kind.0,
            Some(bytes.as_ptr().cast()),
            bytes.len() as u32,
        )
    }
    .ok()?;
    Ok(())
}

/// Fails if there is no such value, which is just as good.
pub fn delete_value(key: &str, name: &str) {
    let (key, name) = (wide(key), wide(name));
    let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, pcwstr(&key), pcwstr(&name)) };
}

pub fn delete_key(key: &str) {
    let key = wide(key);
    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, pcwstr(&key)) };
}

/// Starts this program together with Windows.
pub fn set_autostart(program: &Path) -> Result<()> {
    write_text(
        RUN_KEY,
        APP_NAME,
        format!("{} {BACKGROUND}", quoted(program)),
    )
}

/// The command that starts together with Windows.
pub fn autostart() -> Option<String> {
    read_text(RUN_KEY, APP_NAME)
}

pub fn clear_autostart() {
    delete_value(RUN_KEY, APP_NAME);
}
