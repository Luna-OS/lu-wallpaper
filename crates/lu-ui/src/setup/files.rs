//! The files of an installation: take them out of the setup program, exchange them, remove them.

use anyhow::{Context, Result, bail};
use lu_core::{APP_NAME, i18n::tr};
use std::{
    fs::{self, File},
    io::{self, Cursor, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::Duration,
};
use zip::ZipArchive;

pub const DAEMON: &str = "lu-wallpaper.exe";
pub const WINDOW: &str = "lu-wallpaper-ui.exe";
/// Everything that belongs to the program. Nothing else is ever replaced or deleted.
const FILES: [&str; 6] = [
    DAEMON,
    WINDOW,
    "lu.exe",
    "Lu Wallpaper.scr",
    "README.md",
    "LICENSE",
];
/// What the program stores for a user, see `lu_core::paths`.
const DATA: [&str; 6] = [
    "Library",
    "Properties",
    "WebView2",
    "layout.json",
    "settings.json",
    "lu-wallpaper.log",
];

/// A setup program is the program of the window, followed by a zip with all other files, the
/// length of the zip (8 bytes, little endian) and this. `scripts/package.ps1` puts it together.
const MARK: &[u8; 8] = b"LuSetup1";

pub struct Package {
    window: Vec<u8>,
    others: ZipArchive<Cursor<Vec<u8>>>,
}

impl Package {
    /// `None` if nothing is appended to this program.
    pub fn open(program: &Path) -> Option<Self> {
        let mut file = File::open(program).ok()?;
        let end = file.seek(SeekFrom::End(-16)).ok()?;
        let mut tail = [0; 16];
        file.read_exact(&mut tail).ok()?;
        let (length, mark) = tail.split_at(8);
        if mark != MARK {
            return None;
        }
        let start = end.checked_sub(u64::from_le_bytes(length.try_into().ok()?))?;
        file.rewind().ok()?;
        let mut window = Vec::new();
        (&mut file).take(start).read_to_end(&mut window).ok()?;
        let mut others = Vec::new();
        file.take(end - start).read_to_end(&mut others).ok()?;
        Some(Self {
            window,
            others: ZipArchive::new(Cursor::new(others)).ok()?,
        })
    }

    /// Reports how much is done, from 0 to 1.
    pub fn unpack(&mut self, folder: &Path, progress: &dyn Fn(f32)) -> Result<()> {
        for (i, name) in FILES.iter().enumerate() {
            let target = folder.join(name);
            if *name == WINDOW {
                fs::write(target, &self.window)?;
            } else {
                let mut entry = self.others.by_name(name)?;
                io::copy(&mut entry, &mut File::create(target)?)?;
            }
            progress((i + 1) as f32 / FILES.len() as f32);
        }
        Ok(())
    }
}

/// The program always gets a folder of its own.
pub fn own_folder(chosen: PathBuf) -> PathBuf {
    if chosen.file_name().is_some_and(|name| name == APP_NAME) {
        chosen
    } else {
        chosen.join(APP_NAME)
    }
}

/// An empty folder for the new files, on the same drive as the old ones.
pub fn staging(folder: &Path) -> Result<PathBuf> {
    let staging = folder.join(".setup");
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    fs::create_dir_all(&staging).with_context(|| {
        format!(
            "{}: {}",
            folder.display(),
            tr("Ordner nicht beschreibbar", "cannot write to this folder")
        )
    })?;
    Ok(staging)
}

/// Puts new files in the place of the old ones, all of them or none.
///
/// The old files step aside first: Windows does not overwrite a running program, but renames it.
pub fn exchange(staging: &Path, folder: &Path) -> Result<()> {
    let mut done: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let result = FILES.iter().try_for_each(|name| -> Result<()> {
        let file = folder.join(name);
        let mut old = None;
        if file.exists() {
            let aside = free_name(folder, name)?;
            fs::rename(&file, &aside).with_context(|| file.display().to_string())?;
            old = Some(aside);
        }
        done.push((file.clone(), old));
        fs::rename(staging.join(name), &file).with_context(|| file.display().to_string())
    });
    if result.is_err() {
        for (file, old) in done.iter().rev() {
            let _ = fs::remove_file(file);
            if let Some(old) = old {
                let _ = fs::rename(old, file);
            }
        }
    }
    let _ = fs::remove_dir_all(staging);
    remove_old(folder);
    result
}

fn free_name(folder: &Path, name: &str) -> Result<PathBuf> {
    for i in 0..100 {
        let path = folder.join(format!("{name}.{i}.old"));
        // Left over if the program was still running after an earlier update.
        if !path.exists() || fs::remove_file(&path).is_ok() {
            return Ok(path);
        }
    }
    bail!("{name}.old")
}

fn remove_old(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".old") && FILES.iter().any(|f| name.starts_with(&format!("{f}."))) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Deletes the program. Files that somebody else has put into the folder stay.
pub fn remove(folder: &Path) -> Result<()> {
    remove_old(folder);
    for name in FILES {
        delete(&folder.join(name))?;
    }
    // Fails if there is something else in it.
    let _ = fs::remove_dir(folder);
    Ok(())
}

/// Deletes library, settings and everything else that the program has stored.
pub fn remove_data(folder: &Path) -> Result<()> {
    for name in DATA {
        delete(&folder.join(name))?;
    }
    let _ = fs::remove_dir(folder);
    Ok(())
}

/// Programs that have just been closed hold on to their files for a moment.
fn delete(path: &Path) -> Result<()> {
    let mut attempt = 0;
    loop {
        let result = if path.is_dir() {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        };
        match result {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(_) if attempt < 50 => attempt += 1,
            Err(e) => return Err(e).with_context(|| path.display().to_string()),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, io::Write};
    use tempfile::tempdir;
    use zip::{ZipWriter, write::SimpleFileOptions};

    /// Like `scripts/package.ps1`.
    fn setup_program(path: &Path, content: &str) {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for name in FILES.iter().filter(|n| **n != WINDOW) {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            write!(zip, "{content} {name}").unwrap();
        }
        let zip = zip.finish().unwrap().into_inner();
        let mut all = format!("{content} {WINDOW}").into_bytes();
        all.extend(&zip);
        all.extend((zip.len() as u64).to_le_bytes());
        all.extend(MARK);
        fs::write(path, all).unwrap();
    }

    fn install(setup: &Path, folder: &Path) -> Result<()> {
        let staging = staging(folder)?;
        Package::open(setup).unwrap().unpack(&staging, &|_| ())?;
        exchange(&staging, folder)
    }

    fn content(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn sorted(names: &[&str]) -> Vec<String> {
        let mut names: Vec<_> = names.iter().map(|n| n.to_string()).collect();
        names.sort();
        names
    }

    #[test]
    fn install_update_remove() {
        let dir = tempdir().unwrap();
        let (setup, folder) = (dir.path().join("setup.exe"), dir.path().join(APP_NAME));
        for content_ in ["first", "second"] {
            setup_program(&setup, content_);
            install(&setup, &folder).unwrap();
            assert_eq!(content(&folder), sorted(&FILES));
            for name in FILES {
                let text = fs::read_to_string(folder.join(name)).unwrap();
                assert_eq!(text, format!("{content_} {name}"));
            }
        }
        remove(&folder).unwrap();
        assert!(!folder.exists());
        // A second time does no harm.
        remove(&folder).unwrap();
    }

    #[test]
    fn progress_reaches_the_end() {
        let dir = tempdir().unwrap();
        let setup = dir.path().join("setup.exe");
        setup_program(&setup, "x");
        let last = Cell::new(0.0);
        let mut package = Package::open(&setup).unwrap();
        let report = |p| {
            assert!(p > last.get());
            last.set(p);
        };
        package.unpack(dir.path(), &report).unwrap();
        assert_eq!(last.get(), 1.0);
    }

    #[test]
    fn failed_update_keeps_the_old_version() {
        let dir = tempdir().unwrap();
        let (setup, folder) = (dir.path().join("setup.exe"), dir.path().join(APP_NAME));
        setup_program(&setup, "first");
        install(&setup, &folder).unwrap();
        setup_program(&setup, "second");
        let staging = staging(&folder).unwrap();
        let mut package = Package::open(&setup).unwrap();
        package.unpack(&staging, &|_| ()).unwrap();
        fs::remove_file(staging.join("Lu Wallpaper.scr")).unwrap();
        assert!(exchange(&staging, &folder).is_err());
        assert_eq!(content(&folder), sorted(&FILES));
        for name in FILES {
            let text = fs::read_to_string(folder.join(name)).unwrap();
            assert_eq!(text, format!("first {name}"));
        }
    }

    #[test]
    fn foreign_files_stay() {
        let dir = tempdir().unwrap();
        let (setup, folder) = (dir.path().join("setup.exe"), dir.path().join(APP_NAME));
        setup_program(&setup, "x");
        install(&setup, &folder).unwrap();
        fs::write(folder.join("holiday.mp4"), "mine").unwrap();
        fs::write(folder.join("thesis.old"), "mine").unwrap();
        remove(&folder).unwrap();
        assert_eq!(content(&folder), ["holiday.mp4", "thesis.old"]);

        let data = dir.path().join("data");
        fs::create_dir_all(data.join("Library/abc")).unwrap();
        fs::write(data.join("settings.json"), "{}").unwrap();
        fs::write(data.join("notes.txt"), "mine").unwrap();
        remove_data(&data).unwrap();
        assert_eq!(content(&data), ["notes.txt"]);
    }

    #[test]
    fn ordinary_programs_are_no_setup() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("program.exe");
        for bytes in [
            &b""[..],
            b"short",
            b"an ordinary program that is long enough",
            // The length points to a place before the start of the file.
            b"\xff\xff\xff\xff\xff\xff\xff\x7fLuSetup1",
            b"\x04\0\0\0\0\0\0\0LuSetup1",
            b"no zip\x06\0\0\0\0\0\0\0LuSetup1",
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(Package::open(&path).is_none());
        }
    }

    #[test]
    fn folder_of_its_own() {
        let games = PathBuf::from("Games");
        assert_eq!(own_folder(games.clone()), games.join(APP_NAME));
        assert_eq!(own_folder(games.join(APP_NAME)), games.join(APP_NAME));
    }
}
