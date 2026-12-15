//! Folder helpers: sizes, copying across file systems, and the guard that keeps an uninstall from deleting anything but a game folder.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use heronite_data::proc::Cancel;

/// Bytes of the regular files below `path` (links are not followed).
pub fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else { return 0 };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    fs::read_dir(path).map(|rd| rd.flatten().map(|e| dir_size(&e.path())).sum()).unwrap_or(0)
}

/// The user's home folder (`$HOME`; `C:\Users\<name>` on Windows).
pub fn home() -> Option<PathBuf> {
    if cfg!(windows) {
        heronite_platform::dirs::home()
    } else {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

pub fn safe_to_remove(path: &Path, home: Option<&Path>) -> bool {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) {
        return false;
    }
    let depth = path.components().filter(|c| matches!(c, Component::Normal(_))).count();
    if depth < 2 {
        return false;
    }
    if cfg!(windows) {
        let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
        return !home.is_some_and(|h| lower(h).starts_with(lower(path)));
    }
    !home.is_some_and(|h| h.starts_with(path))
}

/// Removes a folder, or just the link when `path` is a symlink.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Copies `src` to `dst` (links are recreated, permissions kept), calling
/// `on_bytes` with the size of every copied file.
pub fn copy_tree(src: &Path, dst: &Path, cancel: &Cancel, on_bytes: &mut dyn FnMut(u64)) -> io::Result<bool> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        heronite_platform::fs::symlink(&fs::read_link(src)?, dst)?;
    } else if meta.is_dir() {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            if !copy_tree(&entry.path(), &dst.join(entry.file_name()), cancel, on_bytes)? {
                return Ok(false);
            }
        }
        fs::set_permissions(dst, meta.permissions())?;
    } else {
        if cancel.is_requested() {
            return Ok(false);
        }
        let n = fs::copy(src, dst)?;
        on_bytes(n);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn dangerous_paths_are_refused() {
        let home = Path::new("/home/me");
        for bad in ["", "/", "/home", "/home/me", "relative/game", "/games/../etc", "/games"] {
            assert!(!safe_to_remove(Path::new(bad), Some(home)), "{bad}");
        }
        assert!(safe_to_remove(Path::new("/games/The Game"), Some(home)));
        assert!(safe_to_remove(Path::new("/home/me/Games/g"), Some(home)));
    }

    #[cfg(windows)]
    #[test]
    fn dangerous_windows_paths_are_refused() {
        let home = Path::new(r"C:\Users\Me");
        for bad in ["", r"C:\", "C:", r"C:\Users", r"c:\users\me", r"\Games\G", r"C:Games\G", r"C:\Games\..\Windows", r"D:\Games"] {
            assert!(!safe_to_remove(Path::new(bad), Some(home)), "{bad}");
        }
        assert!(safe_to_remove(Path::new(r"D:\Games\The Game"), Some(home)));
        assert!(safe_to_remove(Path::new(r"C:\Users\Me\Games\g"), Some(home)));
        assert!(super::home().is_some());
    }
}
