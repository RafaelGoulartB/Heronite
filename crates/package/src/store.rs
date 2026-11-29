//! Installed extensions of one kind: `<root>/<id>/` holds one package's
//! files. A folder is replaced whole: the new one is written beside it
//! (`.tmp-<id>-<stamp>`) and swapped in by renames (the old one set aside as
//! `.old-<id>-<stamp>` meanwhile), so a crash leaves the old or the new one,
//! never half of each; [`recover`] puts back what a crash interrupted.
//!
//! One lock serialises every change under every root of this process, so
//! [`recover`] never takes an install in progress for one a crash
//! interrupted.

use std::io;
use std::path::{Path, PathBuf};

// Windows refuses a rename for a moment while an antivirus or the indexer
// holds a file of the folder: tried again there.
use heronite_platform::fs::rename_replacing;
use parking_lot::Mutex;

use crate::archive::zip_parts;
use crate::id::{is_windows_reserved, valid_id};

/// Held while folders are written, swapped, deleted or put back.
static CHANGING: Mutex<()> = Mutex::new(());

const TMP: &str = ".tmp-";
const OLD: &str = ".old-";

fn stamp() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

fn invalid(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

/// `rel` (`/`-separated, relative) as a path under `dir`, refusing anything
/// that leaves it or that Windows cannot hold.
fn safe_join(dir: &Path, rel: &str) -> io::Result<PathBuf> {
    if rel.split('/').any(str::is_empty) {
        return Err(invalid(format!("\"{rel}\" is not a file's path")));
    }
    let parts = zip_parts(rel).map_err(|p| invalid(format!("{p} is not a path inside the package")))?;
    if parts.is_empty() {
        return Err(invalid(format!("\"{rel}\" names no file")));
    }
    if let Some(bad) = parts.iter().find(|p| is_windows_reserved(p)) {
        return Err(invalid(format!("{rel}: \"{bad}\" is a name Windows cannot hold")));
    }
    Ok(parts.iter().fold(dir.to_path_buf(), |p, part| p.join(part)))
}

/// Writes `files` (`/`-separated relative paths such as `theme.toml` or
/// `fonts/x.ttf`, and their bytes) as the folder `<root>/<id>`, replacing
/// the one there. Returns that folder. An id that is not [`valid_id`], or a
/// path that leaves the folder, writes nothing.
pub fn atomic_install(root: &Path, id: &str, files: &[(String, Vec<u8>)]) -> io::Result<PathBuf> {
    if !valid_id(id) {
        return Err(invalid(format!("\"{id}\" is not an id")));
    }
    let _changing = CHANGING.lock();
    std::fs::create_dir_all(root)?;
    let stamp = stamp();
    let tmp = root.join(format!("{TMP}{id}-{stamp}"));
    std::fs::create_dir(&tmp)?;
    let written = (|| {
        // One file on a system that ignores case (Windows, macOS).
        let mut seen = std::collections::HashSet::new();
        for (rel, bytes) in files {
            if !seen.insert(rel.to_lowercase()) {
                return Err(invalid(format!("{rel} is given twice")));
            }
            let path = safe_join(&tmp, rel)?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, bytes)?;
        }
        Ok(())
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    let target = root.join(id);
    if target.exists() {
        let old = root.join(format!("{OLD}{id}-{stamp}"));
        if let Err(e) = rename_replacing(&target, &old) {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
        if let Err(e) = rename_replacing(&tmp, &target) {
            let _ = rename_replacing(&old, &target);
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
        let _ = std::fs::remove_dir_all(&old);
    } else if let Err(e) = rename_replacing(&tmp, &target) {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    Ok(target)
}

/// Puts back what an interrupted install under `root` left: a replaced
/// folder whose new one never arrived is renamed back, half-written folders
/// and old ones whose new one did arrive are deleted. Call it when the
/// installed extensions are loaded at startup, not on every read.
pub fn recover(root: &Path) {
    let _changing = CHANGING.lock();
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(TMP) {
            let _ = std::fs::remove_dir_all(entry.path());
        } else if let Some(rest) = name.strip_prefix(OLD) {
            // `<id>-<pid>-<nanos>`: the id may have dashes of its own.
            let id = rest.rsplitn(3, '-').nth(2).unwrap_or("");
            let target = root.join(id);
            if valid_id(id) && !target.exists() {
                let _ = rename_replacing(&entry.path(), &target);
            } else {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// Deletes the folder `<root>/<id>`; `false` when there was none (or `id`
/// is not an id).
pub fn delete(root: &Path, id: &str) -> io::Result<bool> {
    if !valid_id(id) {
        return Ok(false);
    }
    let _changing = CHANGING.lock();
    let dir = root.join(id);
    if !dir.is_dir() {
        return Ok(false);
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(true)
}

/// The folders under `root` named by a valid id, by name. Only reads: what
/// an interrupted install left is put back by [`recover`].
pub fn folders(root: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    let mut out: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            valid_id(&name).then(|| (name, e.path()))
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
        list.iter().map(|(n, b)| (n.to_string(), b.to_vec())).collect()
    }

    #[test]
    fn installs_nested_files_and_replaces_whole() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("extensions/themes");
        let first = files(&[("theme.toml", b"v1"), ("fonts/x.ttf", b"font"), ("layouts/deep/focus.xml", b"<x/>")]);
        let at = atomic_install(&root, "nord", &first).unwrap();
        assert_eq!(at, root.join("nord"));
        assert_eq!(std::fs::read(at.join("fonts/x.ttf")).unwrap(), b"font");
        assert_eq!(std::fs::read(at.join("layouts/deep/focus.xml")).unwrap(), b"<x/>");
        atomic_install(&root, "nord", &files(&[("theme.toml", b"v2")])).unwrap();
        assert_eq!(std::fs::read(at.join("theme.toml")).unwrap(), b"v2");
        assert!(!at.join("fonts").exists(), "nothing of the old one stays");
        let left: Vec<String> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, ["nord"], "no temp or old folder left");
        assert_eq!(folders(&root), [("nord".to_owned(), root.join("nord"))]);
    }

    #[test]
    fn a_bad_id_or_path_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("t");
        for bad in ["../evil", "Nord", "a", "a/b", ""] {
            assert_eq!(
                atomic_install(&root, bad, &files(&[("theme.toml", b"x")])).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "{bad}"
            );
        }
        atomic_install(&root, "nord", &files(&[("theme.toml", b"v1")])).unwrap();
        for evil in ["../escape.txt", "/abs.txt", "a/../../x", "a\\b", "C:/x", "fonts/CON", "", "dir/", "a//b", "Theme.toml"] {
            let r = atomic_install(&root, "nord", &files(&[("theme.toml", b"v2"), (evil, b"x")]));
            assert_eq!(r.unwrap_err().kind(), io::ErrorKind::InvalidInput, "{evil}");
        }
        assert_eq!(std::fs::read(root.join("nord/theme.toml")).unwrap(), b"v1", "the installed one is untouched");
        assert!(!dir.path().join("escape.txt").exists() && !root.join("escape.txt").exists());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1, "the half-written folder is gone");
    }

    #[test]
    fn recover_puts_back_what_a_crash_left() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // Crashed while writing: the temp folder goes.
        std::fs::create_dir_all(root.join(".tmp-nord-1-2/fonts")).unwrap();
        // Crashed between the two renames: the old one comes back.
        std::fs::create_dir_all(root.join(".old-my-theme-1-3")).unwrap();
        std::fs::write(root.join(".old-my-theme-1-3/theme.toml"), "old").unwrap();
        // Crashed after the new one arrived: the old one goes.
        std::fs::create_dir_all(root.join("dracula")).unwrap();
        std::fs::write(root.join("dracula/theme.toml"), "new").unwrap();
        std::fs::create_dir_all(root.join(".old-dracula-1-4")).unwrap();
        // Not ours to judge: an odd name is deleted, never renamed outside.
        std::fs::create_dir_all(root.join(".old-..-1-5")).unwrap();
        recover(root);
        assert!(!root.join(".tmp-nord-1-2").exists());
        assert_eq!(std::fs::read_to_string(root.join("my-theme/theme.toml")).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(root.join("dracula/theme.toml")).unwrap(), "new");
        assert!(!root.join(".old-dracula-1-4").exists() && !root.join(".old-..-1-5").exists());
        let ids: Vec<String> = folders(root).into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, ["dracula", "my-theme"]);
        recover(&root.join("missing"));
    }

    #[test]
    fn delete_only_an_installed_id() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("t");
        atomic_install(&root, "nord", &files(&[("theme.toml", b"x")])).unwrap();
        assert!(!delete(&root, "..").unwrap());
        assert!(!delete(&root, "other").unwrap());
        assert!(delete(&root, "nord").unwrap());
        assert!(!root.join("nord").exists());
        assert!(!delete(&root, "nord").unwrap());
    }

    #[test]
    fn folders_lists_ids_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for name in ["nord", ".kept", ".tmp-x-1-2", "Not_An_Id", "b-theme"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        std::fs::write(root.join("file-id"), "x").unwrap();
        let ids: Vec<String> = folders(root).into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, ["b-theme", "nord"]);
        assert!(folders(&root.join("missing")).is_empty());
    }
}
