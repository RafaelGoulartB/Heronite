//! Free space and writability of an install path (Heroic's `checkDiskSpace`).

use std::path::{Path, PathBuf};

use crate::util::file_size_local;

#[derive(Debug, Clone, PartialEq)]
pub struct DiskSpace {
    pub free: u64,
    pub total: u64,
    pub writable: bool,
    /// `12.3 GiB / 931.5 GiB`.
    pub message: String,
}

/// The closest ancestor of `path` that exists (the folder the game folder would be created in).
fn existing_ancestor(path: &Path) -> Option<PathBuf> {
    let mut p = path.to_path_buf();
    loop {
        if p.exists() {
            return Some(p);
        }
        if !p.pop() {
            return None;
        }
    }
}

/// Blocking filesystem queries for the nearest existing directory of a proposed folder.
pub fn check(path: &str) -> Option<DiskSpace> {
    let dir = existing_ancestor(Path::new(path))?;
    if !dir.is_dir() {
        return None;
    }
    let (total, free) = heronite_platform::fs::disk_space(&dir)?;
    let writable = heronite_platform::fs::writable_dir(&dir);
    Some(DiskSpace { free, total, writable, message: format!("{} / {}", file_size_local(free as f64), file_size_local(total as f64)) })
}

/// Filesystem `path` (or the folder it would be created in) is on.
fn device(path: &str) -> Option<u64> {
    let path = Path::new(path.trim_matches('\''));
    if !path.is_absolute() {
        return None;
    }
    let dir = existing_ancestor(path)?;
    heronite_platform::fs::file_id(&dir, &std::fs::metadata(&dir).ok()?).map(|(device, _)| device)
}

pub fn reserved_on(path: &str, queued: &[(String, f64)]) -> u64 {
    let Some(target) = device(path) else { return 0 };
    queued.iter().filter(|(p, _)| device(p) == Some(target)).map(|(_, bytes)| bytes.max(0.) as u64).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_space_for_existing_and_future_paths() {
        let dir = tempfile::tempdir().unwrap();
        let here = check(dir.path().to_str().unwrap()).unwrap();
        assert!(here.total > 0 && here.free <= here.total);
        assert!(here.writable);
        let future = dir.path().join("a").join("b").join("c");
        let there = check(future.to_str().unwrap()).unwrap();
        assert_eq!(there.total, here.total);
        assert!(there.message.contains('/'));
    }

    #[test]
    fn a_file_cannot_be_used_as_an_install_folder_or_parent() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "fixture").unwrap();
        assert!(check(file.to_str().unwrap()).is_none());
        assert!(check(file.join("child").to_str().unwrap()).is_none());
    }
}
