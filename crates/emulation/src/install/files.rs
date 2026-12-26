//! The files of a downloaded build in its folder. Portable emulators keep saves, memory cards and
//! settings beside the program, so only the files the [`Record`] lists are ever replaced or
//! deleted, and of those only the ones still as they came: everything else is the user's.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use heronite_platform::fs::rename_replacing;

use super::download::{is_leftover, read_record, sha256_of, write_record, Record, APP_DIR, APP_NEW, APP_OLD, RECORD};

/// The files in `root`, links included: relative to it, with `/` between folders.
pub(super) fn list(root: &Path) -> io::Result<Vec<String>> {
    let mut out = Vec::new();
    let mut folders = vec![(root.to_path_buf(), String::new())];
    while let Some((folder, prefix)) = folders.pop() {
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let relative = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.file_type()?.is_dir() {
                folders.push((entry.path(), format!("{relative}/")));
            } else {
                out.push(relative);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The bytes of everything in `root`, each file and folder counted as a disk block at least.
pub(super) fn weight(root: &Path) -> u64 {
    let entries = fs::read_dir(root).into_iter().flatten().flatten();
    entries
        // Asked of the file itself: what Windows lists of one still being written is its old size.
        .map(|e| match fs::symlink_metadata(e.path()) {
            Ok(m) if m.is_dir() => 4096 + weight(&e.path()),
            Ok(m) => m.len().max(4096),
            Err(_) => 0,
        })
        .sum()
}

/// Moves what is in `from` into `to`, in the place of what `to` has too. Both were just unpacked:
/// a link in either is a thing to move or replace, never a way to somewhere else.
pub(super) fn combine(from: &Path, to: &Path) -> io::Result<()> {
    for entry in fs::read_dir(from)?.collect::<io::Result<Vec<_>>>()? {
        let (new, old) = (entry.path(), to.join(entry.file_name()));
        if is_real_dir(&new) && is_real_dir(&old) {
            combine(&new, &old)?;
            continue;
        }
        if is_real_dir(&old) {
            fs::remove_dir_all(&old)?;
        } else if is_there(&old) {
            fs::remove_file(&old)?;
        }
        fs::rename(&new, &old)?;
    }
    fs::remove_dir(from)
}

/// What tells a file as it came from one changed since: its SHA-256, or where a link points.
fn print_of(path: &Path) -> io::Result<String> {
    let kind = fs::symlink_metadata(path)?.file_type();
    if kind.is_symlink() {
        return Ok(format!("-> {}", fs::read_link(path)?.display()));
    }
    if !kind.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    sha256_of(path)
}

/// The folder in `fresh` that holds everything unpacked, else `fresh` itself.
pub(super) fn unwrapped(fresh: &Path) -> PathBuf {
    let mut entries = fs::read_dir(fresh).into_iter().flatten().flatten();
    match (entries.next(), entries.next()) {
        (Some(only), None) if is_real_dir(&only.path()) => only.path(),
        _ => fresh.to_path_buf(),
    }
}

/// The [`Record::sums`] of `files`, which another launcher put in `dir` at `at` (seconds since
/// 1970). Of one written later it is not known how it came: its sum is none that a file has.
pub(super) fn sums_since(dir: &Path, files: &[String], at: i64) -> BTreeMap<String, String> {
    let written = |path: &Path| {
        let time = fs::symlink_metadata(path).and_then(|m| m.modified()).ok()?;
        Some(time.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64))
    };
    let sum = |file: &String| {
        let path = dir.join(file);
        written(&path).filter(|t| *t <= at).and_then(|_| print_of(&path).ok()).unwrap_or_default()
    };
    files.iter().map(|f| (f.clone(), sum(f))).collect()
}

/// The files unpacked in `fresh` as the [`Record`] of the folder `dir` names them once they are in
/// `root`, with their [`Record::sums`].
pub(super) fn shipped(fresh: &Path, dir: &Path, root: &Path) -> io::Result<(Vec<String>, BTreeMap<String, String>)> {
    let (mut files, mut sums) = (Vec::new(), BTreeMap::new());
    for file in list(fresh)? {
        let path = fresh.join(&file);
        let name = recorded_name(dir, &root.join(&file)).unwrap_or_default();
        if let Ok(print) = print_of(&path) {
            sums.insert(name.clone(), print);
        }
        files.push(name);
    }
    Ok((files, sums))
}

/// `name`, of a [`Record`], reaches nothing outside the build's folder: the record is a file anyone
/// may edit.
pub(super) fn is_inside(name: &str) -> bool {
    !name.is_empty() && Path::new(name).components().all(|c| matches!(c, Component::Normal(_)))
}

/// `path` as a [`Record`] names it: relative to the build's folder, with `/` between folders.
/// `None` for one that is not in it.
pub(super) fn recorded_name(dir: &Path, path: &Path) -> Option<String> {
    let parts: Vec<_> = path.strip_prefix(dir).ok()?.components().map(|c| c.as_os_str().to_string_lossy()).collect();
    Some(parts.join("/")).filter(|name| is_inside(name))
}

/// The files in the folder `dir` that Heronite put there and are still there, relative to it: the
/// ones as they came, then the ones changed since. A build without a list of them only has its
/// `program` known: the rest may be the user's. The program itself always counts as it came: some
/// update themselves. What is behind a folder the user made a link of never does: it may be
/// another program's too.
fn own_files(dir: &Path, record: Option<&Record>, program: Option<&str>) -> (Vec<String>, Vec<String>) {
    let mut files: Vec<String> = match record.and_then(|r| r.files.as_ref()) {
        Some(files) => files.clone(),
        None => program.map(String::from).into_iter().collect(),
    };
    let listed: HashSet<String> = files.iter().cloned().collect();
    files.extend(record.iter().flat_map(|r| r.sums.keys()).filter(|f| !listed.contains(*f)).cloned());
    let here = files.into_iter().filter(|f| is_inside(f) && is_there(&dir.join(f)) && !is_real_dir(&dir.join(f)));
    let programs = [program, record.and_then(|r| r.program.as_deref())];
    let as_it_came = |f: &String| match record.and_then(|r| r.sums.get(f)) {
        Some(sum) => print_of(&dir.join(f)).is_ok_and(|now| now == *sum),
        // Nothing is known of any file of a build from before there were sums.
        None => record.is_none_or(|r| r.sums.is_empty()),
    };
    here.partition(|f| !behind_link(dir, f) && (programs.contains(&Some(f)) || as_it_came(f)))
}

/// One of the folders `file` is in, below `dir`, is a link.
fn behind_link(dir: &Path, file: &str) -> bool {
    let folders = Path::new(file).ancestors().skip(1).filter(|f| !f.as_os_str().is_empty());
    folders.map(|f| dir.join(f)).any(|f| fs::symlink_metadata(f).is_ok_and(|m| m.file_type().is_symlink()))
}

/// Something is at `path`, a broken link included.
fn is_there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

fn same_contents(a: &Path, b: &Path) -> bool {
    let size = |p: &Path| fs::symlink_metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len());
    size(a).is_some() && size(a) == size(b) && matches!((fs::read(a), fs::read(b)), (Ok(a), Ok(b)) if a == b)
}

/// Removes `folder` and those above it, below `top`, while they are empty.
fn remove_empty_up_to(top: &Path, folder: &Path) {
    for f in folder.ancestors().take_while(|f| *f != top && f.starts_with(top)) {
        if fs::remove_dir(f).is_err() {
            break;
        }
    }
}

/// Removes the empty folders in `folder`, and itself when nothing is left. A link is left alone.
fn remove_empty(folder: &Path) {
    if !is_real_dir(folder) {
        return;
    }
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        remove_empty(&entry.path());
    }
    let _ = fs::remove_dir(folder);
}

