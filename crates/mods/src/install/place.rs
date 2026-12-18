//! Putting files into the mod folder being built.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use heronite_installer::engine::CANCELLED;

use crate::fsutil::{entries, find_ci, remove_any};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Transfer {
    /// The staged tree is ours and each file is used once.
    Move,
    /// The staged tree is ours and a file may be used twice (FOMOD rules).
    Link,
    /// The staged tree is the user's own folder.
    Copy,
}

#[derive(Default)]
struct DirInfo {
    mine: HashMap<String, String>,
    others: Vec<PathBuf>,
    seen: Option<HashMap<(String, bool), Seen>>,
}

struct Seen {
    spelling: String,
    children: Vec<PathBuf>,
}

fn read_others(others: &[PathBuf]) -> HashMap<(String, bool), Seen> {
    let mut seen: HashMap<(String, bool), Seen> = HashMap::new();
    for dir in others {
        for (name, is_dir) in entries(dir) {
            let entry = seen.entry((name.to_lowercase(), is_dir)).or_insert_with(|| Seen { spelling: name.clone(), children: Vec::new() });
            if is_dir {
                entry.children.push(dir.join(&name));
            }
        }
    }
    seen
}

pub(super) struct Placer<'a> {
    root: PathBuf,
    dirs: HashMap<PathBuf, DirInfo>,
    mode: Transfer,
    cancel: &'a AtomicBool,
}

impl<'a> Placer<'a> {
    pub(super) fn new(root: &Path, seeds: Vec<PathBuf>, mode: Transfer, cancel: &'a AtomicBool) -> Self {
        let mut dirs = HashMap::new();
        dirs.insert(root.to_path_buf(), DirInfo { others: seeds, ..Default::default() });
        Self { root: root.to_path_buf(), dirs, mode, cancel }
    }

    fn info(&mut self, dir: &Path) -> &mut DirInfo {
        let info = self.dirs.entry(dir.to_path_buf()).or_default();
        if info.mine.is_empty() {
            // Entries from an earlier visit of the folder (a second rule).
            for (name, _) in entries(dir) {
                info.mine.insert(name.to_lowercase(), name);
            }
        }
        info
    }

    fn spell(&mut self, dir: &Path, name: &str, is_dir: bool) -> String {
        let lower = name.to_lowercase();
        let info = self.info(dir);
        if let Some(existing) = info.mine.get(&lower) {
            return existing.clone();
        }
        let seen = info.seen.get_or_insert_with(|| read_others(&info.others));
        let spelled = seen.get(&(lower.clone(), is_dir)).map_or_else(|| name.to_string(), |s| s.spelling.clone());
        info.mine.insert(lower, spelled.clone());
        spelled
    }

    fn subdir(&mut self, dir: &Path, name: &str) -> Result<PathBuf, String> {
        let spelled = self.spell(dir, name, true);
        let path = dir.join(&spelled);
        match path.symlink_metadata() {
            Ok(m) if m.is_dir() => {}
            Ok(_) => {
                remove_any(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                fs::create_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            Err(_) => fs::create_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?,
        }
        if !self.dirs.contains_key(&path) {
            let info = self.info(dir);
            let seen = info.seen.get_or_insert_with(|| read_others(&info.others));
            let others = seen.get(&(spelled.to_lowercase(), true)).map(|s| s.children.clone()).unwrap_or_default();
            self.dirs.insert(path.clone(), DirInfo { others, ..Default::default() });
        }
        Ok(path)
    }

    fn dir_at(&mut self, comps: &[String]) -> Result<PathBuf, String> {
        let mut cur = self.root.clone();
        for c in comps {
            cur = self.subdir(&cur, c)?;
        }
        Ok(cur)
    }

    pub(super) fn place(&mut self, src: &Path, src_is_dir: bool, dest: &[String]) -> Result<(), String> {
        if src_is_dir {
            let dir = self.dir_at(dest)?;
            return self.copy_dir(src, &dir);
        }
        let Some((name, parents)) = dest.split_last() else { return Ok(()) };
        let dir = self.dir_at(parents)?;
        self.put_file(src, &dir, name)
    }

    fn copy_dir(&mut self, src: &Path, dst: &Path) -> Result<(), String> {
        for (name, is_dir) in entries(src) {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(CANCELLED.to_string());
            }
            if is_dir {
                let sub = self.subdir(dst, &name)?;
                self.copy_dir(&src.join(&name), &sub)?;
            } else {
                self.put_file(&src.join(&name), dst, &name)?;
            }
        }
        Ok(())
    }

    fn put_file(&mut self, src: &Path, dir: &Path, name: &str) -> Result<(), String> {
        let spelled = self.spell(dir, name, false);
        let target = dir.join(spelled);
        let err = |e: std::io::Error| format!("{}: {e}", target.display());
        // Later rules win; a folder in the way goes.
        if target.symlink_metadata().is_ok() {
            remove_any(&target).map_err(err)?;
        }
        transfer(src, &target, self.mode).map_err(err)?;
        make_writable(&target);
        Ok(())
    }
}

fn transfer(src: &Path, dst: &Path, mode: Transfer) -> std::io::Result<()> {
    match mode {
        Transfer::Move => fs::rename(src, dst).or_else(|_| fs::copy(src, dst).map(|_| ()).and_then(|_| fs::remove_file(src))),
        Transfer::Link => fs::hard_link(src, dst).or_else(|_| fs::copy(src, dst).map(|_| ())),
        Transfer::Copy => fs::copy(src, dst).map(|_| ()),
    }
}

fn make_writable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(m) = path.metadata() {
            let mode = m.permissions().mode();
            if mode & 0o200 == 0 {
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o200));
            }
        }
    }
    // The read-only attribute; Windows has no world-writable bit to worry about.
    #[cfg(windows)]
    if let Ok(m) = path.metadata() {
        let mut p = m.permissions();
        if p.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            p.set_readonly(false);
            let _ = fs::set_permissions(path, p);
        }
    }
}

