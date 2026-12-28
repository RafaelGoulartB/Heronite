//! Detect games and rank their launch programs for folder imports.

mod installed;
mod titles;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, Metadata};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub use installed::{installed_program, LaunchTarget};
pub use titles::{clean_title, title_from_executable, title_from_name};
use titles::{GENERIC_DIRS, GENERIC_STEMS};

const MAX_DEPTH: usize = 6;
/// Files and folders read before a search stops, unless the whole folder was
/// asked for: a folder of 70 games holds a few hundred thousand (a whole
/// drive many more).
pub const MAX_ENTRIES: usize = 400_000;
const NEST_LEVELS: usize = 2;
/// A folder that would take in more folders with programs than this is a
/// folder of games (one with a stray program), not one game.
const MAX_NESTED: usize = 2;
const MAX_PROGRAMS: usize = 8;

/// Folders never searched (lower case): redistributables, anti-cheat
/// installers, runtimes bundled with games, Windows' own folders.
const SKIP_DIRS: [&str; 44] = [
    "$recycle.bin",
    "system volume information",
    "dosdevices",
    "node_modules",
    "__pycache__",
    "_commonredist",
    "commonredist",
    "redist",
    "_redist",
    "redistributable",
    "redistributables",
    "directx",
    "vcredist",
    "dotnet",
    "dotnetfx",
    "prerequisites",
    "_prerequisites",
    "__installer",
    "installer",
    "installers",
    "__support",
    "easyanticheat",
    "battleye",
    "monobleedingedge",
    "jre",
    "jdk",
    "steam-runtime",
    "steamworks shared",
    "engine",
    "crashreporter",
    "common files",
    "windows nt",
    "internet explorer",
    "windows media player",
    "windows defender",
    "windows mail",
    "windows photo viewer",
    "windows sidebar",
    "windowspowershell",
    "microsoft.net",
    "appdata",
    "lib",
    "lib32",
    "lib64",
];

/// Starts of program names that never start a game (lower case).
const NOT_GAME_PREFIXES: [&str; 51] = [
    "unins",
    "setup",
    "install",
    "vc_redist",
    "vcredist",
    "dxsetup",
    "dxwebsetup",
    "dotnet",
    "ndp4",
    "directx",
    "oalinst",
    "physx",
    "ue4prereq",
    "ueprereq",
    "crashreport",
    "crashhandler",
    "unitycrashhandler",
    "crashpad",
    "crash_reporter",
    "crs-handler",
    "bssndrpt",
    "easyanticheat",
    "beservice",
    "battleye",
    "redist",
    "notification_helper",
    "elevate",
    "7z",
    "unrar",
    "update",
    "patcher",
    "cefsharp",
    "qtwebengine",
    "steamerrorreporter",
    "gameoverlayui",
    "steamwebhelper",
    "chrome-sandbox",
    "chrome_crashpad",
    "xdg-",
    "ffmpeg",
    "ffprobe",
    "python",
    "java",
    "dxdiag",
    "vulkaninfo",
    "winecfg",
    "msiexec",
    "touchup",
    "cleanup",
    "activationui",
    "pbsvc",
];

/// Parts of program names that never start a game (lower case).
const NOT_GAME_PARTS: [&str; 13] = [
    "crashhandler",
    "crashreport",
    "crash_report",
    "uninstall",
    "redist",
    "subprocess",
    "webhelper",
    "diagnos",
    "bugreport",
    "bug_report",
    "errorreport",
    "error_report",
    "systeminfo",
];

const LESS_LIKELY: [(&[&str], i32); 4] = [
    (&["config", "settings", "setup", "options"], 25),
    (&["editor", "server", "dedicated", "benchmark", "tool", "sdk", "debug", "modmanager"], 20),
    (&["dosbox", "scummvm"], 15),
    (&["launcher"], 10),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Windows,
    Linux,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub path: PathBuf,
    pub kind: Kind,
    size: u64,
}

/// Why a found game is already in the Collection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Known {
    #[default]
    No,
    Path,
    Title,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundGame {
    pub folder: PathBuf,
    pub title: String,
    pub programs: Vec<Program>,
    /// Index in `programs` of the one that starts it.
    pub chosen: usize,
    pub import: bool,
    pub known: Known,
    /// Every program of it was hidden from searches.
    pub hidden: bool,
    loose: bool,
}

