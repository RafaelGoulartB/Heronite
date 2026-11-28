//! Console mode's themes as packages anyone can share, beside the presets
//! and the themes a user saves:
//!
//! ```text
//! console-theme.json   the theme (heronite_data::console_theme::ConsoleTheme)
//!                      with an id, a name, an author, a semver version and,
//!                      for a list, a licence
//! preview.webp         a picture of it, 16:9 (960 × 540 in a list)
//! README.md, LICENSE   text
//! images/<file>        pictures its `background.image` names ("images/<file>")
//! ```
//!
//! A package is that folder or a zip of it (`.heronite-console-theme`; what
//! is inside tells it from a desktop theme too, see [`is_console_package`]).
//! Its id is never a built-in theme's (console mode upgrades those by id). It is read and checked like a desktop theme's
//! (only those files, within their sizes, pictures that decode), installed
//! under `<data>/extensions/console-themes/<id>/` with an install record,
//! and read-only there: console mode applies a copy of it ([`theme_of`]),
//! whose `background.image` names the installed picture.
//!
//! Lists of console themes (`"type": "console-themes"`, [`parse_index`])
//! name their packages and previews by address, SHA-256 and size, like the
//! lists of desktop themes; the app's own is [`HERONITE_CONSOLE_THEMES_LIST`].
//! Everything here is blocking (files, network): call it from a worker.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use heronite_data::console_theme::{self, BackgroundSource, ConsoleTheme};
use heronite_data::paths::DataPaths;
use heronite_metadata::http::Http;
use heronite_package::archive::{self, ZipLimits};
use heronite_package::id::{check_text, content_digest, https_url, one_line, sha256_hex, valid_id};
use heronite_package::lists::{self as shared, IndexFile, ListLocation};
use heronite_package::store as folders;
use serde_json::{Map, Value};

use crate::index::{IndexError, MAX_ENTRIES, MAX_INDEX_BYTES};
use crate::lists::{download, file_name_of, inside, list_root, read_checked, send, ListError};
use crate::manifest::{asset_path, IMAGE_EXTENSIONS};
use crate::package::{read_folder_as, LICENSES, MAX_ARCHIVE, MAX_TEXT, README, RECORD};
use crate::store::{InstallAction, InstallOutcome, ThemeInstallRecord};
use crate::validate::{validate_image, validate_preview, MAX_IMAGE_BYTES, MAX_PREVIEW_BYTES};
use crate::ThemeError;

/// The app's own list of console themes: `themes/console/index.json` of
/// heronite-addons, Heronite's list of add-ons.
pub const HERONITE_CONSOLE_THEMES_LIST: &str =
    "https://raw.githubusercontent.com/RafaelGoulartB/heronite-addons/main/themes/console/index.json";
/// The `"type"` of a list of console themes.
pub const INDEX_TYPE: &str = "console-themes";
/// The extension of a package.
pub const SUFFIX: &str = ".heronite-console-theme";
/// The theme itself.
pub const MANIFEST: &str = "console-theme.json";
pub const PREVIEW: &str = "preview.webp";
/// The size of a list's preview: a TV's 16:9.
pub const PREVIEW_SIZE: (u32, u32) = (960, 540);
/// The largest `console-theme.json`.
pub const MAX_MANIFEST: u64 = 256 * 1024;
/// The most files a package may have, and together how much.
pub const MAX_FILES: usize = 32;
pub const MAX_TOTAL: u64 = 24 * 1024 * 1024;
/// The longest name, author and description.
pub const MAX_NAME: usize = 40;
pub const MAX_AUTHOR: usize = 64;
pub const MAX_DESCRIPTION: usize = 300;
pub const MAX_TAGS: usize = 6;

const FOLDERS: [&str; 1] = ["images"];
const ZIP_LIMITS: ZipLimits =
    ZipLimits { max_archive_bytes: MAX_ARCHIVE, max_uncompressed_bytes: MAX_TOTAL, max_entries: MAX_FILES, max_compression_ratio: 200 };

/// The largest a file at `rel` may be; `None` for a file a console theme
/// may not have.
pub fn cap(rel: &str) -> Option<u64> {
    Some(match rel {
        MANIFEST => MAX_MANIFEST,
        README => MAX_TEXT,
        n if LICENSES.contains(&n) => MAX_TEXT,
        PREVIEW => MAX_PREVIEW_BYTES,
        n if asset_path(n, "images/", IMAGE_EXTENSIONS) => MAX_IMAGE_BYTES,
        _ => return None,
    })
}

/// A console theme's package, read and checked.
#[derive(Clone, Debug)]
pub struct ConsolePackage {
    /// The theme as written (`background.image` relative: `images/<file>`).
    pub theme: ConsoleTheme,
    pub version: semver::Version,
    pub license: Option<String>,
    pub homepage: Option<String>,
    pub tags: Vec<String>,
    /// Every file, by path.
    pub files: Vec<(String, Vec<u8>)>,
    /// The zip's SHA-256, or a digest of the folder's files.
    pub sha256: String,
}

impl ConsolePackage {
    pub fn id(&self) -> &str {
        &self.theme.id
    }

    pub fn file(&self, name: &str) -> Option<&[u8]> {
        self.files.iter().find(|(n, _)| n == name).map(|(_, b)| b.as_slice())
    }

    pub fn preview(&self) -> Option<&[u8]> {
        self.file(PREVIEW)
    }

    /// The layouts its tabs use, in order, each once.
    pub fn layouts(&self) -> Vec<String> {
        layouts_of(&self.theme)
    }
}

fn layouts_of(theme: &ConsoleTheme) -> Vec<String> {
    let mut seen = BTreeSet::new();
    theme.tabs.iter().map(|t| t.layout.as_str().to_owned()).filter(|l| seen.insert(l.clone())).collect()
}