pub(super) fn components(path: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for c in path.split(['/', '\\']) {
        match c {
            "" | "." => {}
            ".." => return Err(heronite_i18n::tr!("The path {path} is not allowed", path = path)),
            c => out.push(c.to_string()),
        }
    }
    Ok(out)
}

pub(super) fn resolve(root: &Path, rel: &str) -> Result<Option<(PathBuf, bool)>, String> {
    let mut cur = root.to_path_buf();
    let mut is_dir = true;
    for c in components(rel)? {
        if !is_dir {
            return Ok(None);
        }
        let Some((name, d)) = find_ci(&cur, &c) else { return Ok(None) };
        cur = cur.join(name);
        is_dir = d;
    }
    Ok(Some((cur, is_dir)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn comps(s: &str) -> Vec<String> {
        components(s).unwrap()
    }

    #[test]
    fn takes_the_games_spelling_and_merges_spellings() {
        let t = tempfile::tempdir().unwrap();
        let (game, src, out) = (t.path().join("game"), t.path().join("src"), t.path().join("out"));
        put(game.join("Data/Textures/old.dds"), "g");
        put(game.join("Data/Skyrim.esm"), "g");
        put(src.join("1/a.dds"), "first");
        put(src.join("2/A.DDS"), "second");
        put(src.join("2/b.dds"), "second");
        put(src.join("p.esp"), "p");
        fs::create_dir_all(&out).unwrap();
        let cancel = AtomicBool::new(false);
        let mut p = Placer::new(&out, vec![game.clone()], Transfer::Copy, &cancel);
        p.place(&src.join("1"), true, &comps("data/textures")).unwrap();
        p.place(&src.join("2"), true, &comps("DATA\\TEXTURES")).unwrap();
        p.place(&src.join("p.esp"), false, &comps("DATA/P.esp")).unwrap();
        let names: Vec<String> = {
            let mut v = Vec::new();
            crate::fsutil::walk_files(&out, &mut |rel, _| v.push(rel.to_string()));
            v.sort();
            v
        };
        assert_eq!(names, ["Data/P.esp", "Data/Textures/a.dds", "Data/Textures/b.dds"]);
        assert_eq!(fs::read_to_string(out.join("Data/Textures/a.dds")).unwrap(), "second", "the later rule wins");
        assert!(!game.join("Data/P.esp").exists(), "the game folder is only read");
    }

    #[test]
    fn moves_links_and_never_follows_links() {
        let t = tempfile::tempdir().unwrap();
        let (src, out) = (t.path().join("src"), t.path().join("out"));
        put(src.join("d/a.txt"), "a");
        crate::fsutil::test_symlink(Path::new("/etc"), &src.join("d/evil"));
        crate::fsutil::test_symlink(Path::new("/etc/passwd"), &src.join("d/pw"));
        fs::create_dir_all(&out).unwrap();
        let cancel = AtomicBool::new(false);
        Placer::new(&out, Vec::new(), Transfer::Move, &cancel).place(&src.join("d"), true, &comps("x")).unwrap();
        assert!(out.join("x/a.txt").exists() && !src.join("d/a.txt").exists());
        assert!(!out.join("x/evil").exists() && !out.join("x/pw").exists());
        put(src.join("l.txt"), "l");
        let mut p = Placer::new(&out, Vec::new(), Transfer::Link, &cancel);
        p.place(&src.join("l.txt"), false, &comps("one/l.txt")).unwrap();
        p.place(&src.join("l.txt"), false, &comps("two/l.txt")).unwrap();
        assert!(out.join("one/l.txt").exists() && out.join("two/l.txt").exists() && src.join("l.txt").exists());
    }
}