impl FoundGame {
    pub fn program(&self) -> &Program {
        &self.programs[self.chosen.min(self.programs.len() - 1)]
    }

    /// The full paths of its programs, as hiding it keeps them.
    pub fn program_paths(&self) -> Vec<String> {
        self.programs.iter().map(|p| p.path.to_string_lossy().into_owned()).collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub games: Vec<FoundGame>,
    /// The folder was too big to read whole (see [`MAX_ENTRIES`]).
    pub truncated: bool,
}

/// What the Collection already has, to tell the games found that it has.
#[derive(Clone, Debug, Default)]
pub struct KnownGames {
    executables: HashSet<String>,
    folders: HashSet<String>,
    titles: HashSet<String>,
}

impl KnownGames {
    pub fn add(&mut self, executables: &[&str], folders: &[&str], title: &str) {
        let keys =
            |list: &[&str]| -> Vec<String> { list.iter().map(|p| Path::new(p.trim())).filter(|p| p.is_absolute()).map(path_key).collect() };
        self.executables.extend(keys(executables));
        self.folders.extend(keys(folders));
        let t = simple(title);
        if !t.is_empty() {
            self.titles.insert(t);
        }
    }
}

/// Searches `root` for games. `linux_programs`: native Linux programs count
/// (not on Windows, where they cannot run). `max_entries`: the files and
/// folders read at most, `None` for all of them. `stop` ends the search
/// early (a newer one replaces it, or the dialog closed).
pub fn scan(root: &Path, linux_programs: bool, max_entries: Option<usize>, stop: &AtomicBool) -> Scan {
    let (programs, truncated) = walk(root, linux_programs, max_entries, stop, true);
    Scan { games: group(root, programs), truncated }
}

/// Marks the games all of whose programs were hidden (full paths) and
/// leaves them unselected.
pub fn mark_hidden(games: &mut [FoundGame], hidden: &[String]) {
    let keys: HashSet<String> = hidden.iter().map(|p| path_key(Path::new(p))).collect();
    for g in games {
        g.hidden = g.programs.iter().all(|p| keys.contains(&path_key(&p.path)));
        if g.hidden {
            g.import = false;
        }
    }
}

/// Marks the games the Collection has and leaves them unselected.
pub fn mark_known(games: &mut [FoundGame], known: &KnownGames) {
    for g in games {
        let by_path = g.programs.iter().any(|p| known.executables.contains(&path_key(&p.path)))
            || (!g.loose && known.folders.contains(&path_key(&g.folder)));
        g.known = if by_path {
            Known::Path
        } else if known.titles.contains(&simple(&g.title)) {
            Known::Title
        } else {
            Known::No
        };
        g.import = g.known == Known::No;
    }
}

/// The games to add first, then those maybe in the Collection (by title),
/// those in it, and those hidden from searches; in the same order otherwise.
pub fn sort_unadded_first(games: &mut [FoundGame]) {
    games.sort_by_key(|g| {
        let known = match g.known {
            Known::No => 0,
            Known::Title => 1,
            Known::Path => 2,
        };
        (g.hidden, known)
    });
}

/// Every this many entries read, a search checks whether it was stopped (a
/// newer one replaced it, or the dialog closed), also within one folder.
const STOP_CHECK_EVERY: usize = 1024;

/// Level by level, so a search cut short has still seen the top of every
/// game's folder (where the program that starts it usually is), not all of
/// the first games and none of the others.
fn walk(root: &Path, linux_programs: bool, max_entries: Option<usize>, stop: &AtomicBool, file_links: bool) -> (Vec<Program>, bool) {
    let mut programs = Vec::new();
    let mut queue = VecDeque::from([(root.to_path_buf(), 0usize)]);
    let mut entries = 0usize;
    while let Some((dir, depth)) = queue.pop_front() {
        if stop.load(Ordering::Relaxed) {
            return (programs, true);
        }
        let Ok(read) = fs::read_dir(&dir) else { continue };
        for entry in read.flatten() {
            entries += 1;
            if max_entries.is_some_and(|max| entries > max) || (entries.is_multiple_of(STOP_CHECK_EVERY) && stop.load(Ordering::Relaxed)) {
                return (programs, true);
            }
            let Ok(file_type) = entry.file_type() else { continue };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if file_type.is_dir() {
                if depth < MAX_DEPTH && !skip_dir(&name, &dir) {
                    queue.push_back((entry.path(), depth + 1));
                }
                continue;
            }
            // The name first: most files are a game's data, never read further.
            let Some(candidate) = candidate(&name, &dir, linux_programs) else { continue };
            let path = entry.path();
            // Links to files count (a game linked into a games folder); links
            // to folders are not followed (a prefix's `dosdevices/z:` is `/`).
            let meta = if file_links && file_type.is_symlink() { fs::metadata(&path) } else { entry.metadata() };
            let Ok(meta) = meta else { continue };
            if !meta.is_file() {
                continue;
            }
            if let Some(kind) = candidate.kind(&path, &meta) {
                programs.push(Program { path, kind, size: meta.len() });
            }
        }
    }
    (programs, false)
}

fn skip_dir(name: &str, parent: &Path) -> bool {
    let lower = name.to_lowercase();
    if name.starts_with('.') || SKIP_DIRS.contains(&lower.as_str()) {
        return true;
    }
    // Windows' own folders: `drive_c/windows` of a Wine prefix, `C:\Windows`.
    let drive_root = parent.parent().is_none() || parent.file_name().is_some_and(|n| n.eq_ignore_ascii_case("drive_c"));
    drive_root && matches!(lower.as_str(), "windows" | "users" | "programdata")
}

/// Stem and extension of a file name (a leading dot starts no extension).
fn split_name(name: &str) -> (&str, &str) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, ext),
        _ => (name, ""),
    }
}

