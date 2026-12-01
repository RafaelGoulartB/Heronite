//! A general extension's package: a `.heronite-ext` zip, or its folder
//! unpacked. It holds `extension.toml`, the modules (`.js`/`.mjs`, in
//! folders too), optionally `icon.png` or `icon.svg`, `README.md` and a
//! licence, and its assets under `assets/` (pictures, sounds, videos,
//! fonts and data files, see [`AssetKind`]); nothing else. Every file is
//! checked before anything runs: the paths ([`heronite_package::archive`]
//! for a zip), the sizes (all the modules together at most
//! [`MAX_SCRIPTS`], each asset at most [`MAX_ASSET`] and all of them
//! [`MAX_ASSETS`]), the modules' and data files' text (UTF-8), a picture's
//! signature, the manifest, and its `main` among the modules.
//!
//! An asset is named by its path under `assets/`: `ext-asset:logo.png` in a
//! HUI frame is `assets/logo.png` ([`asset_path`]).

use std::collections::BTreeMap;
use std::path::Path;

use heronite_package::archive::{self, ZipLimits};
use heronite_package::id::{content_digest, is_windows_reserved, sha256_hex};

use crate::manifest::{self, Manifest, MANIFEST_FILE};
use crate::ExtError;

/// What a package file is called.
pub const PACKAGE_EXTENSION: &str = "heronite-ext";
pub const README: &str = "README.md";
pub const ICONS: [&str; 2] = ["icon.png", "icon.svg"];
pub const LICENSES: [&str; 3] = ["LICENSE", "LICENSE.md", "LICENSE.txt"];
/// What the host keeps beside an installed package's files; never part of
/// the package.
pub const RECORD: &str = "install.json";
/// All the modules together.
pub const MAX_SCRIPTS: u64 = 4 * 1024 * 1024;
/// The folder the assets are in.
pub const ASSETS_DIR: &str = "assets";
/// The largest one asset may be.
pub const MAX_ASSET: u64 = 24 * 1024 * 1024;
/// All the assets together.
pub const MAX_ASSETS: u64 = 40 * 1024 * 1024;
/// The largest zip read.
pub const MAX_ARCHIVE: u64 = 48 * 1024 * 1024;
const MAX_MANIFEST: u64 = 64 * 1024;
const MAX_TEXT_FILE: u64 = 64 * 1024;
const MAX_ICON: u64 = 256 * 1024;
const MAX_FILES: usize = 256;
const MAX_DEPTH: usize = 8;

const ZIP_LIMITS: ZipLimits = ZipLimits {
    max_archive_bytes: MAX_ARCHIVE,
    max_uncompressed_bytes: MAX_SCRIPTS + MAX_ASSETS + 1024 * 1024,
    max_entries: MAX_FILES,
    max_compression_ratio: 1000,
};

/// What an asset is, by its file's extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssetKind {
    /// `png`, `jpg`/`jpeg`, `webp`, `gif`, `svg`, `avif`.
    Image,
    /// `ogg`, `opus`, `mp3`, `wav`, `flac`, `m4a`.
    Audio,
    /// `mp4`, `webm`, `mkv`.
    Video,
    /// `ttf`, `otf`, `woff2`.
    Font,
    /// `json`, `txt`, `csv`, `xml`, `md` (UTF-8 text).
    Data,
}

impl AssetKind {
    /// The kind of the file at `path` (its extension, any case).
    pub fn of(path: &str) -> Option<Self> {
        let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
        Some(match ext.as_str() {
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "avif" => Self::Image,
            "ogg" | "opus" | "mp3" | "wav" | "flac" | "m4a" => Self::Audio,
            "mp4" | "webm" | "mkv" => Self::Video,
            "ttf" | "otf" | "woff2" => Self::Font,
            "json" | "txt" | "csv" | "xml" | "md" => Self::Data,
            _ => return None,
        })
    }
}

