//! The files of a downloaded build in its folder. Portable emulators keep saves, memory cards and
//! settings beside the program, so only the files the [`Record`] lists are ever replaced or
//! deleted: everything else is the user's.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use heronite_platform::fs::rename_replacing;

use super::download::{read_record, write_record, Record, APP_DIR, APP_NEW, APP_OLD, RECORD};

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

/// `path` as a [`Record`] names it: relative to the build's folder, with `/` between folders.
pub(super) fn recorded_name(dir: &Path, path: &Path) -> Option<String> {
    let parts: Vec<_> = path.strip_prefix(dir).ok()?.components().map(|c| c.as_os_str().to_string_lossy()).collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The files in the folder `dir` that are Heronite's and still there, relative to it. A build
/// without a list of them only has its `program` known: the rest may be the user's.
fn own_files(dir: &Path, record: Option<&Record>, program: Option<&str>) -> Vec<PathBuf> {
    let files = match record.and_then(|r| r.files.as_ref()) {
        Some(files) => files.iter().map(PathBuf::from).collect(),
        None => program.map(PathBuf::from).into_iter().collect::<Vec<_>>(),
    };
    // The record is a file anyone may edit: nothing it says reaches outside the folder.
    let inside = |f: &PathBuf| f.components().all(|c| matches!(c, Component::Normal(_)));
    files.into_iter().filter(|f| inside(f) && is_there(&dir.join(f)) && !is_real_dir(&dir.join(f))).collect()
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

/// Removes the empty folders in `folder`, and itself when nothing is left.
fn remove_empty(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            remove_empty(&entry.path());
        }
    }
    let _ = fs::remove_dir(folder);
}

/// The renames done so far, so a failed update can be undone.
#[derive(Default)]
struct Moves(Vec<(PathBuf, PathBuf)>);

impl Moves {
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        rename_replacing(from, to)?;
        self.0.push((from.to_path_buf(), to.to_path_buf()));
        Ok(())
    }

    fn undo(self) {
        for (from, to) in self.0.into_iter().rev() {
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
            if same_contents(from, to) {
                return Ok(());
            }
            self.set_aside(to)?;
        }
        self.rename(from, to)
    }

    /// Moves what is in the folder `from` into `to`, except what `to` has too.
    fn carry(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        for entry in fs::read_dir(from)?.collect::<io::Result<Vec<_>>>()? {
            let (old, new) = (entry.path(), to.join(entry.file_name()));
            if !to.starts_with(&old) && !is_there(&new) {
                self.rename(&old, &new)?;
            }
        }
        Ok(())
    }
}

/// Puts the unpacked `fresh` in as `<dir>/app` in place of the build before it, whose program was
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
        let _ = fs::remove_dir_all(fresh);
    } else {
        moves.undo();
        remove_empty(&backup);
    }
    swapped
}

fn replace(moves: &mut Moves, dir: &Path, fresh: &Path, old_program: Option<&str>, program: &str) -> io::Result<()> {
    let app = dir.join(APP_DIR);
    for file in own_files(dir, read_record(dir).as_ref(), old_program) {
        let path = dir.join(&file);
        moves.rename(&path, &dir.join(APP_OLD).join(&file))?;
        remove_empty_up_to(dir, path.parent().unwrap_or(dir));
    }
    let folder = |program: &str| dir.join(program).parent().map(Path::to_path_buf).filter(|f| f.starts_with(&app));
    if let (Some(old), Some(new)) = (old_program.and_then(folder), folder(program)) {
        if old != new && old.is_dir() {
            moves.carry(&old, &new)?;
            remove_empty_up_to(&app, &old);
        }
    }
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
/// record lists, what an interrupted download left). The folder goes too unless something of the
/// user's is in it; then it keeps a record without files, and can be downloaded into again.
pub(crate) fn remove_build(dir: &Path, program: &Path) -> io::Result<()> {
    let gone = |res: io::Result<()>| match res {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    let record = read_record(dir);
    let program = recorded_name(dir, program);
    for file in own_files(dir, record.as_ref(), program.as_deref()) {
        gone(fs::remove_file(dir.join(file)))?;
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
    if let Some(record) = record.filter(|_| kept) {
        return write_record(dir, &Record { files: Some(Vec::new()), program: record.program.clone().or(program), ..record });
    }
    gone(fs::remove_file(dir.join(RECORD)))?;
    let _ = fs::remove_dir(dir);
    Ok(())
}

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;