/// Whether `path` (a folder, its `console-theme.json`, or a zip) holds a
/// console theme rather than a desktop one.
pub fn is_console_package(path: &Path) -> bool {
    if path.file_name().is_some_and(|n| n == MANIFEST) {
        return true;
    }
    if path.is_dir() {
        return path.join(MANIFEST).is_file();
    }
    let Ok(file) = std::fs::File::open(path) else { return false };
    let Ok(mut zip) = zip::ZipArchive::new(file) else { return false };
    (0..zip.len())
        .any(|i| zip.by_index_raw(i).ok().and_then(|f| f.name().ok().map(|n| n.rsplit('/').next() == Some(MANIFEST))).unwrap_or(false))
}

/// Reads the package at `path`: a folder, its `console-theme.json`, or a zip.
pub fn read(path: &Path) -> Result<ConsolePackage, ThemeError> {
    let path = if path.file_name().is_some_and(|n| n == MANIFEST) {
        path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."))
    } else {
        path
    };
    let meta = std::fs::metadata(path).map_err(|e| ThemeError::NotAPackage(format!("{}: {e}", path.display())))?;
    if meta.is_dir() {
        let files = read_folder_as(path, &[RECORD], &FOLDERS, &cap)?;
        let digest = content_digest(&files);
        return assemble(files, digest);
    }
    if meta.len() > MAX_ARCHIVE {
        return Err(ThemeError::TooLarge(format!("the package is larger than {MAX_ARCHIVE} bytes")));
    }
    let bytes = std::fs::read(path).map_err(|e| ThemeError::NotAPackage(format!("{}: {e}", path.display())))?;
    read_zip(&bytes)
}

/// Reads a package from the bytes of its zip.
pub fn read_zip(bytes: &[u8]) -> Result<ConsolePackage, ThemeError> {
    if bytes.len() as u64 > MAX_ARCHIVE {
        return Err(ThemeError::TooLarge(format!("the package is larger than {MAX_ARCHIVE} bytes")));
    }
    let digest = sha256_hex(bytes);
    let files = archive::read_zip_entries(bytes, ZIP_LIMITS, cap)?;
    assemble(files, digest)
}

/// Whether `id` is a built-in theme's (or one console mode once had and
/// still upgrades by id): a package may not take it.
pub fn is_built_in(id: &str) -> bool {
    id == "classic" || console_theme::presets::all().iter().any(|t| t.id == id)
}

fn text(name: &str, bytes: &[u8]) -> Result<String, ThemeError> {
    String::from_utf8(bytes.to_vec()).map_err(|_| ThemeError::NotAPackage(format!("{name} is not UTF-8 text")))
}

fn manifest_error(msg: impl Into<String>) -> ThemeError {
    ThemeError::Manifest(format!("{MANIFEST}: {}", msg.into()))
}

fn opt_str(map: &Map<String, Value>, key: &str) -> Result<Option<String>, ThemeError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim().to_owned())),
        Some(_) => Err(manifest_error(format!("{key} is not text"))),
    }
}

fn assemble(files: Vec<(String, Vec<u8>)>, sha256: String) -> Result<ConsolePackage, ThemeError> {
    let file = |name: &str| files.iter().find(|(n, _)| n == name).map(|(_, b)| b.as_slice());
    let json = text(MANIFEST, file(MANIFEST).ok_or_else(|| ThemeError::MissingFile(MANIFEST.into()))?)?;
    let raw: Value = serde_json::from_str(&json).map_err(|e| manifest_error(format!("not JSON: {e}")))?;
    let Value::Object(map) = &raw else { return Err(manifest_error("not a JSON object")) };
    let theme = ConsoleTheme::from_json(&json).map_err(|e| manifest_error(format!("{e:#}")))?;
    let id = map.get("id").and_then(Value::as_str).unwrap_or_default();
    if !valid_id(id) || !(2..=40).contains(&id.len()) {
        return Err(manifest_error(format!("id \"{id}\": 2 to 40 lowercase letters, digits and dashes")));
    }
    if is_built_in(id) {
        return Err(manifest_error(format!("id \"{id}\" is a built-in theme's")));
    }
    let check = |field: &str, value: &str, max: usize, lines: bool| check_text(field, value, max, lines).map_err(manifest_error);
    if theme.name.trim().is_empty() {
        return Err(manifest_error("name is missing"));
    }
    check("name", &theme.name, MAX_NAME, false)?;
    if theme.author.trim().is_empty() {
        return Err(manifest_error("author is missing"));
    }
    check("author", &theme.author, MAX_AUTHOR, false)?;
    check("description", &theme.description, MAX_DESCRIPTION, true)?;
    let version = semver::Version::parse(theme.version.trim())
        .map_err(|e| manifest_error(format!("version \"{}\": {e} (write 1.0.0, 1.2.3)", theme.version)))?;
    let license = opt_str(map, "license")?;
    if let Some(l) = &license {
        check("license", l, 64, false)?;
    }
    let homepage = opt_str(map, "homepage")?;
    if homepage.as_deref().is_some_and(|h| !https_url(h)) {
        return Err(manifest_error("homepage is not an https address"));
    }
    let tags: Vec<String> = match map.get("tags") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => {
            a.iter().map(|t| t.as_str().map(str::to_owned)).collect::<Option<_>>().ok_or_else(|| manifest_error("tags are text"))?
        }
        Some(_) => return Err(manifest_error("tags is a list of words")),
    };
    if tags.len() > MAX_TAGS || tags.iter().any(|t| !valid_id(t) || t.len() > 24) {
        return Err(manifest_error(format!("tags: at most {MAX_TAGS}, lowercase words")));
    }
    // Its picture: one of its own files.
    let image = theme.background.image.trim();
    if theme.background.source == BackgroundSource::Image && image.is_empty() {
        return Err(manifest_error("background.source is \"image\" but background.image names none"));
    }
    if !image.is_empty() {
        if !asset_path(image, "images/", IMAGE_EXTENSIONS) {
            return Err(manifest_error(format!("background.image \"{image}\": a picture of the package, images/<file>")));
        }
        if file(image).is_none() {
            return Err(ThemeError::MissingFile(image.to_owned()));
        }
    }
    let preview = file(PREVIEW).ok_or_else(|| ThemeError::MissingFile(PREVIEW.into()))?;
    validate_preview(preview, PREVIEW)?;
    for (name, bytes) in &files {
        if name.starts_with("images/") {
            validate_image(bytes, name)?;
        } else if name == README || LICENSES.contains(&name.as_str()) {
            text(name, bytes)?;
        }
    }
    Ok(ConsolePackage { theme, version, license, homepage, tags, files, sha256 })
}

