//! Which program of an unpacked build starts the game.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::files::fits;
use crate::Os;

/// How deep a program is looked for.
const DEPTH: usize = 6;
/// More files than this in a build are not looked at.
const MOST_FILES: usize = 20_000;

/// Words of the programs beside a game: they never start it.
const HELPERS: [&str; 24] = [
    "crash", "handler", "unins", "setup", "install", "redist", "helper", "extract", "patch", "convert", "decomp", "compress", "ffmpeg",
    "ffprobe", "python", "node", "7z", "test", "editor", "dump", "builder", "compiler", "server", "shader",
];
/// Folders of what a build brings along.
const SIDE_FOLDERS: [&str; 12] =
    ["tools", "tool", "python", "redist", "_redist", "scripts", "resources", "lib", "libs", "plugins", "node_modules", "licenses"];

struct Program {
    path: PathBuf,
    /// Relative to the build, with `/` between folders.
    name: String,
    kind: Kind,
    size: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    AppImage,
    /// An ELF executable, or a `.exe`.
    Binary,
    Script,
}

fn starts_with(path: &Path, magic: &[u8]) -> bool {
    let mut head = vec![0u8; magic.len()];
    fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == magic
}

/// Whether the file at `path` is a program of `os`, by what is in it.
pub(crate) fn is_program(path: &Path, os: Os) -> bool {
    match os {
        Os::Linux => starts_with(path, b"\x7fELF"),
        Os::Windows => starts_with(path, b"MZ"),
    }
}

fn kind_of(path: &Path, name: &str, os: Os) -> Option<Kind> {
    let lower = name.rsplit('/').next().unwrap_or(name).to_ascii_lowercase();
    match os {
        Os::Windows => (lower.ends_with(".exe") && is_program(path, os)).then_some(Kind::Binary),
        Os::Linux if lower.ends_with(".appimage") => is_program(path, os).then_some(Kind::AppImage),
        Os::Linux if lower.ends_with(".so") || lower.contains(".so.") => None,
        Os::Linux if lower.ends_with(".sh") => starts_with(path, b"#!").then_some(Kind::Script),
        Os::Linux => is_program(path, os).then_some(Kind::Binary),
    }
}

fn programs(root: &Path, os: Os) -> Vec<Program> {
    let mut out = Vec::new();
    let mut folders = vec![(root.to_path_buf(), String::new(), 0)];
    let mut seen = 0;
    while let Some((folder, prefix, depth)) = folders.pop() {
        for e in fs::read_dir(&folder).into_iter().flatten().flatten() {
            seen += 1;
            if seen > MOST_FILES {
                return out;
            }
            let (Ok(file_type), path) = (e.file_type(), e.path()) else { continue };
            let name = format!("{prefix}{}", e.file_name().to_string_lossy());
            if file_type.is_dir() {
                if depth < DEPTH {
                    folders.push((path, format!("{name}/"), depth + 1));
                }
            } else if file_type.is_file() {
                if let Some(kind) = kind_of(&path, &name, os) {
                    let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                    out.push(Program { path, name, kind, size });
                }
            }
        }
    }
    out
}

