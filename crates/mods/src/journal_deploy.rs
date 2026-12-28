//! Windows has no overlay file system, and hooking the game's file calls
//! (MO2's usvfs) is not something Heronite does.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use heronite_data::temps::write_atomic;
use heronite_i18n::tr;
use serde::{Deserialize, Serialize};

use crate::fluffy::paks;
use crate::fsutil::{extension, remove_any};
use crate::overwrite::is_whiteout;
use crate::paths::GameDirs;

/// Below this size a copy costs nothing, and the game can never write into
/// the mod's own file through a link.
const COPY_BELOW: u64 = 64 * 1024;
const COPY_EXTENSIONS: [&str; 9] = ["ini", "cfg", "json", "xml", "txt", "toml", "yaml", "yml", "log"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Phase {
    /// The entries are planned and being put in place.
    Deploying,
    /// Everything is in place.
    Deployed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    rel: String,
    replaced: bool,
    #[serde(default)]
    linked: bool,
    #[serde(default)]
    source: PathBuf,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    modified: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Journal {
    game_dir: PathBuf,
    phase: Phase,
    entries: Vec<Entry>,
}

/// What a deployment did, for the game's log.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeploySummary {
    pub files: usize,
    pub linked: usize,
    pub copied: usize,
    /// Game files that a mod replaced (moved aside until the game ends).
    pub replaced: usize,
}

/// What a restore did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RestoreSummary {
    pub removed: usize,
    pub restored: usize,
    /// Files the game wrote, moved to the overwrite folder.
    pub kept: usize,
}

/// The mods in a game folder.
#[derive(Debug)]
pub struct Deployed {
    dirs: GameDirs,
    game_dir: PathBuf,
    summary: DeploySummary,
    done: bool,
}

impl Deployed {
    pub fn game_dir(&self) -> &Path {
        &self.game_dir
    }

    pub fn summary(&self) -> DeploySummary {
        self.summary
    }

    /// Takes the mods out now.
    pub fn restore(mut self) -> Result<RestoreSummary, String> {
        self.done = true;
        restore(&self.dirs)
    }
}

impl Drop for Deployed {
    fn drop(&mut self) {
        if !std::mem::replace(&mut self.done, true) {
            if let Err(e) = restore(&self.dirs) {
                // The journal stays: the next start or deployment tries again.
                log::warn!("mods: could not take the mods out of {}: {e}", self.game_dir.display());
            }
        }
    }
}

/// Whether mods of ours are in this game's folder now (a game runs with
/// them, or a crash left them there for the next start to take out).
pub fn is_deployed(dirs: &GameDirs) -> bool {
    dirs.deploy_journal().is_file()
}

/// The game folder a deployment that is still there was made into.
pub fn deployed_game_dir(dirs: &GameDirs) -> Option<PathBuf> {
    read_journal(dirs).map(|j| j.game_dir)
}

/// Puts `layers` (mod folders, lowest priority first) into `game_dir`, with
/// the overwrite folder on top.
pub fn deploy(dirs: &GameDirs, game_dir: &Path, layers: &[PathBuf]) -> Result<Deployed, String> {
    deploy_with_paks(dirs, game_dir, layers, &paks::Setup::default())
}

pub(crate) fn deploy_with_paks(dirs: &GameDirs, game_dir: &Path, layers: &[PathBuf], paks: &paks::Setup) -> Result<Deployed, String> {
    if is_deployed(dirs) {
        log::warn!("mods: mods from an earlier run are still in the game folder; taking them out first");
        restore(dirs).map_err(|e| tr!("The mods of an earlier run could not be taken out of the game folder: {error}", error = e))?;
    }
    let game = game_dir.canonicalize().map_err(|_| tr!("Cannot use {path}: it is not a folder", path = game_dir.display()))?;
    if !game.is_dir() {
        return Err(tr!("Cannot use {path}: it is not a folder", path = game_dir.display()));
    }
    fs::create_dir_all(dirs.root()).map_err(|e| format!("{}: {e}", dirs.root().display()))?;
    check_places(&game, &dirs.root().canonicalize().map_err(|e| e.to_string())?)?;

    let renames = paks.plan(&game, layers, &dirs.overwrite())?;
    let snapshot = list_tree(&game);
    let mut all_layers = layers.to_vec();
    if dirs.overwrite().is_dir() {
        all_layers.push(dirs.overwrite());
    }
    let mut entries = plan(&all_layers, &snapshot.files, &renames);
    let summary_files = entries.len();
    write_snapshot(dirs, &snapshot)?;
    let mut journal = Journal { game_dir: game.clone(), phase: Phase::Deploying, entries: entries.clone() };
    write_journal(dirs, &journal)?;

    let mut links = true;
    let mut summary = DeploySummary { files: summary_files, ..Default::default() };
    for entry in &mut entries {
        if let Err(e) = place(dirs, &game, entry, &mut links) {
            let what = tr!("Could not put {file} into the game folder: {error}", file = entry.rel.clone(), error = e);
            if let Err(again) = restore(dirs) {
                log::warn!("mods: undoing a deployment that failed: {again}");
            }
            return Err(what);
        }
        if entry.linked {
            summary.linked += 1;
        } else {
            summary.copied += 1;
        }
        if entry.replaced {
            summary.replaced += 1;
        }
    }
    journal.entries = entries;
    journal.phase = Phase::Deployed;
    write_journal(dirs, &journal)?;
    log::info!(
        "mods: {} files put into {} ({} linked, {} copied, {} game files set aside)",
        summary.files,
        game.display(),
        summary.linked,
        summary.copied,
        summary.replaced
    );
    Ok(Deployed { dirs: dirs.clone(), game_dir: game, summary, done: false })
}