/// The kind of the package file `path` when it is an asset
/// (`assets/<path>` with a known extension).
pub fn asset_kind(path: &str) -> Option<AssetKind> {
    let rest = path.strip_prefix(ASSETS_DIR)?.strip_prefix('/')?;
    if rest.is_empty() {
        return None;
    }
    AssetKind::of(rest)
}

/// The file of asset `name` (its path under `assets/`, as `ext-asset:`
/// names it) in the installed package folder `dir`, when the name is a safe
/// path of a known kind and the file is there. Nothing outside `assets/` is
/// ever given.
pub fn asset_path(dir: &Path, name: &str) -> Option<std::path::PathBuf> {
    let name = name.trim_start_matches('/');
    heronite_ext_runtime::loader::check_path(name).ok()?;
    let rel = format!("{ASSETS_DIR}/{name}");
    asset_kind(&rel)?;
    let path = rel.split('/').fold(dir.to_path_buf(), |p, part| p.join(part));
    let meta = std::fs::symlink_metadata(&path).ok()?;
    meta.is_file().then_some(path)
}

/// The largest a file of `path` may be, or `None` for a file a package may
/// not have.
fn cap(path: &str) -> Option<u64> {
    if heronite_ext_runtime::loader::check_path(path).is_err() {
        return None;
    }
    if path.starts_with("assets/") {
        return asset_kind(path).map(|_| MAX_ASSET);
    }
    match path {
        MANIFEST_FILE => Some(MAX_MANIFEST),
        README => Some(MAX_TEXT_FILE),
        p if LICENSES.contains(&p) => Some(MAX_TEXT_FILE),
        p if ICONS.contains(&p) => Some(MAX_ICON),
        p if heronite_ext_runtime::loader::is_module_path(p) => Some(MAX_SCRIPTS),
        _ => None,
    }
}

/// A package, read and checked.
#[derive(Debug, Clone)]
pub struct ExtPackage {
    pub manifest: Manifest,
    pub manifest_text: String,
    /// The modules: path → text.
    pub scripts: BTreeMap<String, String>,
    pub readme: Option<String>,
    pub license: Option<(String, String)>,
    /// `icon.png` or `icon.svg` and its bytes.
    pub icon: Option<(String, Vec<u8>)>,
    /// The assets: package path (`assets/...`) → bytes.
    pub assets: BTreeMap<String, Vec<u8>>,
    /// SHA-256 (hex) of the zip as given; for a folder,
    /// [`content_digest`] of its files.
    pub sha256: String,
    /// [`content_digest`] of the files (what an installed folder is checked
    /// against when it is loaded).
    pub content_sha256: String,
}

impl ExtPackage {
    /// Every file, as installed.
    pub fn files(&self) -> Vec<(String, Vec<u8>)> {
        let mut out = vec![(MANIFEST_FILE.to_owned(), self.manifest_text.clone().into_bytes())];
        out.extend(self.scripts.iter().map(|(p, s)| (p.clone(), s.clone().into_bytes())));
        if let Some(r) = &self.readme {
            out.push((README.to_owned(), r.clone().into_bytes()));
        }
        if let Some((name, text)) = &self.license {
            out.push((name.clone(), text.clone().into_bytes()));
        }
        if let Some((name, bytes)) = &self.icon {
            out.push((name.clone(), bytes.clone()));
        }
        out.extend(self.assets.iter().map(|(p, b)| (p.clone(), b.clone())));
        out
    }

    /// The assets' total size, bytes.
    pub fn assets_bytes(&self) -> u64 {
        self.assets.values().map(|b| b.len() as u64).sum()
    }

    /// The modules' total size, bytes.
    pub fn scripts_bytes(&self) -> u64 {
        self.scripts.values().map(|s| s.len() as u64).sum()
    }
}

/// Reads the package at `path`: a folder, or a zip (`.heronite-ext`).
pub fn read(path: &Path) -> Result<ExtPackage, ExtError> {
    let meta = std::fs::metadata(path).map_err(|e| ExtError::Package(format!("{}: {e}", path.display())))?;
    if meta.is_dir() {
        let files = read_folder(path, &[])?;
        let digest = content_digest(&files);
        assemble(files, digest)
    } else {
        if meta.len() > MAX_ARCHIVE {
            return Err(ExtError::Package(format!("the package is larger than {MAX_ARCHIVE} bytes")));
        }
        let bytes = std::fs::read(path).map_err(|e| ExtError::Package(format!("{}: {e}", path.display())))?;
        read_zip(&bytes)
    }
}