fn letters(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Whether the program the developer names (`hint`: a file name or a path in the build, `*` for a
/// version) is this one.
fn is_named(program: &Program, hint: &str) -> bool {
    let hint = hint.trim_start_matches("./");
    match hint.contains('/') {
        // The archive may have everything in a folder of its own.
        true => fits(hint, &program.name) || fits(&format!("*/{hint}"), &program.name),
        false => fits(hint, program.name.rsplit('/').next().unwrap_or_default()),
    }
}

/// An interpreter does nothing without the arguments its developer's file names too.
fn is_interpreter(hint: &str) -> bool {
    let name = hint.rsplit('/').next().unwrap_or(hint).to_ascii_lowercase();
    ["python", "node", "java", "bash", "cmd.exe"].iter().any(|i| name.starts_with(i))
}

/// How likely `program` starts the game called one of `names` (in [`letters`]).
fn score(program: &Program, names: &[String]) -> i32 {
    let (folder, file) = program.name.rsplit_once('/').unwrap_or(("", &program.name));
    let stem = file.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()).map_or(file, |(stem, _)| stem).to_ascii_lowercase();
    let own = letters(&stem);
    let mut score = match program.kind {
        Kind::AppImage => 30,
        Kind::Binary => 12,
        Kind::Script => 6,
    };
    if names.contains(&own) {
        score += 40;
    } else if own.len() >= 3 && names.iter().any(|n| n.contains(&own) || (n.len() >= 4 && own.contains(n))) {
        score += 25;
    }
    let depth = if folder.is_empty() { 0 } else { folder.split('/').count() };
    if program.kind == Kind::Script && depth <= 1 && ["run", "start", "launch", "play"].iter().any(|w| own.starts_with(w)) {
        score += 30;
    }
    if own.contains("launcher") {
        score += 5;
    }
    if HELPERS.iter().any(|w| stem.contains(w)) {
        score -= 45;
    }
    if folder.split('/').any(|f| SIDE_FOLDERS.contains(&f.to_ascii_lowercase().as_str())) {
        score -= 30;
    }
    // 64 KB or less adds nothing, 64 MB or more 20.
    score + ((program.size / 1024).max(1).ilog2() as i32 - 6).clamp(0, 10) * 2 - 6 * depth as i32
}

/// The program that starts the game in the unpacked build `root`: the one its developer or a
/// catalogue names (`hints`), else the likeliest for a game called one of `names`. `None` when
/// there is no program of `os`.
pub(crate) fn find(root: &Path, os: Os, hints: &[String], names: &[&str]) -> Option<PathBuf> {
    let programs = programs(root, os);
    let shallowest = |p: &&Program| (p.name.matches('/').count(), p.name.clone());
    for hint in hints.iter().filter(|h| !is_interpreter(h)) {
        if let Some(p) = programs.iter().filter(|p| is_named(p, hint)).min_by_key(shallowest) {
            return Some(p.path.clone());
        }
    }
    let names: Vec<String> = names.iter().map(|n| letters(n)).filter(|n| !n.is_empty()).collect();
    programs.iter().max_by_key(|p| (score(p, &names), std::cmp::Reverse(shallowest(p)))).map(|p| p.path.clone())
}

/// Lets every program of the build run: an archive made on another system may have lost the
/// permission, and a launcher starts the game's own program itself.
#[cfg(unix)]
pub(crate) fn let_run(root: &Path) {
    for p in programs(root, Os::Linux) {
        if let Err(e) = heronite_platform::fs::make_executable(&p.path) {
            log::warn!("recomps: {}: {e}", p.path.display());
        }
    }
}

#[cfg(not(unix))]
pub(crate) fn let_run(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    const ELF: &[u8] = b"\x7fELF and more";

    fn tree(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for (name, bytes) in files {
            let path = d.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        d
    }

    fn found(d: &tempfile::TempDir, os: Os, hints: &[&str], names: &[&str]) -> Option<String> {
        let hints: Vec<String> = hints.iter().map(|h| h.to_string()).collect();
        find(d.path(), os, &hints, names).map(|p| p.strip_prefix(d.path()).unwrap().to_string_lossy().replace('\\', "/"))
    }

    #[test]
    fn the_program_the_developer_names_is_the_one() {
        let d = tree(&[
            ("SoH/soh.appimage", ELF),
            ("SoH/readme.txt", b"x"),
            ("SoH/tools/extractor", ELF),
            ("SoH/soh.exe", b"MZ"),
            ("SoH/game/soh-1.2-x86_64", ELF),
        ]);
        assert_eq!(found(&d, Os::Linux, &["soh.exe", "soh.app", "soh.appimage"], &[]).as_deref(), Some("SoH/soh.appimage"));
        assert_eq!(found(&d, Os::Windows, &["soh.exe", "soh.appimage"], &[]).as_deref(), Some("SoH/soh.exe"));
        assert_eq!(found(&d, Os::Linux, &["game/soh-*-x86_64"], &[]).as_deref(), Some("SoH/game/soh-1.2-x86_64"));
    }

    #[test]
    fn without_a_name_the_likeliest_program_is_taken() {
        let d = tree(&[
            ("bin/crashpad_handler", ELF),
            ("bin/marioparty3", ELF),
            ("lib/libSDL3.so.0", ELF),
            ("python/python3", ELF),
            ("notes", b"text"),
        ]);
        assert_eq!(found(&d, Os::Linux, &["python/python3"], &["Mario Party 3 Recomp"]).as_deref(), Some("bin/marioparty3"));
        let d = tree(&[("run.sh", b"#!/bin/sh\n"), ("game.bin", ELF), ("setup.sh", b"#!/bin/sh\n")]);
        assert_eq!(found(&d, Os::Linux, &[], &["Other"]).as_deref(), Some("run.sh"));
        let d = tree(&[("Recomp.exe", b"MZ"), ("unins000.exe", b"MZ"), ("data.exe", b"no program")]);
        assert_eq!(found(&d, Os::Windows, &[], &["Something"]).as_deref(), Some("Recomp.exe"));
        assert_eq!(found(&d, Os::Linux, &[], &["Something"]), None);
    }

    #[cfg(unix)]
    #[test]
    fn programs_get_back_the_permission_to_run() {
        let d = tree(&[("game", ELF), ("play.sh", b"#!/bin/sh\n"), ("readme", b"x")]);
        let_run(d.path());
        let runs = |name: &str| {
            let p = d.path().join(name);
            heronite_platform::fs::is_executable(&p, &fs::metadata(&p).unwrap())
        };
        assert!(runs("game") && runs("play.sh") && !runs("readme"));
    }
}