// ---- installed ------------------------------------------------------------

/// `<data>/extensions/console-themes/`.
pub fn root(paths: &DataPaths) -> PathBuf {
    paths.console_theme_extensions_dir()
}

/// An installed console theme.
#[derive(Clone, Debug)]
pub struct InstalledConsoleTheme {
    pub id: String,
    pub dir: PathBuf,
    pub name: String,
    pub version: String,
    pub record: Option<ThemeInstallRecord>,
    /// Why it no longer reads.
    pub error: Option<String>,
}

impl InstalledConsoleTheme {
    /// The list it came from.
    pub fn list(&self) -> Option<&str> {
        self.record.as_ref()?.list.as_deref()
    }

    pub fn preview_path(&self) -> PathBuf {
        self.dir.join(PREVIEW)
    }
}

fn read_record(dir: &Path) -> Option<ThemeInstallRecord> {
    serde_json::from_str(&std::fs::read_to_string(dir.join(RECORD)).ok()?).ok()
}

/// Puts back what an interrupted install left. Call it before listing.
pub fn recover(paths: &DataPaths) {
    folders::recover(&root(paths));
}

/// The installed console themes, by id.
pub fn list_installed(paths: &DataPaths) -> Vec<InstalledConsoleTheme> {
    folders::folders(&root(paths))
        .into_iter()
        .map(|(id, dir)| {
            let record = read_record(&dir);
            match read(&dir) {
                Ok(pkg) if pkg.id() == id => {
                    InstalledConsoleTheme { name: pkg.theme.name.clone(), version: pkg.version.to_string(), id, dir, record, error: None }
                }
                other => {
                    let error = match other {
                        Ok(pkg) => format!("its folder is {id} but its id is \"{}\"", pkg.id()),
                        Err(e) => e.to_string(),
                    };
                    let version = record.as_ref().map(|r| r.version.clone()).unwrap_or_default();
                    InstalledConsoleTheme { name: id.clone(), id, dir, version, record, error: Some(error) }
                }
            }
        })
        .collect()
}

/// An installed theme as the pickers show it: the theme ready to apply
/// ([`resolved`]), its folder and preview.
#[derive(Clone, Debug, PartialEq)]
pub struct InstalledLook {
    pub theme: ConsoleTheme,
    pub version: String,
    pub dir: PathBuf,
    pub preview: PathBuf,
    /// The list it came from, if any.
    pub list: Option<String>,
}

/// The installed themes for the pickers, by name: only their
/// `console-theme.json` is read (the package was checked when it was
/// installed), so it is cheap; one that does not read is left out.
pub fn installed_looks(paths: &DataPaths) -> Vec<InstalledLook> {
    let mut out: Vec<InstalledLook> = folders::folders(&root(paths))
        .into_iter()
        .filter_map(|(id, dir)| {
            let text = std::fs::read_to_string(dir.join(MANIFEST)).ok()?;
            let theme = ConsoleTheme::from_json(&text).ok().filter(|t| t.id == id)?;
            let record = read_record(&dir);
            Some(InstalledLook {
                version: theme.version.clone(),
                theme: resolved(theme, &dir),
                preview: dir.join(PREVIEW),
                list: record.and_then(|r| r.list),
                dir,
            })
        })
        .collect();
    out.sort_by_key(|l| heronite_data::fuzzy::fold(&l.theme.name));
    out
}

/// Reads the installed theme `id`.
pub fn load_installed(paths: &DataPaths, id: &str) -> Result<ConsolePackage, ThemeError> {
    if !valid_id(id) {
        return Err(ThemeError::NotInstalled(id.to_owned()));
    }
    let dir = root(paths).join(id);
    if !dir.is_dir() {
        return Err(ThemeError::NotInstalled(id.to_owned()));
    }
    let pkg = read(&dir)?;
    if pkg.id() != id {
        return Err(ThemeError::Manifest(format!("the folder {id} holds the theme \"{}\"", pkg.id())));
    }
    Ok(pkg)
}

/// `theme` as console mode applies it from `dir`, the folder of its
/// package: its picture named by its full path.
pub fn resolved(mut theme: ConsoleTheme, dir: &Path) -> ConsoleTheme {
    let image = theme.background.image.trim().to_owned();
    if !image.is_empty() && asset_path(&image, "images/", IMAGE_EXTENSIONS) {
        theme.background.image = image.split('/').fold(dir.to_path_buf(), |p, part| p.join(part)).display().to_string();
    }
    theme
}

/// The installed theme `id`, ready to apply ([`resolved`]).
pub fn theme_of(paths: &DataPaths, id: &str) -> Result<ConsoleTheme, ThemeError> {
    let pkg = load_installed(paths, id)?;
    Ok(resolved(pkg.theme, &root(paths).join(id)))
}