/// Reads a package from its zip's bytes.
pub fn read_zip(bytes: &[u8]) -> Result<ExtPackage, ExtError> {
    let digest = sha256_hex(bytes);
    let files = archive::read_zip_entries(bytes, ZIP_LIMITS, cap)?;
    assemble(files, digest)
}

/// Reads an installed package's folder (its files, not [`RECORD`]).
pub fn read_installed(dir: &Path) -> Result<ExtPackage, ExtError> {
    let files = read_folder(dir, &[RECORD])?;
    let digest = content_digest(&files);
    assemble(files, digest)
}

/// Builds a package from files already in memory (`/`-separated paths);
/// `sha256` is what it is known by.
pub fn from_files(files: Vec<(String, Vec<u8>)>, sha256: Option<String>) -> Result<ExtPackage, ExtError> {
    for (path, bytes) in &files {
        let max = cap(path).ok_or_else(|| ExtError::Package(format!("unexpected file: {path}")))?;
        if bytes.len() as u64 > max {
            return Err(ExtError::Package(format!("{path} is larger than {max} bytes")));
        }
    }
    let digest = sha256.unwrap_or_else(|| content_digest(&files));
    assemble(files, digest)
}

/// The files of folder `dir` (recursively, no links), leaving out `skip`
/// at its top and anything whose name starts with a dot (`.git`).
fn read_folder(dir: &Path, skip: &[&str]) -> Result<Vec<(String, Vec<u8>)>, ExtError> {
    let mut out = Vec::new();
    let mut total = 0u64;
    walk(dir, "", 0, skip, &mut out, &mut total)?;
    Ok(out)
}

fn walk(dir: &Path, prefix: &str, depth: usize, skip: &[&str], out: &mut Vec<(String, Vec<u8>)>, total: &mut u64) -> Result<(), ExtError> {
    if depth > MAX_DEPTH {
        return Err(ExtError::Package(format!("{prefix} is nested more than {MAX_DEPTH} folders deep")));
    }
    let entries = std::fs::read_dir(dir).map_err(|e| ExtError::Package(format!("{}: {e}", dir.display())))?;
    let mut names: Vec<_> = entries.flatten().collect();
    names.sort_by_key(|e| e.file_name());
    for entry in names {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || (prefix.is_empty() && skip.contains(&name.as_str())) {
            continue;
        }
        if is_windows_reserved(&name) {
            return Err(ExtError::Package(format!("unsafe path: {prefix}{name} (a name Windows cannot hold)")));
        }
        let rel = format!("{prefix}{name}");
        let kind = entry.file_type().map_err(|e| ExtError::Package(format!("{rel}: {e}")))?;
        if kind.is_symlink() {
            return Err(ExtError::Package(format!("unexpected file: {rel} (a link)")));
        }
        if kind.is_dir() {
            walk(&entry.path(), &format!("{rel}/"), depth + 1, skip, out, total)?;
            continue;
        }
        let max = cap(&rel).ok_or_else(|| ExtError::Package(format!("unexpected file: {rel}")))?;
        if out.len() >= MAX_FILES {
            return Err(ExtError::Package(format!("more than {MAX_FILES} files")));
        }
        let file = std::fs::File::open(entry.path()).map_err(|e| ExtError::Package(format!("{rel}: {e}")))?;
        let bytes = archive::read_capped(file, max, &rel)?;
        *total += bytes.len() as u64;
        if *total > ZIP_LIMITS.max_uncompressed_bytes {
            return Err(ExtError::Package(format!("its files are larger than {} bytes together", ZIP_LIMITS.max_uncompressed_bytes)));
        }
        out.push((rel, bytes));
    }
    Ok(())
}

