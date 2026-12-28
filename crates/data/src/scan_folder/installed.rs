//! Pick a local executable for a single game identified by its installer.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::{candidate, levels, ranked, score, skip_dir, walk, Kind, Program, MAX_ENTRIES, NOT_GAME_PARTS, NOT_GAME_PREFIXES};

/// An installer can identify programs whose names alone tell us little.
/// Its helpers, installers and incompatible targets must stay excluded even
/// when looking for a fallback on the file list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchTarget {
    Windows,
    Linux,
    Script,
    Skip,
}

/// Pick one program from an installed game. Try the author's play action
/// and declared targets, preferring a native build over Wine, before using
/// filename guesses. Stay on the installer's file list when given.
pub fn installed_program(root: &Path, files: &[String], play: &[String], targets: &HashMap<&str, LaunchTarget>) -> Option<Program> {
    let target = |file: &str| targets.get(file.trim_start_matches("./")).copied();
    let mut windows_play = None;
    for action in play {
        let file = action.trim_start_matches("./");
        if !files.is_empty() && !files.iter().any(|name| Path::new(name.trim_start_matches("./")) == Path::new(file)) {
            continue;
        }
        if let Some(program) = listed_program(root, file, target(file), true) {
            if cfg!(windows) || program.kind == Kind::Linux {
                return Some(program);
            }
            windows_play.get_or_insert(program);
        }
    }
    if windows_play.is_some() && !targets.values().any(|t| matches!(t, LaunchTarget::Script | LaunchTarget::Linux)) {
        return windows_play;
    }
    if files.is_empty() && targets.is_empty() {
        let programs = walk(root, !cfg!(windows), Some(MAX_ENTRIES), &AtomicBool::new(false), false).0;
        return ranked(programs, root).into_iter().next();
    }
    // With no file list, restrict the search to the installer's targets.
    let best = files
        .iter()
        .map(String::as_str)
        .chain(targets.keys().copied().filter(|_| files.is_empty()))
        .filter_map(|file| {
            let target = target(file);
            Some((target.is_some(), listed_program(root, file, target, false)?))
        })
        .min_by_key(|(declared, p)| {
            // The score rewards matching the folder and already penalizes
            // depth as well as utilities such as a root-level Config.exe.
            (!declared, *declared && p.kind == Kind::Windows, -score(p, root), levels(&p.path, root), p.path.clone())
        });
    match best {
        Some((true, p)) if p.kind == Kind::Linux => Some(p),
        _ => windows_play.or_else(|| best.map(|(_, p)| p)),
    }
}

fn listed_program(root: &Path, file: &str, target: Option<LaunchTarget>, play: bool) -> Option<Program> {
    // Installers use slash-separated paths on both systems. Check every
    // component before joining it, including Windows drive prefixes.
    let (name, parents) = file.rsplit_once('/').map_or((file, ""), |(dirs, name)| (name, dirs));
    if file.starts_with('/') || file.contains(['\\', ':']) || matches!(name, "" | "." | "..") {
        return None;
    }
    if target == Some(LaunchTarget::Skip) {
        return None;
    }
    let guess = if target.is_none() && !play {
        let parent = if parents.is_empty() { root } else { Path::new(parents) };
        Some(candidate(name, parent, !cfg!(windows))?)
    } else {
        None
    };
    let mut dir = root.to_path_buf();
    for part in parents.split('/').filter(|s| !s.is_empty() && *s != ".") {
        if part == ".." || skip_dir(part, &dir) {
            return None;
        }
        dir.push(part);
        if !dir.symlink_metadata().ok()?.is_dir() {
            return None;
        }
    }
    let path = dir.join(name);
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let kind = match guess {
        Some(guess) => guess.kind(&path, &meta)?,
        None => declared_kind(&path, target)?,
    };
    Some(Program { kind, path, size: meta.len() })
}

// An explicit target may have a version number for an extension, or be a
// script named after a game. Check its contents before trusting its type.
fn declared_kind(path: &Path, target: Option<LaunchTarget>) -> Option<Kind> {
    // Some reports omit the installer and helper flags. Exclude recognizable
    // tool names, without ruling out titles that merely begin the same way.
    let stem = path.file_stem()?.to_string_lossy().to_lowercase();
    let base = stem.trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, '-' | '_'));
    if NOT_GAME_PREFIXES.contains(&base) || NOT_GAME_PARTS.iter().any(|part| stem.contains(part)) {
        return None;
    }
    let mut magic = [0; 4];
    let n = fs::File::open(path).ok()?.read(&mut magic).ok()?;
    let magic = &magic[..n];
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) && magic.starts_with(b"MZ") {
        return matches!(target, None | Some(LaunchTarget::Windows)).then_some(Kind::Windows);
    }
    if cfg!(windows) {
        return None;
    }
    let elf = magic == b"\x7fELF" && matches!(target, None | Some(LaunchTarget::Linux));
    let script = magic.starts_with(b"#!") && matches!(target, None | Some(LaunchTarget::Script));
    (elf || script).then_some(Kind::Linux)
}
