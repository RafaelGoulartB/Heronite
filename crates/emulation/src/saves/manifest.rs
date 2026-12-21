//! The `format: 1` manifest inside every backup folder and the folder naming
//! rules shared by backups, lists and restores.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Version of the on-disk manifest.
pub const FORMAT: u32 = 1;
/// Written by this engine; the old helper script's manifests lack it (kept
/// read-only and never taken as the newest backup of the engine).
pub const WRITER: &str = "heronite-saves";
pub const MANIFEST_NAME: &str = "manifest.json";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ManifestFile {
    /// `prefix`, `install`, `userdata`, `home` or `absolute`.
    #[serde(default)]
    pub root: String,
    /// Path inside the root (forward slashes); the full path for `absolute`.
    #[serde(default)]
    pub rel: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub mtime_ns: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    #[serde(default)]
    pub format: u32,
    #[serde(default)]
    pub app: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub created: String,
    /// `auto` | `periodic` | `manual` | `pre-restore`.
    #[serde(default)]
    pub mode: String,
    /// Absolute base folder of each root kind at backup time.
    #[serde(default)]
    pub roots: IndexMap<String, String>,
    #[serde(default)]
    pub files: Vec<ManifestFile>,
    /// [`WRITER`] for backups of this engine; empty for the old script's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub writer: String,
    /// Name given in the Backups list.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
    /// Locked backups are never removed automatically.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

impl Manifest {
    pub fn is_own(&self) -> bool {
        self.writer == WRITER && self.format == FORMAT
    }

    pub fn is_valid(&self) -> bool {
        self.format == FORMAT
    }

    /// All files' sizes added.
    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    pub fn has_file(&self, root: &str, rel: &str) -> bool {
        self.files.iter().any(|f| f.root == root && f.rel == rel)
    }
}

/// Reads `<dir>/manifest.json`; `None` when missing or not a `format: 1` one.
pub fn read_manifest(dir: &Path) -> Option<Manifest> {
    let text = fs::read_to_string(dir.join(MANIFEST_NAME)).ok()?;
    let m: Manifest = serde_json::from_str(&text).ok()?;
    m.is_valid().then_some(m)
}

/// Writes the manifest through a temporary file in the same folder, so a
/// crash never leaves a half-written one.
pub fn write_manifest(dir: &Path, manifest: &Manifest) -> io::Result<()> {
    let path = dir.join(MANIFEST_NAME);
    let text = serde_json::to_string_pretty(manifest).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    write_bytes_atomic(&path, text.as_bytes())
}

fn clean_component(s: &str) -> String {
    s.chars().map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }).collect()
}

/// A single path component safe to create on every filesystem.
pub fn sanitize_component(s: &str, fallback: &str) -> String {
    let cleaned = clean_component(s);
    let trimmed = cleaned.trim().trim_end_matches('.').trim();
    let chosen: String = if trimmed.is_empty() { fallback.to_string() } else { trimmed.to_string() };
    let out: String = chosen.chars().take(120).collect();
    if out.is_empty() || out.chars().all(|c| c == '.') {
        "_".into()
    } else {
        out
    }
}

/// The game's folder name: `<title> [<first 8 chars of app or whole app>]`.
pub fn game_folder(title: &str, app: &str) -> String {
    let app = app.trim();
    let tag: String = app.chars().take(8).collect();
    let name = title.trim();
    let name = if name.is_empty() { app } else { name };
    format!("{} [{}]", sanitize_component(name, "Game"), sanitize_component(&tag, "_"))
}

/// The folder name of one backup inside the game folder.
pub fn backup_folder_name(mode: &str, stamp: &str) -> String {
    if mode == "pre-restore" {
        format!("pre-{stamp}")
    } else {
        stamp.to_string()
    }
}

/// A fresh backup folder under `game_dir`, adding `-1`, `-2`... on a clash.
pub fn unique_backup_dir(game_dir: &Path, mode: &str, stamp: &str) -> PathBuf {
    let base = backup_folder_name(mode, stamp);
    let mut candidate = game_dir.join(&base);
    let mut n = 1u32;
    while candidate.exists() {
        candidate = game_dir.join(format!("{base}-{n}"));
        n += 1;
    }
    candidate
}

