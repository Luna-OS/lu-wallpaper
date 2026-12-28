//! What Windows has to know about the program: start menu, list of installed programs, autostart.

use super::files;
use anyhow::{Context, Result};
use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use lu_core::{APP_NAME, VERSION, ipc::Client, win};
use std::{
    fs::{self, File, OpenOptions},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HANDLE_FLAG_INHERIT, HWND, LPARAM, SetHandleInformation, WPARAM},
        Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute},
        Storage::FileSystem::{FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_DELETE, FILE_SHARE_READ},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, IPersistFile,
            },
            LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            Threading::CREATE_NO_WINDOW,
        },
        UI::{
            Shell::{
                FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs,
                FOLDERID_UserProgramFiles, IShellLinkW, KF_FLAG_CREATE, SHGetKnownFolderPath,
                ShellLink,
            },
            WindowsAndMessaging::{PostMessageW, WM_CLOSE},
        },
    },
    core::{GUID, Interface, PCWSTR, w},
};

const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Lu Wallpaper";
const SCREENSAVER: (&str, &str) = (r"Control Panel\Desktop", "SCRNSAVE.EXE");

pub struct Installed {
    pub folder: PathBuf,
    pub version: String,
}

pub fn installed() -> Option<Installed> {
    let folder = PathBuf::from(win::read_text(UNINSTALL_KEY, "InstallLocation")?);
    folder.join(files::WINDOW).is_file().then(|| Installed {
        folder,
        version: win::read_text(UNINSTALL_KEY, "DisplayVersion").unwrap_or_default(),
    })
}

/// The place for programs of a single user, nobody has to ask an administrator.
pub fn default_folder() -> Result<PathBuf> {
    let programs = known_folder(&FOLDERID_UserProgramFiles).or_else(|_| {
        Ok::<_, anyhow::Error>(known_folder(&FOLDERID_LocalAppData)?.join("Programs"))
    })?;
    Ok(programs.join(APP_NAME))
}

fn known_folder(id: &GUID) -> Result<PathBuf> {
    let path = unsafe { SHGetKnownFolderPath(id, KF_FLAG_CREATE, None) }?;
    let text = unsafe { path.to_string() };
    unsafe { CoTaskMemFree(Some(path.0.cast())) };
    Ok(PathBuf::from(text?))
}

/// Closes window and background process, the other way round the window would start it again.
pub fn close_programs() -> Result<()> {
    for _ in 0..50 {
        let Some(window) = win::find_window(APP_NAME, files::WINDOW) else {
            break;
        };
        let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        std::thread::sleep(Duration::from_millis(100));
    }
    Client::quit_running()
}

fn links() -> Result<[PathBuf; 2]> {
    let link = format!("{APP_NAME}.lnk");
    Ok([
        known_folder(&FOLDERID_Programs)?.join(&link),
        known_folder(&FOLDERID_Desktop)?.join(&link),
    ])
}

pub fn register(folder: &Path, desktop_icon: bool) -> Result<()> {
    let program = folder.join(files::DAEMON);
    let [start_menu, desktop] = links()?;
    create_link(&start_menu, &program)?;
    if desktop_icon {
        create_link(&desktop, &program)?;
    }

    let remove = format!("{} --uninstall", win::quoted(&folder.join(files::WINDOW)));
    let size: u64 = fs::read_dir(folder)?
        .flatten()
        .filter_map(|file| Some(file.metadata().ok()?.len()))
        .sum();
    for (name, value) in [
        ("DisplayName", APP_NAME),
        ("DisplayVersion", VERSION),
        ("Publisher", "Luna-OS"),
        ("DisplayIcon", &program.to_string_lossy()),
        ("InstallLocation", &folder.to_string_lossy()),
        ("UninstallString", &remove),
        ("QuietUninstallString", &format!("{remove} --silent")),
        ("URLInfoAbout", env!("CARGO_PKG_REPOSITORY")),
    ] {
        win::write_text(UNINSTALL_KEY, name, value)?;
    }
    for (name, value) in [
        ("EstimatedSize", (size / 1024) as u32),
        ("NoModify", 1),
        ("NoRepair", 1),
    ] {
        win::write_number(UNINSTALL_KEY, name, value)?;
    }
    Ok(())
}

pub fn unregister(folder: &Path) {
    for link in links().into_iter().flatten() {
        let _ = fs::remove_file(link);
    }
    // Both may belong to a copy of the program somewhere else.
    let ours = |command: Option<String>| {
        let folder = folder.to_string_lossy().to_lowercase();
        command.is_some_and(|c| c.to_lowercase().contains(&folder))
    };
    if ours(win::autostart()) {
        win::clear_autostart();
    }
    let (key, name) = SCREENSAVER;
    if ours(win::read_text(key, name)) {
        win::delete_value(key, name);
    }
    win::delete_key(UNINSTALL_KEY);
}

fn create_link(link: &Path, program: &Path) -> Result<()> {
    let (path, target) = (win::wide(link), win::wide(program));
    let folder = win::wide(program.parent().unwrap_or(program));
    unsafe {
        // Fails if the thread is already prepared.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shell.SetPath(win::pcwstr(&target))?;
        shell.SetWorkingDirectory(win::pcwstr(&folder))?;
        shell
            .cast::<IPersistFile>()?
            .Save(win::pcwstr(&path), true)
            .with_context(|| link.display().to_string())
    }
}

/// Round corners like any other window of Windows 11, older versions do not know them.
pub fn round_corners(window: &impl HasWindowHandle) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    if let RawWindowHandle::Win32(handle) = handle.as_raw() {
        let round = DWMWCP_ROUND;
        let _ = unsafe {
            DwmSetWindowAttribute(
                HWND(handle.hwnd.get() as _),
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const round).cast(),
                size_of_val(&round) as u32,
            )
        };
    }
}

/// The setup program runs in the folder for downloads, and Windows looks there first. Libraries
/// that are already loaded are not looked for again.
pub fn load_libraries() {
    for name in [
        w!("d3d12.dll"),
        w!("dxgi.dll"),
        w!("dxcore.dll"),
        w!("dcomp.dll"),
        w!("d3dcompiler_47.dll"),
    ] {
        let _ = unsafe { LoadLibraryExW(PCWSTR(name.0), None, LOAD_LIBRARY_SEARCH_SYSTEM32) };
    }
}

/// A running program cannot be deleted, so a copy outside of the folder does the work.
///
/// Windows deletes the copy as soon as nobody has it open any more. For that the copy and the last
/// program that it starts (`farewell`) inherit the open file. `rustup` does it the same way.
pub fn continue_outside(arguments: &[&str]) -> Result<()> {
    let own = std::env::current_exe()?;
    let folder = own.parent().context("folder")?;
    let copy = std::env::temp_dir().join(format!("lu-wallpaper-{}.exe", std::process::id()));
    fs::copy(&own, &copy)?;
    let file: File = OpenOptions::new()
        .read(true)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
        .open(&copy)?;
    unsafe {
        SetHandleInformation(
            HANDLE(file.as_raw_handle()),
            HANDLE_FLAG_INHERIT.0,
            HANDLE_FLAG_INHERIT,
        )
    }?;
    Command::new(&copy)
        .arg("--uninstall-from")
        .arg(folder)
        .args(arguments)
        // The current folder of a program cannot be deleted either.
        .current_dir(std::env::temp_dir())
        .spawn()?;
    Ok(())
}

/// Starts something that lives a little longer than this program.
pub fn farewell() {
    let _ = Command::new("ping")
        .args(["-n", "3", "127.0.0.1"])
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn();
}
