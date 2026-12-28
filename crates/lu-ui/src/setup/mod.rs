//! Installs, updates and removes the program.
//!
//! The setup program is the ordinary program of the window with a package behind it (see `files`),
//! the same program without the package later takes care of the removal.

// Nothing is really installed on other systems.
#![cfg_attr(not(windows), allow(dead_code))]

mod files;
mod scene;
#[cfg(windows)]
mod system;
mod window;

use anyhow::{Result, anyhow};
use files::Package;
use lu_core::{Settings, paths::Paths};
use std::{ffi::OsString, path::PathBuf, process::ExitCode};

/// What there is to do.
#[derive(Clone)]
pub enum Job {
    Install(Install),
    Uninstall { folder: PathBuf, with_data: bool },
}

#[derive(Clone)]
pub struct Install {
    folder: PathBuf,
    /// Version that is replaced. Its owner has already made all decisions.
    previous: Option<String>,
    autostart: bool,
    desktop_icon: bool,
}

#[derive(Default)]
struct Arguments {
    silent: bool,
    no_autostart: bool,
    desktop_icon: bool,
    with_data: bool,
    uninstall: bool,
    /// Shows the window on systems for which there is no setup program.
    preview: bool,
    folder: Option<PathBuf>,
    uninstall_from: Option<PathBuf>,
}

impl Arguments {
    fn read(mut all: impl Iterator<Item = OsString>) -> Self {
        let mut arguments = Self::default();
        while let Some(argument) = all.next() {
            match argument.to_str() {
                Some("--silent") => arguments.silent = true,
                Some("--no-autostart") => arguments.no_autostart = true,
                Some("--desktop-icon") => arguments.desktop_icon = true,
                Some("--with-data") => arguments.with_data = true,
                Some("--uninstall") => arguments.uninstall = true,
                Some("--setup") => arguments.preview = cfg!(not(windows)),
                Some("--folder") => arguments.folder = all.next().map(PathBuf::from),
                Some("--uninstall-from") => {
                    arguments.uninstall_from = all.next().map(PathBuf::from)
                }
                _ => {}
            }
        }
        arguments
    }
}

/// `None` if this is an ordinary start of the program.
pub fn run(settings: &Settings) -> Option<ExitCode> {
    let arguments = Arguments::read(std::env::args_os().skip(1));
    let job = if let Some(folder) = arguments.uninstall_from {
        Job::Uninstall {
            folder,
            with_data: arguments.with_data,
        }
    } else if arguments.uninstall {
        return Some(finish(continue_outside(&arguments)));
    } else if arguments.preview || Package::open(&std::env::current_exe().ok()?).is_some() {
        match plan(&arguments, settings) {
            Ok(install) => Job::Install(install),
            Err(e) => return Some(finish(Err(e))),
        }
    } else {
        return None;
    };
    #[cfg(windows)]
    system::load_libraries();
    let uninstall = matches!(job, Job::Uninstall { .. });
    let result = if arguments.silent {
        job.run(&|_| ())
    } else {
        window::show(job.clone()).or_else(|e| without_window(&job, &e))
    };
    #[cfg(windows)]
    if uninstall {
        system::farewell();
    }
    let _ = uninstall;
    Some(finish(result))
}