/// What a file's name says it may be, before anything else of it is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Candidate {
    Program(Kind),
    /// A Linux program if it is executable and an ELF file.
    Elf,
}

impl Candidate {
    fn kind(self, path: &Path, meta: &Metadata) -> Option<Kind> {
        match self {
            Candidate::Program(kind) => Some(kind),
            Candidate::Elf => (executable(meta) && is_elf(path)).then_some(Kind::Linux),
        }
    }
}

/// Extensions of programs that may start a game; all but the first only
/// when Linux programs count.
const PROGRAM_EXTS: [&str; 8] = ["exe", "appimage", "x86_64", "x86", "sh", "", "bin", "run"];

/// `name`: a file in `dir`.
fn candidate(name: &str, dir: &Path, linux_programs: bool) -> Option<Candidate> {
    // The extension alone, without an allocation, rules out most files.
    let (_, ext) = split_name(name);
    let exts = if linux_programs { &PROGRAM_EXTS[..] } else { &PROGRAM_EXTS[..1] };
    if !exts.iter().any(|e| ext.eq_ignore_ascii_case(e)) {
        return None;
    }
    let lower = name.to_lowercase();
    let (stem, ext) = split_name(&lower);
    if !may_be_game(stem) {
        return None;
    }
    match ext {
        "exe" => Some(Candidate::Program(Kind::Windows)),
        "appimage" | "x86_64" | "x86" => Some(Candidate::Program(Kind::Linux)),
        "sh" => starts_game(stem, dir).then_some(Candidate::Program(Kind::Linux)),
        // Only files without an extension are read: on a FAT or NTFS drive
        // every file looks executable.
        _ => Some(Candidate::Elf),
    }
}

fn may_be_game(stem: &str) -> bool {
    !NOT_GAME_PREFIXES.iter().any(|p| stem.starts_with(p)) && !NOT_GAME_PARTS.iter().any(|p| stem.contains(p)) && !stem.contains(".so")
}

/// `dir`: the folder the script is in.
fn starts_game(stem: &str, dir: &Path) -> bool {
    let folder = dir.file_name().map(|n| simple(&n.to_string_lossy())).unwrap_or_default();
    ["start", "run", "launch", "play", "game"].iter().any(|p| stem.starts_with(p)) || (!folder.is_empty() && simple(stem) == folder)
}

#[cfg(unix)]
fn executable(meta: &Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_: &Metadata) -> bool {
    false
}