fn text(path: &str, bytes: Vec<u8>) -> Result<String, ExtError> {
    String::from_utf8(bytes).map_err(|_| ExtError::Package(format!("{path} is not UTF-8 text")))
}

fn assemble(files: Vec<(String, Vec<u8>)>, sha256: String) -> Result<ExtPackage, ExtError> {
    let content_sha256 = content_digest(&files);
    let mut manifest_text = None;
    let mut scripts = BTreeMap::new();
    let mut readme = None;
    let mut license = None;
    let mut icon = None;
    let mut assets = BTreeMap::new();
    for (path, bytes) in files {
        if let Some(kind) = asset_kind(&path) {
            check_asset(&path, kind, &bytes)?;
            assets.insert(path, bytes);
            continue;
        }
        match path.as_str() {
            MANIFEST_FILE => manifest_text = Some(text(&path, bytes)?),
            README => readme = Some(text(&path, bytes)?),
            p if LICENSES.contains(&p) => {
                if license.is_some() {
                    return Err(ExtError::Package("more than one licence file".into()));
                }
                license = Some((path.clone(), text(&path, bytes)?));
            }
            p if ICONS.contains(&p) => {
                if icon.is_some() {
                    return Err(ExtError::Package("both icon.png and icon.svg".into()));
                }
                let ok = if p == "icon.png" {
                    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                } else {
                    std::str::from_utf8(&bytes).is_ok_and(|s| s.contains("<svg"))
                };
                if !ok {
                    return Err(ExtError::Package(format!("{p} is not a {} picture", if p == "icon.png" { "PNG" } else { "SVG" })));
                }
                icon = Some((path, bytes));
            }
            p if heronite_ext_runtime::loader::is_module_path(p) => {
                scripts.insert(path.clone(), text(&path, bytes)?);
            }
            _ => return Err(ExtError::Package(format!("unexpected file: {path}"))),
        }
    }
    let manifest_text = manifest_text.ok_or_else(|| ExtError::Package(format!("{MANIFEST_FILE} is missing")))?;
    let manifest = manifest::parse(&manifest_text)?;
    let total: u64 = scripts.values().map(|s| s.len() as u64).sum();
    if total > MAX_SCRIPTS {
        return Err(ExtError::Package(format!("its modules are larger than {MAX_SCRIPTS} bytes together")));
    }
    if !scripts.contains_key(&manifest.main) {
        return Err(ExtError::Package(format!("main {} is not in the package", manifest.main)));
    }
    let assets_total: u64 = assets.values().map(|b: &Vec<u8>| b.len() as u64).sum();
    if assets_total > MAX_ASSETS {
        return Err(ExtError::Package(format!("its assets are larger than {MAX_ASSETS} bytes together")));
    }
    Ok(ExtPackage { manifest, manifest_text, scripts, readme, license, icon, assets, sha256, content_sha256 })
}

/// An asset's bytes are what its name says: a picture starts with its
/// format's signature, a data file is UTF-8 text. Sounds, videos and fonts
/// are only size-checked here (their players read them defensively).
fn check_asset(path: &str, kind: AssetKind, bytes: &[u8]) -> Result<(), ExtError> {
    let bad = |what: &str| Err(ExtError::Package(format!("{path} is not {what}")));
    match kind {
        AssetKind::Image => {
            let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
            let ok = match ext.as_str() {
                "png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
                "jpg" | "jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
                "gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
                "webp" => bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
                "avif" => bytes.len() >= 12 && &bytes[4..8] == b"ftyp",
                "svg" => std::str::from_utf8(bytes).is_ok_and(|s| s.contains("<svg")),
                _ => false,
            };
            if ok {
                Ok(())
            } else {
                bad(&format!("a {} picture", ext.to_ascii_uppercase()))
            }
        }
        AssetKind::Data if std::str::from_utf8(bytes).is_err() => bad("UTF-8 text"),
        _ => Ok(()),
    }
}

#[cfg(test)]
#[path = "package_tests.rs"]
mod tests;