/// UTC stamp used in backup folder names (`20261217T094451Z`).
pub fn backup_stamp() -> String {
    chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string()
}

/// Map a manifest root kind to the folder name it gets inside a backup.
pub fn safe_root(root: &str) -> Option<&'static str> {
    match root {
        "prefix" => Some("prefix"),
        "install" => Some("install"),
        "userdata" => Some("userdata"),
        "home" => Some("home"),
        "absolute" => Some("absolute"),
        _ => None,
    }
}

/// Where a file of the backup is stored **inside** its root folder:
/// `<backup>/<root>/<this>`. Root-relative paths keep their shape; absolute
/// paths get every component folded into safe names. Returns `None` for
/// paths that try to climb out or carry a drive prefix where one is not
/// allowed.
pub fn storage_rel(root: &str, rel: &str) -> Option<PathBuf> {
    let rel = rel.replace('\\', "/");
    let mut out = PathBuf::new();
    if root != "absolute" {
        if rel.starts_with('/') {
            return None;
        }
        for part in rel.split('/') {
            if part.is_empty() || part == "." {
                continue;
            }
            if part == ".." || part.contains(':') {
                return None;
            }
            out.push(part);
        }
    } else {
        for part in rel.split('/') {
            if part.is_empty() || part == "." {
                continue;
            }
            if part == ".." {
                return None;
            }
            let clean: String = part
                .chars()
                .map(|c| if c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
                .collect();
            if !clean.is_empty() {
                out.push(clean);
            }
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

/// The path of a manifest entry inside its backup folder:
/// `<backup>/<root>/<folded rel>`.
pub fn stored_rel(root: &str, rel: &str) -> Option<PathBuf> {
    let dir = safe_root(root)?;
    let inner = storage_rel(root, rel)?;
    Some(PathBuf::from(dir).join(inner))
}

/// Nanoseconds since the Unix epoch of `meta`'s modification time (`0` when
/// unavailable).
pub fn mtime_ns(meta: &fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos().min(u64::MAX as u128) as u64).unwrap_or(0)
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 15) as usize] as char);
    }
    out
}

/// SHA-256 of a whole file as lower-case hex.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut f = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex(&hasher.finalize())
}

/// Copies `src` to `dst` (creating parent folders) while hashing it. Returns
/// `(size, sha256 hex, mtime_ns of the source)`.
pub fn copy_file_hashing(src: &Path, dst: &Path) -> io::Result<(u64, String, u64)> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut input = fs::File::open(src)?;
    let meta = input.metadata()?;
    let mut output = fs::File::create(dst)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        output.write_all(&buf[..n])?;
        total += n as u64;
    }
    output.sync_all()?;
    Ok((total, hex(&hasher.finalize()), mtime_ns(&meta)))
}

fn temp_sibling(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    path.with_file_name(format!(".{name}.heronite-tmp-{}", uuid::Uuid::new_v4().simple()))
}