fn is_elf(path: &Path) -> bool {
    let mut magic = [0u8; 4];
    fs::File::open(path).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && &magic == b"\x7fELF"
}

fn simple(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn path_key(p: &Path) -> String {
    crate::scan_hidden::path_key(&p.to_string_lossy())
}

fn is_generic_dir(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| GENERIC_DIRS.contains(&n.to_string_lossy().to_lowercase().as_str()))
}

/// The folder a program's game is in: its own, past `bin` / `Win64` ones,
/// never above `root`.
fn game_dir(program: &Path, root: &Path) -> PathBuf {
    let mut dir = program.parent().unwrap_or(root);
    while dir != root && is_generic_dir(dir) {
        match dir.parent() {
            Some(p) if p.starts_with(root) => dir = p,
            _ => break,
        }
    }
    dir.to_path_buf()
}

fn levels(inner: &Path, outer: &Path) -> usize {
    inner.strip_prefix(outer).map_or(usize::MAX, |r| r.components().count())
}

fn group(root: &Path, programs: Vec<Program>) -> Vec<FoundGame> {
    let mut by_dir: BTreeMap<PathBuf, Vec<Program>> = BTreeMap::new();
    for p in programs {
        by_dir.entry(game_dir(&p.path, root)).or_default().push(p);
    }
    let in_root = by_dir.remove(root).unwrap_or_default();

    // A folder takes in the folders with programs close inside it, unless
    // that is many of them (a folder of games).
    let dirs: Vec<PathBuf> = by_dir.keys().cloned().collect();
    let nested = |outer: &Path| dirs.iter().filter(|d| *d != outer && levels(d, outer) <= NEST_LEVELS).count();
    let mut owner: HashMap<PathBuf, PathBuf> = HashMap::new();
    for d in &dirs {
        let outer = dirs
            .iter()
            .filter(|o| *o != d && levels(d, o) <= NEST_LEVELS && nested(o) <= MAX_NESTED)
            .min_by_key(|o| o.components().count());
        owner.insert(d.clone(), outer.unwrap_or(d).clone());
    }
    let resolve = |d: &PathBuf| {
        let mut cur = d.clone();
        while let Some(next) = owner.get(&cur).filter(|n| **n != cur) {
            cur = next.clone();
        }
        cur
    };
    let mut merged: BTreeMap<PathBuf, Vec<Program>> = BTreeMap::new();
    for (d, list) in by_dir {
        merged.entry(resolve(&d)).or_default().extend(list);
    }

    let mut games: Vec<FoundGame> = Vec::new();
    let found = |folder: PathBuf, title: String, programs: Vec<Program>, loose: bool| {
        let programs = ranked(programs, &folder);
        FoundGame { folder, title, programs, chosen: 0, import: true, known: Known::No, hidden: false, loose }
    };
    if merged.is_empty() {
        // The folder of one game.
        if !in_root.is_empty() {
            games.push(found(root.to_path_buf(), folder_title(root), in_root, false));
        }
    } else {
        for p in in_root {
            let title = title_from_executable(&p.path);
            games.push(found(root.to_path_buf(), title, vec![p], true));
        }
    }
    for (folder, list) in merged {
        let title = folder_title(&folder);
        games.push(found(folder, title, list, false));
    }
    games.retain(|g| !g.programs.is_empty() && !g.title.is_empty());
    games.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()).then_with(|| a.folder.cmp(&b.folder)));
    games
}

fn ranked(mut programs: Vec<Program>, folder: &Path) -> Vec<Program> {
    programs.sort_by_cached_key(|p| (-score(p, folder), p.path.clone()));
    programs.truncate(MAX_PROGRAMS);
    programs
}