/// What a package is, as the installer shows it before installing.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsoleThemeInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub license: Option<String>,
    pub homepage: Option<String>,
    pub tags: Vec<String>,
    /// The layouts of its tabs.
    pub layouts: Vec<String>,
    pub tabs: usize,
    /// It brings a picture of its own.
    pub has_images: bool,
    pub sha256: String,
    /// The version installed now, if any.
    pub installed: Option<String>,
    pub action: InstallAction,
}

fn installed_version(paths: &DataPaths, id: &str) -> Option<String> {
    let dir = root(paths).join(id);
    if !valid_id(id) || !dir.is_dir() {
        return None;
    }
    let from_manifest = std::fs::read_to_string(dir.join(MANIFEST))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("version")?.as_str().map(str::to_owned));
    Some(from_manifest.or_else(|| read_record(&dir).map(|r| r.version)).unwrap_or_default())
}

/// What installing `pkg` would do.
pub fn inspect_package(paths: &DataPaths, pkg: &ConsolePackage) -> ConsoleThemeInfo {
    let installed = installed_version(paths, pkg.id());
    let action = match installed.as_deref().map(semver::Version::parse) {
        None => InstallAction::New,
        Some(Err(_)) => InstallAction::Upgrade,
        Some(Ok(have)) if pkg.version > have => InstallAction::Upgrade,
        Some(Ok(have)) if pkg.version == have => InstallAction::Reinstall,
        Some(Ok(_)) => InstallAction::Downgrade,
    };
    let t = &pkg.theme;
    ConsoleThemeInfo {
        id: t.id.clone(),
        name: t.name.clone(),
        version: pkg.version.to_string(),
        author: t.author.clone(),
        description: t.description.clone(),
        license: pkg.license.clone(),
        homepage: pkg.homepage.clone(),
        tags: pkg.tags.clone(),
        layouts: pkg.layouts(),
        tabs: t.tabs.len(),
        has_images: pkg.files.iter().any(|(n, _)| n.starts_with("images/")),
        sha256: pkg.sha256.clone(),
        installed,
        action,
    }
}

/// Installs `pkg` (read from `from`, the list `list` if any); the same or
/// an older version than the installed one needs `confirmed`.
pub fn install_package(
    paths: &DataPaths,
    pkg: &ConsolePackage,
    from: &str,
    list: Option<&str>,
    confirmed: bool,
) -> Result<InstallOutcome, ThemeError> {
    let info = inspect_package(paths, pkg);
    if info.action.needs_confirmation() && !confirmed {
        return Err(ThemeError::NeedsConfirmation { installed: info.installed.unwrap_or_default(), offered: info.version });
    }
    let record = ThemeInstallRecord {
        installed_at: heronite_metadata::util::now_iso(),
        from: from.to_owned(),
        sha256: pkg.sha256.clone(),
        version: pkg.version.to_string(),
        list: list.map(str::to_owned),
        extra: Default::default(),
    };
    let text = serde_json::to_string_pretty(&record).map_err(|e| ThemeError::Io(e.to_string()))?;
    let mut files = pkg.files.clone();
    files.retain(|(n, _)| n != RECORD);
    files.push((RECORD.to_owned(), text.into_bytes()));
    let dir = folders::atomic_install(&root(paths), pkg.id(), &files)?;
    Ok(InstallOutcome { id: pkg.id().to_owned(), version: pkg.version.to_string(), dir, replaced: info.installed })
}

/// Installs the package at `path` the user approved after it showed
/// `sha256`, recording `from` as where it came from.
pub fn install_approved_as(paths: &DataPaths, path: &Path, sha256: &str, from: &str) -> Result<InstallOutcome, ThemeError> {
    let pkg = read(path)?;
    if pkg.sha256 != sha256 {
        return Err(ThemeError::Changed);
    }
    install_package(paths, &pkg, from, None, true)
}

/// Deletes the installed theme `id`; `false` when there was none.
pub fn remove(paths: &DataPaths, id: &str) -> Result<bool, ThemeError> {
    Ok(folders::delete(&root(paths), id)?)
}

/// Writes `pkg`'s folder `dir` as a zip that is the same bytes every time
/// (sorted paths, a fixed date), and returns its SHA-256.
pub fn pack_folder(dir: &Path, out_zip: &Path) -> Result<String, ThemeError> {
    let pkg = read(dir)?;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default())
        .unix_permissions(0o644);
    for (name, bytes) in &pkg.files {
        w.start_file(name.as_str(), opts).map_err(|e| ThemeError::Io(e.to_string()))?;
        std::io::Write::write_all(&mut w, bytes)?;
    }
    let bytes = w.finish().map_err(|e| ThemeError::Io(e.to_string()))?.into_inner();
    if let Some(parent) = out_zip.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    heronite_data::temps::write_atomic(out_zip, &bytes, None)?;
    Ok(sha256_hex(&bytes))
}

// ---- lists ----------------------------------------------------------------

/// One console theme of a list.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsoleIndexEntry {
    pub id: String,
    pub name: String,
    pub version: semver::Version,
    /// The theme format it is written in ([`console_theme::FORMAT`]).
    pub format: u32,
    pub author: String,
    pub license: Option<String>,
    pub homepage: Option<String>,
    /// Where its code is (`https`).
    pub repo: Option<String>,
    pub description: String,
    pub tags: Vec<String>,
    /// The layouts of its tabs.
    pub layouts: Vec<String>,
    pub preview: IndexFile,
    pub package: IndexFile,
}

impl ConsoleIndexEntry {
    /// Whether this build reads its format.
    pub fn supported(&self) -> bool {
        self.format <= console_theme::FORMAT
    }
}

/// A list of console themes.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsoleIndex {
    pub name: Option<String>,
    pub entries: Vec<ConsoleIndexEntry>,
}

impl ConsoleIndex {
    pub fn get(&self, id: &str) -> Option<&ConsoleIndexEntry> {
        self.entries.iter().find(|e| e.id == id)
    }
}