fn finish(result: Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

fn plan(arguments: &Arguments, settings: &Settings) -> Result<Install> {
    #[cfg(windows)]
    let installed = system::installed().map(|i| (i.folder, i.version));
    #[cfg(not(windows))]
    let installed = std::env::var("LU_SETUP_PREVIOUS")
        .ok()
        .map(|version| (PathBuf::new(), version));
    let (folder, previous) = match (&arguments.folder, installed) {
        (Some(chosen), installed) => {
            let previous = installed.map(|(_, version)| version);
            (files::own_folder(chosen.clone()), previous)
        }
        (None, Some((folder, version))) => (folder, Some(version)),
        (None, None) => (default_folder()?, None),
    };
    // Somebody who already uses the program without an installation has decided, too.
    let used = Paths::new().settings().exists();
    Ok(Install {
        folder,
        previous,
        autostart: !arguments.no_autostart && (settings.autostart || !used),
        desktop_icon: arguments.desktop_icon,
    })
}

#[cfg(windows)]
impl Job {
    /// Reports how much is done, from 0 to 1.
    fn run(&self, progress: &dyn Fn(f32)) -> Result<()> {
        match self {
            Self::Install(install) => install.run(progress),
            Self::Uninstall { folder, with_data } => {
                system::close_programs()?;
                progress(0.3);
                files::remove(folder)?;
                system::unregister(folder);
                progress(0.7);
                if *with_data {
                    files::remove_data(Paths::new().root())?;
                }
                progress(1.0);
                Ok(())
            }
        }
    }
}

#[cfg(windows)]
impl Install {
    fn run(&self, progress: &dyn Fn(f32)) -> Result<()> {
        use lu_core::ipc::{Client, Request};

        let mut package =
            Package::open(&std::env::current_exe()?).ok_or_else(|| anyhow!("package"))?;
        let staging = files::staging(&self.folder)?;
        package.unpack(&staging, &|part| progress(0.6 * part))?;
        let was_running = Client::connect().is_ok();
        system::close_programs()?;
        progress(0.7);
        let exchanged = files::exchange(&staging, &self.folder);
        if exchanged.is_err() && was_running {
            let _ = Client::start(&self.folder);
        }
        exchanged?;
        progress(0.8);
        system::register(&self.folder, self.desktop_icon)?;
        progress(0.9);
        let mut client = Client::start(&self.folder)?;
        if self.previous.is_none() {
            client.call(&Request::PatchSettings {
                patch: serde_json::json!({ "autostart": self.autostart }),
            })?;
        }
        progress(1.0);
        Ok(())
    }
}

/// Nothing can be installed here, but the window can be tried out.
#[cfg(not(windows))]
impl Job {
    fn run(&self, progress: &dyn Fn(f32)) -> Result<()> {
        for i in 1..=10 {
            std::thread::sleep(std::time::Duration::from_millis(120));
            if i == 6 && std::env::var_os("LU_SETUP_FAIL").is_some() {
                return Err(anyhow!("lu-wallpaper.exe: Access is denied. (os error 5)"));
            }
            progress(i as f32 / 10.0);
        }
        Ok(())
    }
}

#[cfg(windows)]
fn default_folder() -> Result<PathBuf> {
    system::default_folder()
}

#[cfg(not(windows))]
fn default_folder() -> Result<PathBuf> {
    Ok(r"C:\Users\Name\AppData\Local\Programs\Lu Wallpaper".into())
}

#[cfg(windows)]
fn continue_outside(arguments: &Arguments) -> Result<()> {
    let mut others = Vec::new();
    if arguments.silent {
        others.push("--silent");
    }
    if arguments.with_data {
        others.push("--with-data");
    }
    system::continue_outside(&others)
}

#[cfg(not(windows))]
fn continue_outside(arguments: &Arguments) -> Result<()> {
    window::show(Job::Uninstall {
        folder: default_folder()?,
        with_data: arguments.with_data,
    })
}

/// The window needs Direct3D 12. Without it simple questions have to do.
#[cfg(windows)]
fn without_window(job: &Job, reason: &anyhow::Error) -> Result<()> {
    use lu_core::{APP_NAME, i18n::tr};
    use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

    let dialog = || MessageDialog::new().set_title(APP_NAME);
    let question = match job {
        Job::Install(_) => tr("Lu Wallpaper installieren?", "Install Lu Wallpaper?"),
        Job::Uninstall { .. } => tr("Lu Wallpaper entfernen?", "Remove Lu Wallpaper?"),
    };
    let answer = dialog()
        .set_description(format!("{question}\n\n({reason:#})"))
        .set_buttons(MessageButtons::YesNo)
        .show();
    if answer != MessageDialogResult::Yes {
        return Ok(());
    }
    let result = job.run(&|_| ());
    match &result {
        Ok(()) => dialog().set_description(tr("Fertig.", "Done.")).show(),
        Err(e) => dialog()
            .set_level(MessageLevel::Error)
            .set_description(format!("{e:#}"))
            .show(),
    };
    result
}

#[cfg(not(windows))]
fn without_window(_: &Job, reason: &anyhow::Error) -> Result<()> {
    Err(anyhow!("{reason:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(arguments: &[&str]) -> Arguments {
        Arguments::read(arguments.iter().map(OsString::from))
    }

    #[test]
    fn arguments() {
        let a = read(&["--silent", "--folder", r"D:\Apps", "--no-autostart"]);
        assert!(a.silent && a.no_autostart && !a.uninstall && !a.desktop_icon);
        assert_eq!(a.folder, Some(PathBuf::from(r"D:\Apps")));
        let a = read(&["--uninstall-from", "x y", "--with-data", "--silent"]);
        assert_eq!(a.uninstall_from, Some(PathBuf::from("x y")));
        assert!(a.with_data && a.silent);
        assert!(read(&["--folder"]).folder.is_none());
    }
}