fn score(p: &Program, folder: &Path) -> i32 {
    let lower = p.path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let (stem, ext) = split_name(&lower);
    let (name, own) = (simple(stem), folder.file_name().map(|n| simple(&n.to_string_lossy())).unwrap_or_default());
    let mut s = 0;
    if !name.is_empty() && !own.is_empty() {
        if name == own {
            s += 40;
        } else if name.len() >= 3 && own.len() >= 3 && (name.contains(&own) || own.contains(&name)) {
            s += 25;
        }
    }
    if GENERIC_STEMS.contains(&stem) {
        s += 5;
    }
    for (parts, points) in LESS_LIKELY {
        if parts.iter().any(|w| stem.contains(w)) {
            s -= points;
        }
    }
    let depth = p.path.parent().map_or(0, |d| levels(d, folder).min(10)) as i32;
    s -= 6 * depth;
    // 64 KB or less adds nothing, 64 MB or more 20.
    s += ((p.size / 1024).max(1).ilog2() as i32 - 6).clamp(0, 10) * 2;
    if p.kind == Kind::Linux {
        s += 12;
        if matches!(ext, "appimage" | "x86_64") {
            s += 8;
        }
        // GOG's `start.sh` sets the game up before starting its program.
        if ext == "sh" && depth == 0 {
            s += 35;
        }
    }
    s
}

fn folder_title(dir: &Path) -> String {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut bare = String::new();
    let mut inside = 0usize;
    for c in name.chars() {
        match c {
            '[' | '(' => inside += 1,
            ']' | ')' => inside = inside.saturating_sub(1),
            c if inside == 0 => bare.push(c),
            _ => {}
        }
    }
    let words: Vec<&str> = bare.split(|c: char| c.is_whitespace() || c == '_' || c == '-').filter(|w| !w.is_empty()).collect();
    let end = words.iter().position(|w| looks_like_version(w)).filter(|&i| i > 0).unwrap_or(words.len());
    let title = title_from_name(Path::new(&words[..end].join(" ")), true);
    if title.is_empty() {
        title_from_name(dir, true)
    } else {
        title
    }
}

