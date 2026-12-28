//! Small file-system helpers shared by the install, conflict and overwrite
//! code.

use std::fs;
use std::io;
use std::path::Path;

/// Calls `f(relative path with '/', metadata)` for every entry of `root` that
/// is not a folder (files, links, devices), depth first.
pub(crate) fn walk_files(root: &Path, f: &mut dyn FnMut(&str, &fs::Metadata)) {
    fn rec(dir: &Path, rel: &str, f: &mut dyn FnMut(&str, &fs::Metadata)) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let Ok(meta) = e.path().symlink_metadata() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            let path = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            if meta.is_dir() {
                rec(&e.path(), &path, f);
            } else {
                f(&path, &meta);
            }
        }
    }
    rec(root, "", f);
}

/// Names equal ignoring case (Windows mods against Linux folders).
pub(crate) fn same_name(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

/// The extension of a file name without the dot, lower case; `""` when there
/// is none.
pub(crate) fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default()
}

/// Finds a regular file or folder by name (exact spelling first, then
/// ignoring case), and reports whether it is a folder.
pub(crate) fn find_ci(dir: &Path, name: &str) -> Option<(String, bool)> {
    let mut found = None;
    for e in fs::read_dir(dir).ok()?.flatten() {
        let Ok(t) = e.file_type() else { continue };
        if !t.is_file() && !t.is_dir() {
            continue;
        }
        let n = e.file_name().to_string_lossy().into_owned();
        if n == name {
            return Some((n, t.is_dir()));
        }
        if found.is_none() && same_name(&n, name) {
            found = Some((n, t.is_dir()));
        }
    }
    found
}

/// Regular files and folders of `dir` as `(name, is_dir)`, sorted by name.
pub(crate) fn entries(dir: &Path) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let t = e.file_type().ok()?;
            (t.is_file() || t.is_dir()).then(|| (e.file_name().to_string_lossy().into_owned(), t.is_dir()))
        })
        .collect();
    out.sort();
    out
}

/// Removes `path` whatever it is; a link is removed, not followed.
pub(crate) fn remove_any(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        // A link to a folder on Windows is removed with `remove_dir`.
        Ok(m) if m.is_symlink() => fs::remove_file(path).or_else(|e| fs::remove_dir(path).map_err(|_| e)),
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Files and bytes under `root`.
pub(crate) fn totals(root: &Path) -> (u64, u64) {
    let (mut files, mut bytes) = (0u64, 0u64);
    walk_files(root, &mut |_, m| {
        files += 1;
        bytes += m.len();
    });
    (files, bytes)
}

/// Makes a symbolic link to a folder for a test; whether it could.
#[cfg(test)]
pub(crate) fn test_symlink(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(target, link);
    made.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_ignoring_case_and_skips_links() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir(t.path().join("Textures")).unwrap();
        fs::write(t.path().join("a.esp"), b"x").unwrap();
        let linked = test_symlink(Path::new("/etc"), &t.path().join("evil"));
        assert_eq!(find_ci(t.path(), "textures"), Some(("Textures".into(), true)));
        assert_eq!(find_ci(t.path(), "A.ESP"), Some(("a.esp".into(), false)));
        assert_eq!(find_ci(t.path(), "evil"), None);
        assert_eq!(entries(t.path()), vec![("Textures".to_string(), true), ("a.esp".to_string(), false)]);
        assert_eq!(totals(t.path()).0, if linked { 2 } else { 1 }, "the link counts as a file and is not entered");
    }

    #[cfg(unix)]
    #[test]
    fn ignores_special_files_when_looking_up_package_contents() {
        let t = tempfile::tempdir().unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(t.path().join("package.sock")).unwrap();
        assert_eq!(find_ci(t.path(), "package.sock"), None);
        assert!(entries(t.path()).is_empty());
    }
}