fn plan(layers: &[PathBuf], game_files: &BTreeSet<String>, renames: &HashMap<usize, paks::Renames>) -> Vec<Entry> {
    let game_spelling: HashMap<String, &String> = game_files.iter().map(|f| (f.to_lowercase(), f)).collect();
    let mut order: Vec<String> = Vec::new();
    let mut winners: HashMap<String, (String, PathBuf)> = HashMap::new();
    for (index, layer) in layers.iter().enumerate() {
        let names = renames.get(&index);
        crate::fsutil::walk_files(layer, &mut |rel, meta| {
            if !meta.is_file() || is_whiteout(rel, meta) {
                return;
            }
            let source = layer.join(rel);
            let rel = names.and_then(|map| map.get(rel)).map_or(rel, String::as_str);
            let key = rel.to_lowercase();
            match winners.get_mut(&key) {
                Some(w) => w.1 = source,
                None => {
                    let spelled = game_spelling.get(&key).map(|s| s.to_string()).unwrap_or_else(|| rel.to_string());
                    winners.insert(key.clone(), (spelled, source));
                    order.push(key);
                }
            }
        });
    }
    order.sort();
    order
        .into_iter()
        .filter_map(|key| {
            let (rel, source) = winners.remove(&key)?;
            Some(Entry { replaced: game_spelling.contains_key(&key), rel, linked: false, source, size: None, modified: None })
        })
        .collect()
}

fn always_copied(rel: &str, size: u64) -> bool {
    size < COPY_BELOW || COPY_EXTENSIONS.contains(&extension(rel).as_str())
}

fn place(dirs: &GameDirs, game: &Path, entry: &mut Entry, links: &mut bool) -> io::Result<()> {
    let target = game.join(&entry.rel);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    if entry.replaced {
        let backup = dirs.deploy_backup().join(&entry.rel);
        if let Some(parent) = backup.parent() {
            fs::create_dir_all(parent)?;
        }
        move_file(&target, &backup)?;
    }
    let size = entry.source.metadata()?.len();
    entry.linked = false;
    if *links && !always_copied(&entry.rel, size) {
        match fs::hard_link(&entry.source, &target) {
            Ok(()) => entry.linked = true,
            Err(e) => {
                // Another volume, FAT, a share: copies from now on.
                log::info!("mods: no hard links into {} ({e}); copying", game.display());
                *links = false;
            }
        }
    }
    if !entry.linked {
        fs::copy(&entry.source, &target)?;
    }
    let (size, modified) = stamp(&target).unwrap_or((size, 0));
    entry.size = Some(size);
    entry.modified = Some(modified);
    Ok(())
}

fn stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = path.symlink_metadata().ok()?;
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((meta.len(), u64::try_from(modified.as_nanos()).unwrap_or(u64::MAX)))
}

fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to).or_else(|_| fs::copy(from, to).and_then(|_| fs::remove_file(from)))
}