fn file_of(e: &Map<String, Value>, at: &str, key: &str, max: u64) -> Result<IndexFile, IndexError> {
    let invalid = |m: String| IndexError::Invalid(format!("{at}: {m}"));
    let v = e.get(key).ok_or_else(|| invalid(format!("{key} is missing")))?;
    let f: IndexFile = serde_json::from_value(v.clone()).map_err(|err| invalid(format!("{key}: {err}")))?;
    if !https_url(&f.url) {
        return Err(invalid(format!("{key}.url is not an https address")));
    }
    if !heronite_package::id::is_sha256(&f.sha256) {
        return Err(invalid(format!("{key}.sha256 is not a SHA-256")));
    }
    if f.size == 0 || f.size > max {
        return Err(invalid(format!("{key}.size must be 1 to {max}")));
    }
    Ok(f)
}

fn entry_of(v: &Value) -> Result<ConsoleIndexEntry, IndexError> {
    let Value::Object(e) = v else { return Err(IndexError::Invalid("a theme is not an object".into())) };
    let id = e.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
    let at = format!("console theme {id}");
    let invalid = |m: String| IndexError::Invalid(format!("{at}: {m}"));
    if !valid_id(&id) || !(2..=40).contains(&id.len()) {
        return Err(IndexError::Invalid(format!("console theme id \"{id}\" is not valid")));
    }
    let text = |key: &str, max: usize, lines: bool, required: bool| -> Result<Option<String>, IndexError> {
        match e.get(key) {
            None | Some(Value::Null) if !required => Ok(None),
            Some(Value::String(s)) => {
                check_text(key, s, max, lines).map_err(invalid)?;
                Ok((!s.trim().is_empty()).then(|| s.trim().to_owned()))
            }
            _ => Err(invalid(format!("{key} is missing or not text"))),
        }
    };
    let name = text("name", MAX_NAME, false, true)?.ok_or_else(|| invalid("name is empty".into()))?;
    let author = text("author", MAX_AUTHOR, false, true)?.ok_or_else(|| invalid("author is empty".into()))?;
    let description = text("description", MAX_DESCRIPTION, true, true)?.unwrap_or_default();
    let version_text = text("version", 64, false, true)?.unwrap_or_default();
    let version = semver::Version::parse(&version_text).map_err(|err| invalid(format!("version \"{version_text}\": {err}")))?;
    let format = match e.get("format").and_then(Value::as_u64) {
        Some(n) if (1..=u32::MAX as u64).contains(&n) => n as u32,
        _ => return Err(invalid("format must be a whole number from 1".into())),
    };
    let license = text("license", 64, false, false)?;
    let link = |key: &str| -> Result<Option<String>, IndexError> {
        let v = text(key, 512, false, false)?;
        if v.as_deref().is_some_and(|u| !https_url(u)) {
            return Err(invalid(format!("{key} is not an https address")));
        }
        Ok(v)
    };
    let (homepage, repo) = (link("homepage")?, link("repo")?);
    let words = |key: &str, max: usize| -> Result<Vec<String>, IndexError> {
        match e.get(key) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(a)) if a.len() <= max => a
                .iter()
                .map(|t| t.as_str().filter(|t| valid_id(t)).map(str::to_owned).ok_or_else(|| invalid(format!("{key} are lowercase words"))))
                .collect(),
            _ => Err(invalid(format!("{key}: at most {max} words"))),
        }
    };
    let tags = words("tags", MAX_TAGS)?;
    // Layouts this build does not know are left out.
    let layouts = words("layouts", console_theme::MAX_TABS)?.into_iter().filter(|l| console_theme::Layout::parse(l).is_some()).collect();
    let preview = file_of(e, &at, "preview", MAX_PREVIEW_BYTES)?;
    let package = file_of(e, &at, "package", MAX_ARCHIVE)?;
    Ok(ConsoleIndexEntry { id, name, version, format, author, license, homepage, repo, description, tags, layouts, preview, package })
}

/// Reads a list of console themes strictly: one wrong entry refuses it.
pub fn parse_index(bytes: &[u8]) -> Result<ConsoleIndex, IndexError> {
    if bytes.len() as u64 > MAX_INDEX_BYTES {
        return Err(IndexError::Invalid(format!("larger than {MAX_INDEX_BYTES} bytes")));
    }
    let v: Value = serde_json::from_slice(bytes).map_err(|e| IndexError::NotJson(e.to_string()))?;
    let Value::Object(top) = &v else { return Err(IndexError::NotJson("not an object".into())) };
    match top.get("index").and_then(Value::as_u64) {
        Some(1) => {}
        Some(n) if n > 1 => return Err(IndexError::NewerFormat(n)),
        _ => return Err(IndexError::Invalid("index must be 1".into())),
    }
    match top.get("type").and_then(Value::as_str) {
        Some(INDEX_TYPE) => {}
        other => return Err(IndexError::WrongType(other.unwrap_or("").to_owned())),
    }
    let name = top.get("name").and_then(Value::as_str).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    let items = top.get("themes").and_then(Value::as_array).ok_or_else(|| IndexError::Invalid("themes is missing".into()))?;
    if items.len() > MAX_ENTRIES {
        return Err(IndexError::Invalid(format!("more than {MAX_ENTRIES} themes")));
    }
    let mut entries: Vec<ConsoleIndexEntry> = Vec::with_capacity(items.len());
    for item in items {
        let entry = entry_of(item)?;
        if entries.iter().any(|e| e.id == entry.id) {
            return Err(IndexError::Invalid(format!("console theme {} is listed twice", entry.id)));
        }
        entries.push(entry);
    }
    Ok(ConsoleIndex { name, entries })
}