/// Writes bytes to `path` through a temporary file next to it.
pub fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = temp_sibling(path);
    let written = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        heronite_platform::fs::rename_replacing(&tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// Copies a whole file to `path` through a temporary file next to it.
pub fn copy_file_atomic(src: &Path, path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = temp_sibling(path);
    let written = (|| {
        let mut input = fs::File::open(src)?;
        let mut output = fs::File::create(&tmp)?;
        io::copy(&mut input, &mut output)?;
        output.sync_all()?;
        drop(output);
        heronite_platform::fs::rename_replacing(&tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// Removes a folder, tolerating one that is already gone.
pub fn remove_dir_all_if_exists(dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// ISO UTC timestamp for `created` / `lastBackupAt`.
pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[allow(dead_code)]
pub fn modified(dir: &Path) -> Option<SystemTime> {
    fs::metadata(dir).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn safe_root_and_storage_rel_reject_traversal_and_unknown_roots() {
        for root in ["prefix", "install", "userdata", "home", "absolute"] {
            assert!(safe_root(root).is_some(), "{root}");
        }
        assert_eq!(safe_root("bogus"), None);
        assert_eq!(safe_root("Prefix"), None);
        assert_eq!(safe_root("../prefix"), None);

        assert_eq!(storage_rel("prefix", "drive_c/users/steamuser/save.dat"), Some(PathBuf::from("drive_c/users/steamuser/save.dat")));
        assert_eq!(storage_rel("prefix", "drive_c\\users\\steamuser\\save.dat"), Some(PathBuf::from("drive_c/users/steamuser/save.dat")));
        assert_eq!(storage_rel("prefix", "a//b/./c"), Some(PathBuf::from("a/b/c")));
        assert_eq!(storage_rel("prefix", "/etc/passwd"), None);
        assert_eq!(storage_rel("prefix", "C:/Windows"), None);
        assert_eq!(storage_rel("prefix", "a/../../b"), None);
        assert_eq!(storage_rel("prefix", ".."), None);
        assert_eq!(storage_rel("prefix", ""), None);
        assert_eq!(storage_rel("prefix", "."), None);

        assert_eq!(storage_rel("absolute", "/home/u/My Saves/a.sav"), Some(PathBuf::from("home/u/My Saves/a.sav")));
        assert_eq!(storage_rel("absolute", "/home/u/a:b*c?.sav"), Some(PathBuf::from("home/u/a_b_c_.sav")));
        assert_eq!(storage_rel("absolute", "/home/../etc/passwd"), None);
        assert_eq!(storage_rel("absolute", "/"), None);

        assert_eq!(stored_rel("install", "Saves/a.sav"), Some(PathBuf::from("install/Saves/a.sav")));
        assert_eq!(stored_rel("bogus", "a.sav"), None);
        assert_eq!(stored_rel("home", "../a.sav"), None);
    }

    #[test]
    fn manifest_round_trips_and_distinguishes_writer_and_format() {
        let dir = tempfile::tempdir().unwrap();
        let mut roots = IndexMap::new();
        roots.insert("home".into(), "/home/u".into());
        roots.insert("prefix".into(), "/pfx".into());
        let m = Manifest {
            format: FORMAT,
            app: "g".into(),
            title: "Game".into(),
            created: "2026-01-01T00:00:00.000Z".into(),
            mode: "auto".into(),
            roots,
            files: vec![ManifestFile { root: "home".into(), rel: "save.sav".into(), size: 4, mtime_ns: 123, sha256: "abcd".into() }],
            writer: WRITER.into(),
            comment: "before boss".into(),
            locked: true,
        };
        write_manifest(dir.path(), &m).unwrap();
        let read = read_manifest(dir.path()).unwrap();
        assert_eq!(read, m);
        assert!(read.is_own() && read.is_valid());
        assert_eq!(read.total_bytes(), 4);
        assert!(read.has_file("home", "save.sav"));
        assert!(!read.has_file("home", "other.sav"));
        assert!(!read.has_file("prefix", "save.sav"));

        let legacy = Manifest { writer: String::new(), format: FORMAT, ..m.clone() };
        write_manifest(dir.path(), &legacy).unwrap();
        let read = read_manifest(dir.path()).unwrap();
        assert!(read.is_valid());
        assert!(!read.is_own());

        fs::write(dir.path().join(MANIFEST_NAME), r#"{"format":1,"title":"Old"}"#).unwrap();
        let read = read_manifest(dir.path()).unwrap();
        assert!(read.is_valid());
        assert!(!read.is_own());

        fs::write(dir.path().join(MANIFEST_NAME), r#"{"format":2,"writer":"heronite-saves"}"#).unwrap();
        assert!(read_manifest(dir.path()).is_none());
        assert!(!Manifest { format: 2, ..Default::default() }.is_valid());
        assert!(read_manifest(&dir.path().join("missing")).is_none());
    }

    #[test]
    fn unique_backup_dir_appends_suffixes_and_sanitizes_folder_names() {
        let dir = tempfile::tempdir().unwrap();
        let game_dir = dir.path().join("Game");
        fs::create_dir_all(&game_dir).unwrap();
        let stamp = "20260101T000000Z";
        let first = unique_backup_dir(&game_dir, "auto", stamp);
        assert_eq!(first, game_dir.join(stamp));
        fs::create_dir_all(&first).unwrap();
        let second = unique_backup_dir(&game_dir, "auto", stamp);
        assert_eq!(second, game_dir.join(format!("{stamp}-1")));
        fs::create_dir_all(&second).unwrap();
        let third = unique_backup_dir(&game_dir, "auto", stamp);
        assert_eq!(third, game_dir.join(format!("{stamp}-2")));
        assert_eq!(unique_backup_dir(&game_dir, "pre-restore", stamp), game_dir.join(format!("pre-{stamp}")));
        assert_eq!(backup_folder_name("periodic", stamp), stamp);
        assert_eq!(backup_folder_name("pre-restore", stamp), format!("pre-{stamp}"));

        assert_eq!(sanitize_component(" A/B:C*D?E\"F<G>H|I ", "Game"), "A_B_C_D_E_F_G_H_I");
        assert_eq!(sanitize_component("  name.  ", "Game"), "name");
        assert_eq!(sanitize_component("...", "Game"), "Game");
        assert_eq!(sanitize_component("", "Game"), "Game");
        assert_eq!(sanitize_component(&"a".repeat(200), "Game").len(), 120);
        assert_eq!(sanitize_component("tab\there", "Game"), "tab_here");

        assert_eq!(game_folder("Dead Cells", "app123456789"), "Dead Cells [app12345]");
        assert_eq!(game_folder("", "app123456789"), "app123456789 [app12345]");
        assert_eq!(game_folder("A/B", "g"), "A_B [g]");

        let stamp = backup_stamp();
        assert_eq!(stamp.len(), 16, "{stamp}");
        assert!(stamp.ends_with('Z') && stamp.as_bytes()[8] == b'T', "{stamp}");
    }

    #[test]
    fn atomic_file_helpers_hash_and_leave_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("a/b/out.bin");
        write_bytes_atomic(&nested, b"hello").unwrap();
        assert_eq!(fs::read(&nested).unwrap(), b"hello");
        write_bytes_atomic(&nested, b"replaced").unwrap();
        assert_eq!(fs::read(&nested).unwrap(), b"replaced");
        let dir_names = |path: &Path| -> BTreeSet<String> {
            fs::read_dir(path).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()
        };
        assert_eq!(dir_names(nested.parent().unwrap()), BTreeSet::from(["out.bin".to_string()]));

        let missing = dir.path().join("missing.bin");
        let error = copy_file_atomic(&missing, &nested).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read(&nested).unwrap(), b"replaced");
        assert_eq!(dir_names(nested.parent().unwrap()), BTreeSet::from(["out.bin".to_string()]));

        let src = dir.path().join("src.bin");
        fs::write(&src, b"source bytes").unwrap();
        let dst = dir.path().join("copy/dst.bin");
        copy_file_atomic(&src, &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"source bytes");

        let hashed = dir.path().join("hashed.bin");
        let (size, sha, mtime) = copy_file_hashing(&src, &hashed).unwrap();
        assert_eq!(size, 12);
        assert_eq!(sha, sha256_bytes(b"source bytes"));
        assert_eq!(sha, sha256_file(&src).unwrap());
        assert_eq!(mtime, mtime_ns(&fs::metadata(&src).unwrap()));

        assert_eq!(sha256_bytes(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(&[0x00, 0x0f, 0xff]), "000fff");

        let removed = dir.path().join("removed");
        fs::create_dir_all(removed.join("deep")).unwrap();
        fs::write(removed.join("deep/x"), b"x").unwrap();
        remove_dir_all_if_exists(&removed).unwrap();
        assert!(!removed.exists());
        remove_dir_all_if_exists(&removed).unwrap();
    }
}