/// Takes a deployment out of its game folder.
pub fn restore(dirs: &GameDirs) -> Result<RestoreSummary, String> {
    let Some(journal) = read_journal(dirs) else {
        // A snapshot or backups without a journal: the journal is written
        // after them, so nothing was placed yet.
        let _ = fs::remove_file(dirs.deploy_snapshot());
        if dirs.deploy_backup().is_dir() && fs::read_dir(dirs.deploy_backup()).map(|mut d| d.next().is_none()).unwrap_or(false) {
            let _ = fs::remove_dir(dirs.deploy_backup());
        }
        return Ok(RestoreSummary::default());
    };
    let game = journal.game_dir.clone();
    if !game.is_dir() {
        return Err(tr!("The game folder {path} is not there (an unplugged drive?)", path = game.display()));
    }
    let snapshot = read_snapshot(dirs);
    let mut summary = RestoreSummary::default();
    let mut touched_dirs: BTreeSet<String> = BTreeSet::new();
    let mut moved: HashSet<String> = HashSet::new();

    if journal.phase == Phase::Deployed {
        let ours: HashSet<String> = journal.entries.iter().map(|e| e.rel.to_lowercase()).collect();
        let now = list_tree(&game);
        let known: HashSet<String> = snapshot.as_ref().map(|s| s.files.iter().map(|f| f.to_lowercase()).collect()).unwrap_or_default();
        if snapshot.is_some() {
            for rel in &now.files {
                let key = rel.to_lowercase();
                if !known.contains(&key) && !ours.contains(&key) {
                    keep_written(dirs, &game, rel).map_err(|e| format!("{rel}: {e}"))?;
                    touched_dirs.insert(rel.clone());
                    summary.kept += 1;
                }
            }
        }
        // Files of ours the game wrote over. A replaced file whose backup is
        // gone was put back by an earlier restore that failed further on: what
        // is there is the game's own file, and it stays.
        for e in &journal.entries {
            if e.replaced && !dirs.deploy_backup().join(&e.rel).exists() {
                continue;
            }
            if rewritten(&game, e) {
                keep_written(dirs, &game, &e.rel).map_err(|err| format!("{}: {err}", e.rel))?;
                moved.insert(e.rel.clone());
                summary.kept += 1;
            }
        }
    }

    let mut failed: Vec<String> = Vec::new();
    for e in journal.entries.iter().rev() {
        let target = game.join(&e.rel);
        let backup = dirs.deploy_backup().join(&e.rel);
        touched_dirs.insert(e.rel.clone());
        if e.replaced && !backup.exists() {
            // Not reached before a crash: the game's own file never moved.
            continue;
        }
        // Only a file: a folder there is the game's (a mod file that could not be placed).
        if !moved.contains(&e.rel) && target.symlink_metadata().is_ok_and(|m| !m.is_dir()) {
            match fs::remove_file(&target) {
                Ok(()) => summary.removed += 1,
                Err(err) => {
                    failed.push(format!("{}: {err}", e.rel));
                    continue;
                }
            }
        }
        if e.replaced {
            match move_file(&backup, &target) {
                Ok(()) => summary.restored += 1,
                Err(err) => failed.push(format!("{}: {err}", e.rel)),
            }
        }
    }
    if !failed.is_empty() {
        // The journal stays, so the next try picks up from here.
        return Err(failed.into_iter().take(3).collect::<Vec<_>>().join("; "));
    }
    remove_new_dirs(&game, &touched_dirs, snapshot.as_ref());
    let _ = remove_any(&dirs.deploy_backup());
    let _ = fs::remove_file(dirs.deploy_snapshot());
    fs::remove_file(dirs.deploy_journal()).map_err(|e| format!("{}: {e}", dirs.deploy_journal().display()))?;
    log::info!(
        "mods: taken out of {}: {} removed, {} game files put back, {} written by the game kept in overwrite",
        game.display(),
        summary.removed,
        summary.restored,
        summary.kept
    );
    Ok(summary)
}

fn rewritten(game: &Path, e: &Entry) -> bool {
    let (Some(size), Some(modified)) = (e.size, e.modified) else { return false };
    let Some(now) = stamp(&game.join(&e.rel)) else { return false };
    if now == (size, modified) {
        return false;
    }
    !(e.linked && stamp(&e.source) == Some(now))
}

fn keep_written(dirs: &GameDirs, game: &Path, rel: &str) -> io::Result<()> {
    let to = dirs.overwrite().join(rel);
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    if to.symlink_metadata().is_ok() {
        remove_any(&to)?;
    }
    move_file(&game.join(rel), &to)
}

fn remove_new_dirs(game: &Path, files: &BTreeSet<String>, snapshot: Option<&Tree>) {
    let Some(snapshot) = snapshot else { return };
    let before: HashSet<String> = snapshot.dirs.iter().map(|d| d.to_lowercase()).collect();
    let mut candidates: BTreeSet<String> = BTreeSet::new();
    for rel in files {
        let mut parent = Path::new(rel).parent();
        while let Some(p) = parent.filter(|p| !p.as_os_str().is_empty()) {
            candidates.insert(p.to_string_lossy().replace('\\', "/"));
            parent = p.parent();
        }
    }
    // Deepest first, so a parent is empty by the time it is reached.
    let mut ordered: Vec<String> = candidates.into_iter().filter(|d| !before.contains(&d.to_lowercase())).collect();
    ordered.sort_by_key(|d| std::cmp::Reverse(d.matches('/').count()));
    for d in ordered {
        let _ = fs::remove_dir(game.join(&d));
    }
}