#[derive(Default)]
struct Moves {
    /// The renames done so far, so a failed update can be undone.
    done: Vec<(PathBuf, PathBuf)>,
    /// The files of the build before that were changed since, with their [`Record::sums`].
    changed: HashMap<PathBuf, String>,
}

impl Moves {
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        rename_replacing(from, to)?;
        self.done.push((from.to_path_buf(), to.to_path_buf()));
        Ok(())
    }

    fn undo(self) {
        for (from, to) in self.done.into_iter().rev() {
            let back = from.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| rename_replacing(&to, &from));
            if let Err(e) = back {
                log::warn!("emulator install: putting {} back: {e}", from.display());
            }
        }
    }

    /// Renames what is at `path`, a file of the user's where the build has its own, to a free
    /// `<name>.old`.
    fn set_aside(&mut self, path: &Path) -> io::Result<()> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let free = (1..).map(|n| if n == 1 { format!("{name}.old") } else { format!("{name}.old{n}") });
        let to = free.map(|n| path.with_file_name(n)).find(|p| !is_there(p)).expect("an endless range");
        self.rename(path, &to)
    }

    /// Moves `from` to `to`, into the folders already there.
    fn merge(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        if is_real_dir(from) && to.is_dir() {
            for entry in fs::read_dir(from)?.collect::<io::Result<Vec<_>>>()? {
                self.merge(&entry.path(), &to.join(entry.file_name()))?;
            }
            return Ok(());
        }
        if is_there(to) {
            // The build still ships what the changed file came from: the changed one stays in use.
            let same_default = |came: &String| print_of(from).is_ok_and(|new| new == *came);
            if same_contents(from, to) || self.changed.get(to).is_some_and(same_default) {
                return Ok(());
            }
            self.set_aside(to)?;
        }
        self.rename(from, to)
    }

    /// Moves what is in the folder `from` into `to`, except what `to` has too and Heronite's own
    /// files beside a build.
    fn carry(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        for entry in fs::read_dir(from)?.collect::<io::Result<Vec<_>>>()? {
            let (old, new) = (entry.path(), to.join(entry.file_name()));
            let name = entry.file_name();
            let ours = name == RECORD || is_leftover(&name.to_string_lossy());
            if !ours && !to.starts_with(&old) && !is_there(&new) {
                self.rename(&old, &new)?;
            }
        }
        Ok(())
    }
}

