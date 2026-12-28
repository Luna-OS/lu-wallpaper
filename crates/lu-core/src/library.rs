//! The wallpaper library: one folder per wallpaper, same layout as Lively.

use crate::{
    i18n::tr,
    model::{INFO_FILE, Wallpaper, WallpaperInfo, WallpaperType, join_inside},
    url,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::{
    fs,
    hash::{BuildHasher, RandomState},
    io::{self, Read},
    path::{Path, PathBuf},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

pub const GENERATED_THUMBNAIL: &str = "lu-thumbnail.jpg";
const THUMBNAIL_SIZE: (u32, u32) = (480, 270);
/// Upper limit for an unpacked archive, protects against zip bombs.
const MAX_UNPACKED: u64 = 8 * 1024 * 1024 * 1024;
const LIVELY_PREFIX: &str = "lively:";

#[derive(Debug, Default)]
pub struct Library {
    root: PathBuf,
    lively: Option<PathBuf>,
    wallpapers: Vec<Wallpaper>,
}

impl Library {
    pub fn open(root: PathBuf, lively: Option<PathBuf>) -> Self {
        let mut library = Self {
            root,
            lively,
            wallpapers: Vec::new(),
        };
        library.rescan();
        library
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn wallpapers(&self) -> &[Wallpaper] {
        &self.wallpapers
    }

    pub fn get(&self, id: &str) -> Option<&Wallpaper> {
        self.wallpapers.iter().find(|w| w.id == id)
    }

    /// Finds the entry of a file or address that was added before.
    pub fn find_source(&self, source: &str) -> Option<&Wallpaper> {
        self.wallpapers.iter().find(|w| w.source == source)
    }

    pub fn rescan(&mut self) {
        self.wallpapers = scan(&self.root, "", false);
        if let Some(lively) = self.lively.as_ref().filter(|l| **l != self.root) {
            self.wallpapers.extend(scan(lively, LIVELY_PREFIX, true));
        }
        self.wallpapers
            .sort_by_cached_key(|w| (w.title.to_lowercase(), w.id.clone()));
    }

    /// Deletes the wallpaper folder. Original media files outside of the library stay.
    pub fn delete(&mut self, id: &str) -> Result<()> {
        let wallpaper = self.get(id).with_context(not_found)?;
        ensure!(
            !wallpaper.read_only && wallpaper.folder.parent() == Some(&self.root),
            "{}",
            tr(
                "Gehört zu Lively und wird nicht gelöscht",
                "Belongs to Lively and is not deleted"
            )
        );
        fs::remove_dir_all(&wallpaper.folder)?;
        self.rescan();
        Ok(())
    }
}

pub fn not_found() -> &'static str {
    tr("Wallpaper nicht gefunden", "Wallpaper not found")
}

fn scan(root: &Path, prefix: &str, read_only: bool) -> Vec<Wallpaper> {
    let Ok(dir) = fs::read_dir(root) else {
        return Vec::new();
    };
    dir.flatten()
        .filter(|e| e.path().join(INFO_FILE).is_file())
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            // Unfinished import.
            if name.starts_with('.') {
                return None;
            }
            Wallpaper::load(&e.path(), format!("{prefix}{name}"), read_only)
                .inspect_err(|err| log::warn!("{}: {err:#}", e.path().display()))
                .ok()
        })
        .collect()
}

/// Folder that only becomes visible in the library once it is complete.
struct Staging {
    path: PathBuf,
    target: PathBuf,
}

impl Staging {
    fn new(root: &Path) -> Result<Self> {
        let name = format!(
            "{:016x}",
            RandomState::new().hash_one(std::time::SystemTime::now())
        );
        let path = root.join(format!(".{name}"));
        fs::create_dir_all(&path).with_context(|| {
            format!(
                "{}: {}",
                root.display(),
                tr("nicht schreibbar", "cannot be written")
            )
        })?;
        Ok(Self {
            path,
            target: root.join(name),
        })
    }

