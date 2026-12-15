use std::collections::HashSet;
use std::fs;
use std::path::Path;

use heronite_platform::disks::{allocated_size, sized_entries};
use heronite_platform::fs::allocated_bytes;

/// Bytes `path` (a file or a folder) takes. `None` when `stop` asks (checked
/// every few hundred entries) or `path` is missing.
pub fn disk_usage(path: &Path, stop: &dyn Fn() -> bool) -> Option<u64> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_dir() {
        return Some(allocated_size(path, &meta));
    }
    let mut total = allocated_bytes(&meta);
    let mut linked: HashSet<(u64, u64)> = HashSet::new();
    let mut seen = 0usize;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = sized_entries(&dir) else { continue };
        for entry in entries {
            seen += 1;
            if seen.is_multiple_of(256) && stop() {
                return None;
            }
            if entry.dir {
                stack.push(entry.path);
            } else if entry.link_id.is_some_and(|id| !linked.insert(id)) {
                continue;
            }
            total += entry.bytes;
        }
    }
    (!stop()).then_some(total)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn counts_blocks_once_per_file_and_stops() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        fs::create_dir_all(p.join("a/b")).unwrap();
        fs::write(p.join("a/b/big.bin"), vec![1u8; 64 * 1024]).unwrap();
        fs::hard_link(p.join("a/b/big.bin"), p.join("a/twin.bin")).unwrap();
        std::os::unix::fs::symlink("/usr", p.join("a/usr")).unwrap();
        let used = disk_usage(p, &|| false).unwrap();
        assert!((64 * 1024..64 * 1024 + 64 * 1024).contains(&used), "{used}");
        assert_eq!(disk_usage(&p.join("missing"), &|| false), None);
        assert_eq!(disk_usage(p, &|| true), None);
    }
}