/// Puts the unpacked `fresh` in as `<dir>/app` ([`Record::root`]) in place of the build before it, whose program was
/// `old_program`; `program` is the new one (both as a [`Record`] names them). The user's files
/// stay, next to the new program when a versioned folder of the archive has another name now.
/// When it fails the previous build is put back.
pub(super) fn swap_in(dir: &Path, fresh: &Path, old_program: Option<&str>, program: &str) -> io::Result<()> {
    let backup = dir.join(APP_OLD);
    let _ = fs::remove_dir_all(&backup);
    let mut moves = Moves::default();
    let swapped = replace(&mut moves, dir, fresh, old_program, program);
    if swapped.is_ok() {
        let _ = fs::remove_dir_all(&backup);
        let _ = fs::remove_dir_all(dir.join(APP_NEW));
    } else {
        moves.undo();
        remove_empty(&backup);
    }
    swapped
}

fn replace(moves: &mut Moves, dir: &Path, fresh: &Path, old_program: Option<&str>, program: &str) -> io::Result<()> {
    let record = read_record(dir);
    let app = record.as_ref().map_or_else(|| dir.join(APP_DIR), |r| r.root(dir));
    if app == dir {
        // Heronite's own files are there, and what is in some of them is deleted in the end.
        let names = fs::read_dir(fresh)?.flatten().map(|e| e.file_name().to_string_lossy().to_lowercase());
        if names.into_iter().any(|name| name == RECORD || is_leftover(&name)) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
    }
    let (own, changed) = own_files(dir, record.as_ref(), old_program);
    for file in own {
        let path = dir.join(&file);
        moves.rename(&path, &dir.join(APP_OLD).join(&file))?;
        remove_empty_up_to(dir, path.parent().unwrap_or(dir));
    }
    let folder = |program: &str| dir.join(program).parent().map(Path::to_path_buf).filter(|f| f.starts_with(&app));
    // What is in a folder the user linked may be another program's: it stays there.
    let folder = |program: &str| folder(program).filter(|_| is_inside(program) && !behind_link(dir, program));
    let moved = moves.done.len();
    if let (Some(old), Some(new)) = (old_program.and_then(folder), folder(program)) {
        if old != new && old.is_dir() {
            moves.carry(&old, &new)?;
            remove_empty_up_to(&app, &old);
        }
    }
    let carried = &moves.done[moved..];
    let now_at = |path: PathBuf| {
        let there = |(from, to): &(PathBuf, PathBuf)| path.strip_prefix(from).ok().map(|f| to.components().chain(f.components()).collect());
        carried.iter().find_map(there).unwrap_or(path.clone())
    };
    let sums = record.map(|r| r.sums).unwrap_or_default();
    moves.changed = changed.iter().filter_map(|f| Some((now_at(dir.join(f)), sums.get(f)?.clone()))).collect();
    moves.merge(fresh, &app)
}

/// Puts the downloaded `part` in as the program `target`, a file of its own in the folder `dir`.
pub(super) fn put_program(dir: &Path, part: &Path, target: &Path) -> io::Result<()> {
    // Known not to be Heronite's: the user put a program of the same name there.
    let theirs = read_record(dir).and_then(|r| r.files).is_some_and(|files| !files.iter().any(|f| dir.join(f) == target));
    let mut moves = Moves::default();
    if theirs && is_there(target) {
        moves.set_aside(target)?;
    }
    let put = rename_replacing(part, target);
    if put.is_err() {
        moves.undo();
    }
    put
}

/// Deletes the build in `dir` that runs `program`: only what Heronite put there (the files its
/// record lists and are as they came, what an interrupted download left). The folder goes too
/// unless something of the user's is in it; then it keeps its record, and can be downloaded into
/// again.
pub(crate) fn remove_build(dir: &Path, program: &Path) -> io::Result<()> {
    let gone = |res: io::Result<()>| match res {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    let record = read_record(dir);
    let program = recorded_name(dir, program);
    let (own, changed) = own_files(dir, record.as_ref(), program.as_deref());
    for file in own {
        let path = dir.join(file);
        gone(fs::remove_file(&path))?;
        remove_empty_up_to(dir, path.parent().unwrap_or(dir));
    }
    for name in [APP_NEW, APP_OLD] {
        gone(fs::remove_dir_all(dir.join(name)))?;
    }
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') && name.ends_with(".part") {
            gone(fs::remove_file(entry.path()))?;
        }
    }
    remove_empty(&dir.join(APP_DIR));
    // Last: until then the folder is still known as Heronite's, and removing can be tried again.
    let kept = fs::read_dir(dir).is_ok_and(|entries| entries.flatten().any(|e| e.file_name() != RECORD));
    if let Some(mut record) = record.filter(|_| kept) {
        record.sums.retain(|file, _| changed.contains(file));
        record.program = record.program.or(program);
        return write_record(dir, &Record { files: Some(Vec::new()), ..record });
    }
    gone(fs::remove_file(dir.join(RECORD)))?;
    let _ = fs::remove_dir(dir);
    Ok(())
}

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;