    /// Returns the id of the new wallpaper.
    fn finish(self) -> Result<String> {
        fs::rename(&self.path, &self.target)?;
        Ok(self
            .target
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        // Already gone after `finish`.
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Debug)]
pub enum ImportError {
    /// The package starts a program, the user has to agree first.
    ContainsProgram(String),
    Other(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for ImportError {
    fn from(e: E) -> Self {
        Self::Other(e.into())
    }
}

/// Creates a thumbnail for a file type the `image` crate cannot read.
pub type Thumbnailer<'a> = &'a dyn Fn(&Path, &Path) -> Result<()>;

/// Adds a media file, a Lively package (.zip) or an unpacked Lively folder.
pub fn import(
    root: &Path,
    path: &Path,
    allow_programs: bool,
    thumbnailer: Thumbnailer,
) -> Result<String, ImportError> {
    if path.is_dir() {
        return import_folder(root, path, allow_programs);
    }
    ensure_file(path)?;
    if path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case(INFO_FILE))
    {
        return import_folder(root, path.parent().unwrap_or(path), allow_programs);
    }
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
    {
        return import_zip(root, path, allow_programs);
    }
    let kind = WallpaperType::from_path(path).with_context(|| {
        format!(
            "{}: {}",
            tr("Dateityp wird nicht unterstützt", "Unsupported file type"),
            path.display()
        )
    })?;
    if kind.is_program() && !allow_programs {
        return Err(ImportError::ContainsProgram(path.display().to_string()));
    }
    // `canonicalize` would return a \\?\ path on Windows that many programs do not understand.
    let path = std::path::absolute(path)?;
    let staging = Staging::new(root)?;
    let info = WallpaperInfo {
        app_version: crate::VERSION.into(),
        title: path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        kind,
        file_name: path.to_string_lossy().into_owned(),
        is_absolute_path: true,
        ..Default::default()
    };
    info.save(&staging.path)?;
    let thumbnail = staging.path.join(GENERATED_THUMBNAIL);
    let created = match kind {
        WallpaperType::Picture | WallpaperType::Gif => image_thumbnail(&path, &thumbnail),
        _ => thumbnailer(&path, &thumbnail),
    };
    match (created, kind) {
        // An unreadable picture would stay black as wallpaper, too.
        (Err(e), WallpaperType::Picture | WallpaperType::Gif) => return Err(e.into()),
        (Err(e), _) => log::warn!("thumbnail of {}: {e:#}", path.display()),
        _ => {}
    }
    Ok(staging.finish()?)
}

fn ensure_file(path: &Path) -> Result<()> {
    ensure!(
        path.is_file(),
        "{}: {}",
        tr("Datei nicht gefunden", "File not found"),
        path.display()
    );
    Ok(())
}

pub fn add_url(root: &Path, address: &str) -> Result<String> {
    let address = url::normalize(address).with_context(|| {
        tr(
            "Das ist keine gültige Adresse",
            "This is not a valid address",
        )
    })?;
    let title = match url::classify(&address) {
        url::WebContent::Shadertoy(id) => format!("Shadertoy {id}"),
        url::WebContent::YouTube(id) => format!("YouTube {id}"),
        url::WebContent::Generic(a) => url::host(&a).trim_start_matches("www.").to_owned(),
    };
    let staging = Staging::new(root)?;
    WallpaperInfo {
        app_version: crate::VERSION.into(),
        title,
        kind: WallpaperType::Url,
        contact: address.clone(),
        file_name: address,
        ..Default::default()
    }
    .save(&staging.path)?;
    staging.finish()
}

/// A package from somebody else must be self-contained and must not point at files of this PC.
fn check_package(folder: &Path, allow_programs: bool) -> Result<(), ImportError> {
    let info = WallpaperInfo::load(folder)?;
    if info.is_absolute_path {
        return Err(anyhow!(tr(
            "Das Paket enthält das Wallpaper selbst nicht, nur einen Verweis darauf",
            "The package only contains a reference to the wallpaper, not the wallpaper itself"
        ))
        .into());
    }
    let title = info.title.clone();
    let wallpaper = Wallpaper::from_info(folder, String::new(), false, info)?;
    if !wallpaper.kind.is_online() {
        ensure_file(Path::new(&wallpaper.source))?;
    }
    if wallpaper.kind.is_program() && !allow_programs {
        return Err(ImportError::ContainsProgram(title));
    }
    Ok(())
}

fn import_folder(root: &Path, folder: &Path, allow_programs: bool) -> Result<String, ImportError> {
    if !folder.join(INFO_FILE).is_file() {
        return Err(anyhow!("{} {}", folder.display(), no_info()).into());
    }
    check_package(folder, allow_programs)?;
    let staging = Staging::new(root)?;
    copy_dir(folder, &staging.path, 0)?;
    Ok(staging.finish()?)
}

fn no_info() -> &'static str {
    tr(
        "enthält keine LivelyInfo.json",
        "does not contain a LivelyInfo.json",
    )
}

fn copy_dir(from: &Path, to: &Path, depth: u32) -> Result<()> {
    ensure!(depth < 32, "too many nested folders");
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        // Links are skipped on purpose, they could point anywhere.
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_dir(&entry.path(), &target, depth + 1)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn import_zip(root: &Path, path: &Path, allow_programs: bool) -> Result<String, ImportError> {
    let file = io::BufReader::new(fs::File::open(path)?);
    let mut zip = ZipArchive::new(file).with_context(|| {
        format!(
            "{}: {}",
            path.display(),
            tr("kein gültiges Zip", "not a valid zip")
        )
    })?;
    // Some authors zip the folder instead of its contents.
    let prefix = zip
        .file_names()
        .filter_map(|n| {
            let n = n.ok()?.replace('\\', "/");
            let cut = n.len().checked_sub(INFO_FILE.len())?;
            let (dir, name) = (n.get(..cut)?, n.get(cut..)?);
            (name.eq_ignore_ascii_case(INFO_FILE) && (dir.is_empty() || dir.ends_with('/')))
                .then(|| dir.to_owned())
        })
        .min_by_key(String::len)
        .with_context(|| format!("{} {}", path.display(), no_info()))?;

    let staging = Staging::new(root)?;
    let mut budget = MAX_UNPACKED;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name()?.replace('\\', "/");
        let Some(relative) = name.strip_prefix(&prefix).filter(|n| !n.is_empty()) else {
            continue;
        };
        let relative = if relative.eq_ignore_ascii_case(INFO_FILE) {
            INFO_FILE
        } else {
            relative
        };
        let target = join_inside(&staging.path, relative).with_context(|| {
            format!(
                "{}: {name:?}",
                tr("Unzulässiger Pfad im Zip", "Illegal path in zip")
            )
        })?;
        if entry.is_symlink() {
            continue;
        }
        if entry.is_dir() || name.ends_with('/') {
            fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        // The size in the header may be a lie, so count what really comes out.
        let written = io::copy(
            &mut entry.by_ref().take(budget + 1),
            &mut fs::File::create(&target)?,
        )?;
        budget = budget.checked_sub(written).with_context(|| {
            tr(
                "Das Paket ist entpackt zu groß",
                "The unpacked package is too large",
            )
        })?;
    }
    check_package(&staging.path, allow_programs)?;
    Ok(staging.finish()?)
}

/// Writes a package that Lively can import, too.
pub fn export(wallpaper: &Wallpaper, target: &Path) -> Result<()> {
    let mut info = WallpaperInfo::load(&wallpaper.folder)?;
    let tmp = target.with_extension("part");
    let result = (|| {
        let mut zip = ZipWriter::new(io::BufWriter::new(fs::File::create(&tmp)?));
        let options = SimpleFileOptions::default().large_file(true);
        if info.is_absolute_path {
            // The media file lives elsewhere, put it into the package.
            let source = Path::new(&wallpaper.source);
            if !matches!(
                wallpaper.kind,
                WallpaperType::Video | WallpaperType::Picture | WallpaperType::Gif
            ) {
                bail!(tr(
                    "Nur Medien und importierte Pakete lassen sich exportieren",
                    "Only media and imported packages can be exported"
                ));
            }
            let name = source
                .file_name()
                .context("no file name")?
                .to_string_lossy()
                .into_owned();
            zip.start_file(name.as_str(), options)?;
            io::copy(
                &mut fs::File::open(source).with_context(|| source.display().to_string())?,
                &mut zip,
            )?;
            info.file_name = name;
            info.is_absolute_path = false;
        }
        if info.thumbnail.is_none() && wallpaper.folder.join(GENERATED_THUMBNAIL).is_file() {
            info.thumbnail = Some(GENERATED_THUMBNAIL.into());
        }
        zip.start_file(INFO_FILE, options)?;
        serde_json::to_writer_pretty(&mut zip, &info)?;
        add_dir(&mut zip, &wallpaper.folder, "", options, 0)?;
        zip.finish()?
            .into_inner()
            .map_err(|e| e.into_error())?
            .sync_all()?;
        fs::rename(&tmp, target)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn add_dir<W: io::Write + io::Seek>(
    zip: &mut ZipWriter<W>,
    dir: &Path,
    prefix: &str,
    options: SimpleFileOptions,
    depth: u32,
) -> Result<()> {
    ensure!(depth < 32, "too many nested folders");
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            add_dir(zip, &entry.path(), &format!("{name}/"), options, depth + 1)?;
        } else if kind.is_file() && !name.eq_ignore_ascii_case(INFO_FILE) {
            zip.start_file(name, options)?;
            io::copy(&mut fs::File::open(entry.path())?, zip)?;
        }
    }
    Ok(())
}

/// Reads a picture with the orientation of the camera applied.
pub fn open_image(path: &Path) -> Result<image::DynamicImage> {
    use image::{DynamicImage, ImageDecoder, ImageReader};
    let context = || {
        format!(
            "{}: {}",
            path.display(),
            tr("Bild nicht lesbar", "picture cannot be read")
        )
    };
    let mut decoder = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .with_context(context)?
        .into_decoder()
        .with_context(context)?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).with_context(context)?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// Saves a cropped preview as JPEG.
pub fn save_thumbnail(image: &image::DynamicImage, target: &Path) -> Result<()> {
    let (w, h) = THUMBNAIL_SIZE;
    let small = image
        .resize_to_fill(w, h, image::imageops::FilterType::Triangle)
        .into_rgb8();
    small.save_with_format(target, image::ImageFormat::Jpeg)?;
    Ok(())
}

pub fn image_thumbnail(source: &Path, target: &Path) -> Result<()> {
    save_thumbnail(&open_image(source)?, target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const NO_THUMBNAIL: Thumbnailer = &|_, _| Ok(());

    fn zip(path: &Path, files: &[(&str, &str)]) {
        let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
        for (name, content) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    fn message(r: Result<String, ImportError>) -> String {
        match r {
            Err(ImportError::Other(e)) => format!("{e:#}"),
            other => panic!("{other:?}"),
        }
    }

    /// No leftovers of a failed import.
    fn is_clean(root: &Path) -> bool {
        fs::read_dir(root).map_or(true, |mut d| d.next().is_none())
    }

    const INFO: &str = r#"{"Title": "Rain", "Type": 1, "FileName": "index.html"}"#;

    #[test]
    fn picture_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let (root, picture) = (dir.path().join("lib"), dir.path().join("sea.png"));
        image::RgbImage::from_pixel(64, 64, image::Rgb([1, 2, 3]))
            .save(&picture)
            .unwrap();
        let id = import(&root, &picture, false, NO_THUMBNAIL).unwrap();
        let mut library = Library::open(root.clone(), None);
        let w = library.get(&id).unwrap().clone();
        assert_eq!((w.title.as_str(), w.kind), ("sea", WallpaperType::Picture));
        assert_eq!(
            image::image_dimensions(w.thumbnail.as_ref().unwrap()).unwrap(),
            THUMBNAIL_SIZE
        );
        assert!(library.find_source(&picture.to_string_lossy()).is_some());

        // Exported packages contain the picture and can be imported again.
        let package = dir.path().join("sea.zip");
        export(&w, &package).unwrap();
        let copy = import(&root, &package, false, NO_THUMBNAIL).unwrap();
        library.rescan();
        let copy = library.get(&copy).unwrap();
        assert!(copy.source.starts_with(&*root.to_string_lossy()) && copy.thumbnail.is_some());

        library.delete(&id).unwrap();
        assert_eq!(library.wallpapers().len(), 1);
        assert!(picture.exists());
    }

    #[test]
    fn package_with_and_without_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (root, package) = (dir.path().join("lib"), dir.path().join("a.zip"));
        for prefix in ["", "rain/"] {
            zip(
                &package,
                &[
                    (&format!("{prefix}livelyinfo.json"), INFO),
                    (&format!("{prefix}index.html"), "<p>"),
                    (&format!("{prefix}js/a.js"), "1"),
                ],
            );
            let id = import(&root, &package, false, NO_THUMBNAIL).unwrap();
            let w = Wallpaper::load(&root.join(&id), id, false).unwrap();
            assert_eq!(w.title, "Rain");
            assert!(w.folder.join("js/a.js").is_file());
        }
    }

    #[test]
    fn malicious_packages() {
        let dir = tempfile::tempdir().unwrap();
        let (root, package) = (dir.path().join("lib"), dir.path().join("a.zip"));
        zip(
            &package,
            &[
                (INFO_FILE, INFO),
                ("index.html", ""),
                ("../../evil.txt", "x"),
            ],
        );
        message(import(&root, &package, true, NO_THUMBNAIL));
        assert!(is_clean(&root) && !dir.path().join("evil.txt").exists());

        zip(
            &package,
            &[(
                INFO_FILE,
                r#"{"Type": 0, "FileName": "C:\\Windows\\cmd.exe", "IsAbsolutePath": true}"#,
            )],
        );
        message(import(&root, &package, true, NO_THUMBNAIL));

        zip(
            &package,
            &[
                (
                    INFO_FILE,
                    r#"{"Title": "G", "Type": 5, "FileName": "g.exe"}"#,
                ),
                ("g.exe", ""),
            ],
        );
        assert!(matches!(
            import(&root, &package, false, NO_THUMBNAIL),
            Err(ImportError::ContainsProgram(t)) if t == "G"
        ));
        assert!(is_clean(&root));
        assert!(import(&root, &package, true, NO_THUMBNAIL).is_ok());
    }

    #[test]
    fn unusable_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib");
        zip(&dir.path().join("empty.zip"), &[("readme.txt", "")]);
        zip(&dir.path().join("missing.zip"), &[(INFO_FILE, INFO)]);
        for (name, content) in [("a.txt", "x"), ("a.zip", "x"), ("a.png", "x")] {
            fs::write(dir.path().join(name), content).unwrap();
        }
        for name in [
            "empty.zip",
            "missing.zip",
            "a.txt",
            "a.zip",
            "a.png",
            "nope.mp4",
        ] {
            message(import(&root, &dir.path().join(name), true, NO_THUMBNAIL));
            assert!(is_clean(&root), "{name}");
        }
    }

    #[test]
    fn lively_library_is_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("lively/x");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(INFO_FILE), INFO).unwrap();
        fs::create_dir(dir.path().join("lively/broken")).unwrap();
        fs::write(dir.path().join("lively/broken").join(INFO_FILE), "{").unwrap();
        let mut library = Library::open(dir.path().join("own"), Some(dir.path().join("lively")));
        assert_eq!(library.wallpapers().len(), 1);
        assert!(library.get("lively:x").unwrap().read_only);
        assert!(library.delete("lively:x").is_err());
        assert!(folder.exists());
    }

    #[test]
    fn addresses() {
        let dir = tempfile::tempdir().unwrap();
        let id = add_url(dir.path(), "www.shadertoy.com/view/XsXXDn").unwrap();
        let library = Library::open(dir.path().into(), None);
        let w = library.get(&id).unwrap();
        assert_eq!(
            (w.title.as_str(), w.kind),
            ("Shadertoy XsXXDn", WallpaperType::Url)
        );
        assert!(add_url(dir.path(), "file:///c:/x").is_err());
    }
}