/// Refuses folders the mods must never be put into.
fn check_places(game: &Path, mods_dir: &Path) -> Result<(), String> {
    let home = user_home().and_then(|h| h.canonicalize().ok());
    if game.parent().is_none() || home.as_deref() == Some(game) {
        return Err(tr!("Mods cannot be applied over {path}", path = game.display()));
    }
    if mods_dir.starts_with(game) || game.starts_with(mods_dir) {
        return Err(tr!("The mods folder and the game folder cannot be inside each other").to_string());
    }
    Ok(())
}

fn user_home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Tree {
    files: BTreeSet<String>,
    dirs: BTreeSet<String>,
}

fn list_tree(root: &Path) -> Tree {
    fn rec(dir: &Path, rel: &str, out: &mut Tree) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let Ok(meta) = e.path().symlink_metadata() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            let path = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            if meta.is_dir() {
                rec(&e.path(), &path, out);
                out.dirs.insert(path);
            } else {
                out.files.insert(path);
            }
        }
    }
    let mut out = Tree::default();
    rec(root, "", &mut out);
    out
}

fn write_snapshot(dirs: &GameDirs, tree: &Tree) -> Result<(), String> {
    let mut text = String::new();
    for d in &tree.dirs {
        text.push_str("d ");
        text.push_str(d);
        text.push('\n');
    }
    for f in &tree.files {
        text.push_str("f ");
        text.push_str(f);
        text.push('\n');
    }
    let file = dirs.deploy_snapshot();
    write_atomic(&file, text.as_bytes(), None).map_err(|e| format!("{}: {e}", file.display()))
}

fn read_snapshot(dirs: &GameDirs) -> Option<Tree> {
    let text = fs::read_to_string(dirs.deploy_snapshot()).ok()?;
    let mut tree = Tree::default();
    for line in text.lines() {
        match line.split_at_checked(2) {
            Some(("f ", rel)) => {
                tree.files.insert(rel.to_string());
            }
            Some(("d ", rel)) => {
                tree.dirs.insert(rel.to_string());
            }
            _ => {}
        }
    }
    Some(tree)
}

fn read_journal(dirs: &GameDirs) -> Option<Journal> {
    let bytes = fs::read(dirs.deploy_journal()).ok()?;
    match serde_json::from_slice(&bytes) {
        Ok(j) => Some(j),
        Err(e) => {
            log::warn!("mods: {} cannot be read: {e}", dirs.deploy_journal().display());
            None
        }
    }
}