/// The app's list of console themes as last read.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsoleListCopy {
    /// Its address, or its path ([`ListLocation::key`]).
    pub url: String,
    pub index: Option<ConsoleIndex>,
    pub read_at: Option<SystemTime>,
    /// Why it could not be read now (`index`, if any, is the copy kept).
    pub error: Option<ListError>,
}

/// A list's console theme downloaded and checked, waiting for the user to
/// confirm what [`Self::info`] shows.
#[derive(Clone, Debug)]
pub struct PreparedConsoleTheme {
    pub info: ConsoleThemeInfo,
    pub list: String,
    /// Where the package came from, recorded when it is installed.
    pub from: String,
    pub package: ConsolePackage,
}

/// An installed console theme its list offers in a newer version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleThemeUpdate {
    pub id: String,
    pub installed: String,
    pub offered: semver::Version,
}

/// The app's list of console themes ([`HERONITE_CONSOLE_THEMES_LIST`], or
/// an address or a path read in its place), fetched with `http`.
#[derive(Clone)]
pub struct ConsoleLists {
    pub list: String,
    pub http: Http,
}

impl std::fmt::Debug for ConsoleLists {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConsoleLists").field("list", &self.list).finish_non_exhaustive()
    }
}

fn read_list_body(body: Vec<u8>) -> Result<(String, ConsoleIndex), ListError> {
    let index = parse_index(&body).map_err(ListError::Invalid)?;
    let text = String::from_utf8(body).map_err(|_| ListError::Invalid(IndexError::NotJson("not UTF-8".into())))?;
    Ok((text, index))
}

impl ConsoleLists {
    pub fn new(list: impl Into<String>, http: Http) -> Self {
        Self { list: list.into(), http }
    }

    fn local(&self, path: &Path) -> ConsoleListCopy {
        let read = std::fs::File::open(path)
            .and_then(|f| {
                let mut body = Vec::new();
                f.take(MAX_INDEX_BYTES + 1).read_to_end(&mut body).map(|_| body)
            })
            .map_err(|e| ListError::NoFile(format!("{}: {e}", path.display())))
            .and_then(read_list_body);
        match read {
            Ok((_, index)) => ConsoleListCopy { url: self.list.clone(), index: Some(index), read_at: Some(SystemTime::now()), error: None },
            Err(e) => ConsoleListCopy { url: self.list.clone(), index: None, read_at: None, error: Some(e) },
        }
    }

    /// The list as last read, without the network (a list on this computer
    /// is read now).
    pub fn cached(&self, data: &DataPaths) -> ConsoleListCopy {
        if let ListLocation::File(path) = ListLocation::of(&self.list) {
            return self.local(&path);
        }
        let mut copy = ConsoleListCopy { url: self.list.clone(), index: None, read_at: None, error: None };
        let Some(cached) = shared::read_cached_body(&data.console_theme_lists_cache_dir(), &self.list) else { return copy };
        match parse_index(cached.body.as_bytes()) {
            Ok(i) => {
                copy.index = Some(i);
                copy.read_at = Some(cached.read_time());
            }
            Err(e) => copy.error = Some(ListError::Invalid(e)),
        }
        copy
    }

    /// Reads the list from the network and keeps it; when that fails, the
    /// copy kept with why.
    pub fn refresh(&self, data: &DataPaths) -> ConsoleListCopy {
        if let ListLocation::File(path) = ListLocation::of(&self.list) {
            return self.local(&path);
        }
        let fetched = if https_url(&self.list) {
            send(&self.http, &self.list, MAX_INDEX_BYTES, false).and_then(|resp| {
                if !resp.ok() {
                    return Err(ListError::Status(resp.status));
                }
                read_list_body(resp.body)
            })
        } else {
            Err(ListError::NotHttps)
        };
        match fetched {
            Ok((body, index)) => {
                let now = SystemTime::now();
                if let Err(e) = shared::write_cached_body(&data.console_theme_lists_cache_dir(), &self.list, &body, now) {
                    log::warn!("Could not keep the list of console themes: {e:#}");
                }
                ConsoleListCopy { url: self.list.clone(), index: Some(index), read_at: Some(now), error: None }
            }
            Err(e) => {
                log::info!("The list of console themes {} could not be read: {}", self.list, one_line(&e.to_string()));
                let mut copy = self.cached(data);
                copy.error = Some(e);
                copy
            }
        }
    }

    /// Downloads (or reads beside a list on this computer) and checks the
    /// package of `entry`: its SHA-256 and size, read as any package is,
    /// and that it is the theme the list says.
    pub fn prepare(&self, data: &DataPaths, entry: &ConsoleIndexEntry) -> Result<PreparedConsoleTheme, ThemeError> {
        if !entry.supported() {
            return Err(ThemeError::NewerApi(entry.format));
        }
        let name = file_name_of(&entry.package.url).unwrap_or_else(|| format!("{}{SUFFIX}", entry.id));
        let (package, from) = match ListLocation::of(&self.list) {
            ListLocation::Address(_) => (read_zip(&download(&self.http, &entry.package, &name)?)?, entry.package.url.clone()),
            ListLocation::File(index) => {
                let root = list_root(&index)?;
                let mut found = None;
                for rel in [format!("packages/{name}"), name.clone()] {
                    if let Some(real) = inside(&root, &rel)? {
                        found = Some((read_zip(&read_checked(&real, &entry.package, &name)?)?, real.display().to_string()));
                        break;
                    }
                }
                match found {
                    Some(f) => f,
                    None => match inside(&root, &entry.id)? {
                        Some(dir) if dir.is_dir() => (read(&dir)?, dir.display().to_string()),
                        _ => return Err(ThemeError::MissingFile(format!("packages/{name} or {}/ beside the list", entry.id))),
                    },
                }
            }
        };
        if package.id() != entry.id || package.version != entry.version {
            return Err(ThemeError::NotAsListed(format!(
                "it is {} {}, the list says {} {}",
                package.id(),
                package.version,
                entry.id,
                entry.version
            )));
        }
        let info = inspect_package(data, &package);
        Ok(PreparedConsoleTheme { info, list: self.list.clone(), from, package })
    }