fn looks_like_version(word: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    match word.strip_prefix(['v', 'V']) {
        Some(rest) => rest.split('.').all(digits),
        None => word.contains('.') && word.split('.').all(digits),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tree(PathBuf);

    impl Tree {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("hr-scan-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Tree(dir)
        }

        /// `rel` with `/` between folders, as a native path.
        fn at(&self, rel: &str) -> PathBuf {
            rel.split('/').fold(self.0.clone(), |acc, seg| acc.join(seg))
        }

        fn file(&self, rel: &str, bytes: &[u8]) -> PathBuf {
            let p = self.at(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, bytes).unwrap();
            p
        }

        #[cfg(unix)]
        fn program(&self, rel: &str, bytes: &[u8]) -> PathBuf {
            use std::os::unix::fs::PermissionsExt;
            let p = self.file(rel, bytes);
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
            p
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn big() -> Vec<u8> {
        let mut b = b"MZ".to_vec();
        b.resize(4 << 20, 0);
        b
    }

    fn titles(scan: &Scan) -> Vec<&str> {
        scan.games.iter().map(|g| g.title.as_str()).collect()
    }

    #[test]
    fn a_folder_of_games_gives_one_game_per_folder() {
        let t = Tree::new("library");
        t.file("Hollow Knight/hollow_knight.exe", &big());
        t.file("Hades/x64/Hades.exe", &big());
        t.file("Hades/_CommonRedist/vcredist/vc_redist.x64.exe", b"MZ");
        t.file("Celeste [GOG] v1.4.0.0/Celeste.exe", b"MZ");
        let scan = search(&t.0, false);
        assert_eq!(titles(&scan), ["Celeste", "Hades", "Hollow Knight"]);
        let hades = &scan.games[1];
        assert_eq!(hades.folder, t.at("Hades"));
        assert_eq!(hades.program().path, t.at("Hades/x64/Hades.exe"));
        assert!(scan.games.iter().all(|g| g.import && g.known == Known::No));
        let t = Tree::new("unreal");
        t.file("Stray/Stray.exe", b"MZ");
        t.file("Stray/Hk_project/Binaries/Win64/Stray-Win64-Shipping.exe", &big());
        t.file("Stray/Engine/Binaries/Win64/CrashReportClient.exe", b"MZ");
        t.file("Other/Other.exe", b"MZ");
        let scan = search(&t.0, false);
        assert_eq!(titles(&scan), ["Other", "Stray"]);
        let stray = &scan.games[1];
        assert_eq!(stray.programs.len(), 2);
        assert_eq!(stray.program().path, t.at("Stray/Stray.exe"));
    }

    #[cfg(unix)]
    #[test]
    fn linux_programs_count_only_when_asked_and_native_ones_come_first() {
        let t = Tree::new("linux");
        t.program("Celeste/Celeste.x86_64", b"\x7fELF");
        t.file("Celeste/Celeste.exe", b"MZ");
        t.program("Celeste/lib64/libSDL2.so.0", b"\x7fELF");
        t.program("Stardew Valley/start.sh", b"#!/bin/sh");
        t.program("Stardew Valley/game/StardewValley", b"\x7fELF");
        t.program("Stardew Valley/support/postinst.sh", b"#!/bin/sh");
        let scan = search(&t.0, true);
        assert_eq!(titles(&scan), ["Celeste", "Stardew Valley"]);
        let celeste = &scan.games[0];
        assert_eq!(celeste.program().path, t.at("Celeste/Celeste.x86_64"));
        assert_eq!(scan.games[1].program().path, t.at("Stardew Valley/start.sh"));

        let windows_only = search(&t.0, false);
        assert_eq!(titles(&windows_only), ["Celeste"]);
    }

    #[test]
    fn games_the_collection_has_are_marked_and_left_out() {
        let t = Tree::new("known");
        let a = t.file("A/A.exe", b"MZ");
        t.file("B Game/B.exe", b"MZ");
        t.file("C/C.exe", b"MZ");
        let mut scan = search(&t.0, false);
        let mut known = KnownGames::default();
        known.add(&[&a.to_string_lossy()], &[], "Something");
        known.add(&[], &[&format!("{}/", t.at("C").display())], "");
        known.add(&["relative.exe"], &[], "b game");
        mark_known(&mut scan.games, &known);
        let marks: Vec<(Known, bool)> = scan.games.iter().map(|g| (g.known, g.import)).collect();
        assert_eq!(marks, [(Known::Path, false), (Known::Title, false), (Known::Path, false)]);
    }

    #[test]
    fn games_to_add_come_first_in_their_found_order() {
        let t = Tree::new("order");
        for rel in ["A/A.exe", "B/B.exe", "C/C.exe", "D/D.exe", "E/E.exe", "F/F.exe"] {
            t.file(rel, b"MZ");
        }
        let mut scan = search(&t.0, false);
        let mut known = KnownGames::default();
        known.add(&[&t.at("A/A.exe").to_string_lossy(), &t.at("D/D.exe").to_string_lossy()], &[], "");
        known.add(&[], &[], "C");
        mark_known(&mut scan.games, &known);
        mark_hidden(&mut scan.games, &[t.at("B/B.exe").to_string_lossy().into_owned()]);
        sort_unadded_first(&mut scan.games);
        assert_eq!(titles(&scan), ["E", "F", "C", "A", "D", "B"]);
    }

    fn search(root: &Path, linux_programs: bool) -> Scan {
        super::scan(root, linux_programs, Some(MAX_ENTRIES), &AtomicBool::new(false))
    }

    fn program_names(scan: &Scan) -> Vec<String> {
        let mut names: Vec<String> =
            scan.games.iter().flat_map(|g| &g.programs).map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_search_cut_short_has_seen_the_top_of_every_game_and_a_whole_one_sees_all() {
        let t = Tree::new("big");
        t.file("A/A.exe", b"MZ");
        for i in 0..60 {
            t.file(&format!("A/assets/{i}.pak"), b"");
        }
        t.file("B/B.exe", b"MZ");
        t.file("C/C.exe", b"MZ");
        t.file("D/x/y/Deep.exe", b"MZ");
        let stop = AtomicBool::new(false);
        let cut = super::scan(&t.0, false, Some(20), &stop);
        assert!(cut.truncated);
        assert_eq!(program_names(&cut), ["A.exe", "B.exe", "C.exe"]);
        let whole = super::scan(&t.0, false, None, &stop);
        assert!(!whole.truncated);
        assert_eq!(program_names(&whole), ["A.exe", "B.exe", "C.exe", "Deep.exe"]);
        let stopped = super::scan(&t.0, false, None, &AtomicBool::new(true));
        assert!(stopped.truncated && stopped.games.is_empty());
    }

    #[test]
    fn games_whose_programs_were_all_hidden_are_marked_and_left_out() {
        let t = Tree::new("hidden");
        let a = t.file("A/A.exe", b"MZ");
        let b = t.file("B/B.exe", b"MZ");
        t.file("B/Config.exe", b"MZ");
        t.file("C/C.exe", b"MZ");
        let mut scan = search(&t.0, false);
        mark_hidden(&mut scan.games, &[a.to_string_lossy().into_owned(), format!("{}/", b.display())]);
        let marks: Vec<(&str, bool, bool)> = scan.games.iter().map(|g| (g.title.as_str(), g.hidden, g.import)).collect();
        assert_eq!(marks, [("A", true, false), ("B", false, true), ("C", false, true)]);
        assert_eq!(scan.games[0].program_paths(), [a.to_string_lossy()]);
    }

    #[test]
    fn helper_programs_bundled_with_games_are_left_out() {
        for stem in ["dxsetup", "diagnostics", "gamediagnostictool", "bugreporter", "systeminfo", "touchup", "activationui"] {
            assert!(!may_be_game(stem), "{stem}");
        }
        for stem in ["hades", "stray-win64-shipping", "witcher3", "cleaner"] {
            assert!(may_be_game(stem), "{stem}");
        }
    }

    #[test]
    fn only_names_of_programs_are_read_further() {
        let dir = Path::new("games").join("Stardew Valley");
        let c = |name: &str, linux: bool| candidate(name, &dir, linux);
        let windows = Some(Candidate::Program(Kind::Windows));
        let linux = Some(Candidate::Program(Kind::Linux));
        assert_eq!(c("Hades.exe", false), windows);
        assert_eq!(c("HADES.EXE", true), windows);
        for name in ["texture.dds", "data.pak", "music.wav", "Hades", "Celeste.x86_64", "start.sh", "game.exe.bak", ".exe"] {
            assert_eq!(c(name, false), None, "{name}");
        }
        assert_eq!(c("unins000.exe", false), None);
        assert_eq!(c("Celeste.x86_64", true), linux);
        assert_eq!(c("Game.AppImage", true), linux);
        assert_eq!(c("start.sh", true), linux);
        assert_eq!(c("StardewValley.sh", true), linux);
        assert_eq!(c("postinst.sh", true), None);
        assert_eq!(c("StardewValley", true), Some(Candidate::Elf));
        assert_eq!(c("game.bin", true), Some(Candidate::Elf));
        assert_eq!(c("libSDL2.so.0", true), None);
        assert_eq!(c("crashpad_handler", true), None);
    }

    #[cfg(unix)]
    #[test]
    fn links_to_programs_count_and_links_to_folders_are_not_followed() {
        let t = Tree::new("links");
        let real = t.file("store/Hades/Hades.exe", &big());
        let outside = Tree::new("links-outside");
        outside.file("Other/Other.exe", b"MZ");
        fs::create_dir_all(t.at("library/Hades")).unwrap();
        std::os::unix::fs::symlink(&real, t.at("library/Hades/Hades.exe")).unwrap();
        std::os::unix::fs::symlink(&outside.0, t.at("library/everything")).unwrap();
        std::os::unix::fs::symlink(t.at("store/Hades/missing.exe"), t.at("library/Hades/Broken.exe")).unwrap();
        let scan = search(&t.at("library"), true);
        assert_eq!(titles(&scan), ["Hades"]);
        let hades = &scan.games[0];
        assert_eq!(hades.programs.len(), 1);
        assert_eq!(hades.program().path, t.at("library/Hades/Hades.exe"));
        assert_eq!(hades.program().size, big().len() as u64);
    }

    #[test]
    fn folder_titles_lose_tags_and_versions() {
        let t = |n: &str| folder_title(Path::new(&format!("/g/{n}")));
        assert_eq!(t("Celeste [GOG] v1.4.0.0"), "Celeste");
        assert_eq!(t("The_Witcher_3 (2015) 4.04"), "The Witcher 3");
        assert_eq!(t("Ratchet & Clank [GOG]"), "Ratchet & Clank");
        assert_eq!(t("Warhammer 40,000 Gladius"), "Warhammer 40,000 Gladius");
        assert!(looks_like_version("v2") && looks_like_version("1.0.3") && !looks_like_version("2") && !looks_like_version("v"));
    }
}