fn write_journal(dirs: &GameDirs, journal: &Journal) -> Result<(), String> {
    let file = dirs.deploy_journal();
    let bytes = serde_json::to_vec_pretty(journal).map_err(|e| e.to_string())?;
    write_atomic(&file, &bytes, None).map_err(|e| format!("{}: {e}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::ModsRoot;

    fn put(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(path: PathBuf) -> String {
        fs::read_to_string(path).unwrap()
    }

    struct Env {
        _t: tempfile::TempDir,
        dirs: GameDirs,
        game: PathBuf,
    }

    fn env() -> Env {
        let t = tempfile::tempdir().unwrap();
        let dirs = ModsRoot::at(t.path().join("mods")).game("g");
        let game = t.path().join("game");
        put(game.join("game.exe"), "exe");
        put(game.join("Data/base.txt"), "game");
        put(game.join("Data/keep.txt"), "game");
        put(dirs.mod_dir("a").join("Data/base.txt"), "A");
        put(dirs.mod_dir("a").join("Data/Textures/a.dds"), "A");
        put(dirs.mod_dir("b").join("data/BASE.txt"), "B");
        put(dirs.mod_dir("b").join("winhttp.dll"), "dll");
        let game = game.canonicalize().unwrap();
        Env { _t: t, dirs, game }
    }

    impl Env {
        fn layers(&self) -> Vec<PathBuf> {
            vec![self.dirs.mod_dir("a"), self.dirs.mod_dir("b")]
        }

        fn vanilla(&self) {
            assert_eq!(read(self.game.join("Data/base.txt")), "game");
            assert_eq!(read(self.game.join("Data/keep.txt")), "game");
            assert!(!self.game.join("winhttp.dll").exists());
            assert!(!self.game.join("Data/Textures").exists(), "a folder only the mods needed is gone");
            assert!(!is_deployed(&self.dirs) && !self.dirs.deploy_backup().exists() && !self.dirs.deploy_snapshot().exists());
        }
    }

    #[test]
    fn the_highest_layer_wins_ignoring_case_and_the_game_comes_back() {
        let e = env();
        let d = deploy(&e.dirs, &e.game, &e.layers()).unwrap();
        assert!(is_deployed(&e.dirs));
        assert_eq!(deployed_game_dir(&e.dirs).as_deref(), Some(e.game.as_path()));
        assert_eq!(read(e.game.join("Data/base.txt")), "B", "b is last in the load order");
        assert_eq!(read(e.game.join("Data/Textures/a.dds")), "A");
        assert_eq!(read(e.game.join("winhttp.dll")), "dll");
        assert_eq!(read(e.dirs.deploy_backup().join("Data/base.txt")), "game");
        let s = d.summary();
        assert_eq!((s.files, s.replaced, s.linked + s.copied), (3, 1, 3));
        let r = d.restore().unwrap();
        assert_eq!((r.removed, r.restored, r.kept), (3, 1, 0));
        e.vanilla();
        assert_eq!(read(e.dirs.mod_dir("b").join("data/BASE.txt")), "B", "the mods are untouched");
    }

    #[test]
    fn what_the_game_writes_lands_in_overwrite_and_comes_back_next_time() {
        let e = env();
        let d = deploy(&e.dirs, &e.game, &e.layers()).unwrap();
        put(e.game.join("Logs/run.log"), "log");
        put(e.game.join("settings.ini"), "mine");
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(e.game.join("Data/base.txt"), "rewritten by the game").unwrap();
        let r = d.restore().unwrap();
        assert_eq!(r.kept, 3);
        e.vanilla();
        assert!(!e.game.join("Logs").exists() && !e.game.join("settings.ini").exists());
        assert_eq!(read(e.dirs.overwrite().join("Logs/run.log")), "log");
        assert_eq!(read(e.dirs.overwrite().join("settings.ini")), "mine");
        assert_eq!(read(e.dirs.overwrite().join("Data/base.txt")), "rewritten by the game");
        assert_eq!(read(e.dirs.mod_dir("b").join("data/BASE.txt")), "B");

        let d = deploy(&e.dirs, &e.game, &e.layers()).unwrap();
        assert_eq!(read(e.game.join("Data/base.txt")), "rewritten by the game");
        assert_eq!(read(e.game.join("Logs/run.log")), "log");
        drop(d);
        e.vanilla();
        assert!(!e.game.join("Logs").exists());
        assert_eq!(read(e.dirs.overwrite().join("Logs/run.log")), "log", "unchanged, still in overwrite");
    }

    #[test]
    fn a_crash_halfway_through_deploying_is_undone() {
        let e = env();
        let snapshot = list_tree(&e.game);
        write_snapshot(&e.dirs, &snapshot).unwrap();
        let mut entries = plan(&e.layers(), &snapshot.files, &HashMap::new());
        let journal = Journal { game_dir: e.game.clone(), phase: Phase::Deploying, entries: entries.clone() };
        write_journal(&e.dirs, &journal).unwrap();
        let mut links = true;
        for entry in entries.iter_mut().take(2) {
            place(&e.dirs, &e.game, entry, &mut links).unwrap();
        }
        assert_eq!(entries.iter().map(|x| x.rel.as_str()).collect::<Vec<_>>(), ["Data/base.txt", "Data/Textures/a.dds", "winhttp.dll"]);
        assert_eq!(read(e.game.join("Data/base.txt")), "B");
        put(e.game.join("unrelated.txt"), "x");

        let d = deploy(&e.dirs, &e.game, &e.layers()).unwrap();
        assert_eq!(read(e.game.join("Data/base.txt")), "B");
        drop(d);
        e.vanilla();
        assert_eq!(read(e.game.join("unrelated.txt")), "x");
        assert!(!e.dirs.overwrite().join("unrelated.txt").exists());
    }

    #[test]
    fn dangerous_places_are_refused() {
        let e = env();
        let root = e.dirs.root().parent().unwrap().to_path_buf();
        fs::create_dir_all(e.dirs.root()).unwrap();
        let mods = e.dirs.root().canonicalize().unwrap();
        assert!(check_places(Path::new(if cfg!(windows) { r"C:\" } else { "/" }), &mods).is_err());
        assert!(check_places(&root.parent().unwrap().canonicalize().unwrap(), &mods).is_err(), "the mods are inside");
        assert!(check_places(&e.game, &mods).is_ok());
    }
}