    /// Installs what [`Self::prepare`] checked.
    pub fn install_prepared(
        &self,
        data: &DataPaths,
        prepared: &PreparedConsoleTheme,
        confirmed: bool,
    ) -> Result<InstallOutcome, ThemeError> {
        install_package(data, &prepared.package, &prepared.from, Some(&prepared.list), confirmed)
    }

    /// The preview of `entry` as a file: beside a list on this computer, or
    /// downloaded (checked against the list, and as a picture) and kept in
    /// `store_cache/extensions/console-themes/previews/<sha256>.webp`.
    pub fn load_preview(&self, data: &DataPaths, entry: &ConsoleIndexEntry) -> Result<PathBuf, ThemeError> {
        let file = &entry.preview;
        if let ListLocation::File(index) = ListLocation::of(&self.list) {
            let root = list_root(&index)?;
            let real = inside(&root, &format!("{}/{PREVIEW}", entry.id))?
                .ok_or_else(|| ThemeError::MissingFile(format!("{}/{PREVIEW}", entry.id)))?;
            read_checked(&real, file, PREVIEW)?;
            return Ok(real);
        }
        let dir = data.console_theme_lists_cache_dir().join("previews");
        let path = dir.join(format!("{}.webp", file.sha256));
        if let Ok(bytes) = std::fs::read(&path) {
            if file.matches(&bytes) {
                return Ok(path);
            }
            let _ = std::fs::remove_file(&path);
        }
        let bytes = download(&self.http, file, PREVIEW)?;
        validate_preview(&bytes, PREVIEW)?;
        std::fs::create_dir_all(&dir)?;
        heronite_data::temps::write_atomic(&path, &bytes, None)?;
        Ok(path)
    }
}

/// The installed themes the list offers in a newer version (those
/// installed from it).
pub fn updates(copy: &ConsoleListCopy, installed: &[InstalledConsoleTheme]) -> Vec<ConsoleThemeUpdate> {
    let Some(index) = &copy.index else { return Vec::new() };
    installed
        .iter()
        .filter(|t| t.list() == Some(copy.url.as_str()))
        .filter_map(|t| {
            let entry = index.get(&t.id)?;
            let have = semver::Version::parse(&t.version).ok()?;
            (entry.version > have && entry.supported()).then(|| ConsoleThemeUpdate {
                id: t.id.clone(),
                installed: t.version.clone(),
                offered: entry.version.clone(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    const PREVIEW_WEBP: &[u8] = include_bytes!("../tests/fixtures/showcase/classic-client/preview.webp");

    fn manifest(extra: &str) -> String {
        format!(
            r##"{{"format": 1, "id": "night-shelf", "name": "Night Shelf", "author": "Me", "version": "1.0.0",
                "description": "Covers on a dark shelf.", "license": "MIT", "tags": ["dark"],
                "tabs": [{{"name": "Games", "layout": "carousel", "source": "all"}}]{extra}}}"##
        )
    }

    fn folder(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        dir
    }

    #[test]
    fn a_package_reads_with_its_picture() {
        let m = manifest(r#", "background": {"source": "image", "image": "images/shelf.webp"}"#);
        let dir = folder(&[(MANIFEST, m.as_bytes()), (PREVIEW, PREVIEW_WEBP), ("images/shelf.webp", PREVIEW_WEBP), ("LICENSE", b"MIT")]);
        assert!(is_console_package(dir.path()));
        let pkg = read(dir.path()).unwrap();
        assert_eq!((pkg.id(), pkg.version.to_string().as_str(), pkg.license.as_deref()), ("night-shelf", "1.0.0", Some("MIT")));
        assert_eq!(pkg.layouts(), ["carousel"]);
        let resolved = resolved(pkg.theme.clone(), Path::new("/data/extensions/console-themes/night-shelf"));
        assert_eq!(
            Path::new(&resolved.background.image),
            Path::new("/data/extensions/console-themes/night-shelf").join("images").join("shelf.webp")
        );
    }

    #[test]
    fn load_installed_rejects_mismatched_folder_id() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataPaths::at(dir.path().join("data"));
        let installed = root(&data).join("other-id");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join(MANIFEST), manifest("")).unwrap();
        std::fs::write(installed.join(PREVIEW), PREVIEW_WEBP).unwrap();
        let err = load_installed(&data, "other-id").unwrap_err().to_string();
        assert!(err.contains("night-shelf"), "{err}");
    }

    #[test]
    fn what_a_package_may_not_be() {
        let ok = manifest("");
        let cases: Vec<(String, Vec<(&str, &[u8])>, &str)> = vec![
            (manifest(""), vec![(PREVIEW, PREVIEW_WEBP)], "console-theme.json"),
            (ok.replace("\"1.0.0\"", "\"1.2\""), vec![], "version"),
            (ok.replace("night-shelf", "Night Shelf!"), vec![], "id"),
            (manifest(r#", "background": {"source": "image", "image": "/etc/passwd"}"#), vec![], "background.image"),
            (manifest(r#", "background": {"source": "image", "image": "images/gone.webp"}"#), vec![], "images/gone.webp"),
            (manifest(r#", "homepage": "http://example.org""#), vec![], "homepage"),
            (ok.replace("night-shelf", "living-room"), vec![], "built-in"),
        ];
        for (i, (m, extra, why)) in cases.into_iter().enumerate() {
            let mut files: Vec<(&str, &[u8])> = if i == 0 { vec![] } else { vec![(MANIFEST, m.as_bytes()), (PREVIEW, PREVIEW_WEBP)] };
            files.extend(extra);
            let dir = folder(&files);
            let err = read(dir.path()).unwrap_err().to_string();
            assert!(err.contains(why), "case {i}: {err}");
        }
        // A file a console theme does not have.
        let dir = folder(&[(MANIFEST, ok.as_bytes()), (PREVIEW, PREVIEW_WEBP), ("theme.toml", b"x")]);
        assert!(matches!(read(dir.path()), Err(ThemeError::UnexpectedFile(_))));
        // No preview.
        let dir = folder(&[(MANIFEST, ok.as_bytes())]);
        assert!(matches!(read(dir.path()), Err(ThemeError::MissingFile(_))));
    }

    #[test]
    fn installed_packed_and_listed() {
        let data_dir = tempfile::tempdir().unwrap();
        let data = DataPaths::at(data_dir.path());
        let m = manifest("");
        let src = folder(&[(MANIFEST, m.as_bytes()), (PREVIEW, PREVIEW_WEBP)]);
        let zip = data_dir.path().join("night-shelf-1.0.0.heronite-console-theme");
        let sha = pack_folder(src.path(), &zip).unwrap();
        assert_eq!(pack_folder(src.path(), &data_dir.path().join("again.zip")).unwrap(), sha, "the same bytes every time");
        assert!(is_console_package(&zip));
        let pkg = read(&zip).unwrap();
        assert_eq!(pkg.sha256, sha);
        assert_eq!(inspect_package(&data, &pkg).action, InstallAction::New);
        install_package(&data, &pkg, "a file", None, false).unwrap();
        let installed = list_installed(&data);
        assert_eq!(
            (installed[0].id.as_str(), installed[0].version.as_str(), installed[0].error.as_deref()),
            ("night-shelf", "1.0.0", None)
        );
        assert_eq!(theme_of(&data, "night-shelf").unwrap().name, "Night Shelf");
        let looks = installed_looks(&data);
        assert_eq!((looks[0].theme.id.as_str(), looks[0].version.as_str()), ("night-shelf", "1.0.0"));
        assert!(looks[0].preview.ends_with("night-shelf/preview.webp"));
        assert!(matches!(install_package(&data, &pkg, "a file", None, false), Err(ThemeError::NeedsConfirmation { .. })));
        assert!(remove(&data, "night-shelf").unwrap());
        assert!(list_installed(&data).is_empty());
    }

    fn list(entries: Value) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({"index": 1, "type": INDEX_TYPE, "name": "Mine", "themes": entries})).unwrap()
    }

    fn entry() -> Value {
        let file = |url: &str| serde_json::json!({"url": url, "sha256": "a".repeat(64), "size": 10});
        serde_json::json!({
            "id": "night-shelf", "name": "Night Shelf", "version": "1.2.0", "format": 1, "author": "Me",
            "license": "MIT", "description": "Covers.", "tags": ["dark"], "layouts": ["carousel", "hologram"],
            "repo": "https://github.com/me/night-shelf/tree/0123/night-shelf",
            "preview": file("https://a.org/p.webp"), "package": file("https://a.org/night-shelf-1.2.0.heronite-console-theme"),
        })
    }

    #[test]
    fn a_list_of_console_themes() {
        let index = parse_index(&list(serde_json::json!([entry()]))).unwrap();
        let e = index.get("night-shelf").unwrap();
        assert_eq!((e.version.to_string(), e.layouts.clone()), ("1.2.0".into(), vec!["carousel".to_string()]), "unknown layouts left out");
        assert!(e.supported());
        assert!(matches!(parse_index(&list(serde_json::json!([entry(), entry()]))), Err(IndexError::Invalid(_))));
        let mut wrong = serde_json::from_slice::<Value>(&list(serde_json::json!([]))).unwrap();
        wrong["type"] = serde_json::json!("themes");
        assert!(matches!(parse_index(&serde_json::to_vec(&wrong).unwrap()), Err(IndexError::WrongType(_))));
        for (key, bad) in [
            ("package", serde_json::json!({"url": "http://a.org/x", "sha256": "a".repeat(64), "size": 1})),
            ("version", serde_json::json!("1.2")),
        ] {
            let mut e = entry();
            e[key] = bad;
            assert!(parse_index(&list(serde_json::json!([e]))).is_err(), "{key}");
        }
    }

    #[test]
    fn updates_come_from_the_list_a_theme_came_from() {
        let index = parse_index(&list(serde_json::json!([entry()]))).unwrap();
        let copy = ConsoleListCopy { url: "https://a.org/i.json".into(), index: Some(index), read_at: None, error: None };
        let theme = |version: &str, list: Option<&str>| InstalledConsoleTheme {
            id: "night-shelf".into(),
            dir: PathBuf::new(),
            name: "Night Shelf".into(),
            version: version.into(),
            record: Some(ThemeInstallRecord { version: version.into(), list: list.map(str::to_owned), ..Default::default() }),
            error: None,
        };
        assert_eq!(updates(&copy, &[theme("1.0.0", Some("https://a.org/i.json"))]).len(), 1);
        assert!(updates(&copy, &[theme("1.2.0", Some("https://a.org/i.json"))]).is_empty());
        assert!(updates(&copy, &[theme("1.0.0", None)]).is_empty(), "from a file: no list's updates");
    }

    #[test]
    fn a_zip_with_one_folder_on_top_reads() {
        let m = manifest("");
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, bytes) in [(MANIFEST, m.as_bytes()), (PREVIEW, PREVIEW_WEBP)] {
            w.start_file(format!("night-shelf/{name}"), zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(bytes).unwrap();
        }
        let bytes = w.finish().unwrap().into_inner();
        assert_eq!(read_zip(&bytes).unwrap().id(), "night-shelf");
    }
}
