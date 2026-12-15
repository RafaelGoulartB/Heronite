//! Moving an installed game to another folder (`moveOnUnix` + `changeGameInstallPath`), resumable.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use heronite_data::{json_store, proc, AppPaths, DataPaths};
use heronite_i18n::tr;
use serde::{Deserialize, Serialize};

use crate::cache_store::CacheStore;
use crate::cmd::Legendary;
use crate::library;
use crate::ops::OpResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    /// Files are being moved (some may already be in the new folder).
    Copying,
    /// Every file moved; legendary still has to be told.
    Recording,
}

/// What `epic-move.json` holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveJournal {
    pub app_name: String,
    /// The install folder being emptied.
    pub source: String,
    /// `<new_parent>/<name of source>`.
    pub destination: String,
    pub new_parent: String,
    pub phase: Phase,
}

/// What an interrupted move needs, from the state of both folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Nothing was moved (the source is complete, the destination has no files): drop the journal.
    NeverStarted,
    /// Files are in both folders: run the copy again, then record.
    FinishCopy,
    /// Only the destination has files: record the new path.
    Record,
    /// Neither folder has files.
    Lost,
}

/// Which programs move the files. `rsync: None` falls back to `mv` / `cp`.
#[derive(Debug, Clone)]
pub struct Tools {
    pub rsync: Option<String>,
}

impl Tools {
    pub fn detect() -> Self {
        // Windows moves the files itself ([`move_files`]).
        if cfg!(windows) {
            return Self { rsync: None };
        }
        let has_rsync = proc::output(Command::new("rsync").arg("--version")).is_ok_and(|o| o.success());
        Self { rsync: has_rsync.then(|| "rsync".to_string()) }
    }
}

pub fn journal_path(data_paths: &DataPaths) -> PathBuf {
    AppPaths::for_data(data_paths).epic_move_journal()
}

fn read_journal(file: &Path) -> Option<MoveJournal> {
    match json_store::read::<Option<MoveJournal>>(file) {
        Ok(j) => j,
        Err(err) => {
            log::warn!("ignoring an unreadable move journal {}: {err:#}", file.display());
            None
        }
    }
}

fn write_journal(file: &Path, journal: &MoveJournal) -> anyhow::Result<()> {
    json_store::write(file, journal)
}

fn clear_journal(file: &Path) {
    if let Err(err) = fs::remove_file(file) {
        if err.kind() != std::io::ErrorKind::NotFound {
            log::warn!("removing {}: {err}", file.display());
        }
    }
}

/// The interrupted move to finish, if any.
pub fn pending_move(data_paths: &DataPaths) -> Option<MoveJournal> {
    let file = journal_path(data_paths);
    let journal = read_journal(&file)?;
    if let Err(why) = validate(&journal) {
        log::warn!("dropping an invalid move journal: {why}");
        clear_journal(&file);
        return None;
    }
    Some(journal)
}

/// Sanity checks before anything is moved or deleted on the journal's word.
fn validate(j: &MoveJournal) -> Result<(), String> {
    let (source, destination, parent) = (Path::new(&j.source), Path::new(&j.destination), Path::new(&j.new_parent));
    if j.app_name.is_empty() {
        return Err("no game".into());
    }
    if !source.is_absolute() || !destination.is_absolute() || !parent.is_absolute() {
        return Err("paths must be absolute".into());
    }
    let Some(name) = source.file_name() else { return Err("the source is not a folder".into()) };
    if source.parent().is_none() || source.components().count() < 3 {
        return Err("the source is too close to the root".into());
    }
    if destination != parent.join(name) {
        return Err("the destination is not inside the new folder".into());
    }
    if destination == source || parent.starts_with(source) || source.starts_with(destination) {
        return Err("the folders contain each other".into());
    }
    Ok(())
}

/// `true` when anything but folders is inside `dir`.
fn has_files(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else { return false };
    entries.flatten().any(|e| match e.file_type() {
        Ok(t) if t.is_dir() => has_files(&e.path()),
        _ => true,
    })
}

/// Removes `dir` and the folders below it when no file is inside (empty folders only: `remove_dir` refuses anything else).
fn remove_empty_tree(dir: &Path) {
    if has_files(dir) {
        return;
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                remove_empty_tree(&e.path());
            }
        }
    }
    let _ = fs::remove_dir(dir);
}

/// Reads the state of both folders.
pub fn decide(j: &MoveJournal) -> Decision {
    match (has_files(Path::new(&j.source)), has_files(Path::new(&j.destination))) {
        (true, false) => Decision::NeverStarted,
        (true, true) => Decision::FinishCopy,
        (false, true) => Decision::Record,
        (false, false) => Decision::Lost,
    }
}

/// `moveOnUnix` + `changeGameInstallPath`: moves the install folder into `new_parent` and tells legendary where it is now.
pub fn move_install(data_paths: &DataPaths, legendary: &Legendary, app_name: &str, install_path: &str, new_parent: &str) -> OpResult {
    move_install_with(data_paths, legendary, &Tools::detect(), app_name, install_path, new_parent)
}

pub fn move_install_with(
    data_paths: &DataPaths,
    legendary: &Legendary,
    tools: &Tools,
    app_name: &str,
    install_path: &str,
    new_parent: &str,
) -> OpResult {
    let source = PathBuf::from(install_path);
    let parent = PathBuf::from(new_parent);
    if install_path.is_empty() || !source.is_dir() {
        return OpResult::err(tr!("No install path found"));
    }
    if parent.starts_with(&source) {
        return OpResult::err(tr!(
            "New install path ({new_parent}) cannot be inside the current install path ({install_path}).",
            new_parent,
            install_path
        ));
    }
    let Some(name) = source.file_name() else { return OpResult::err(tr!("Invalid install path")) };
    let destination = parent.join(name);
    let journal = MoveJournal {
        app_name: app_name.into(),
        source: install_path.into(),
        destination: destination.to_string_lossy().into_owned(),
        new_parent: new_parent.into(),
        phase: Phase::Copying,
    };
    if let Err(why) = validate(&journal) {
        return OpResult::err(tr!("Can't move {install_path}: {error}", install_path, error = why));
    }

    // A journal of the same move: this is a retry, finish it. Another pending
    // move has to finish first (unless it turns out to be a dead one).
    let file = journal_path(data_paths);
    let mut resuming = false;
    if let Some(old) = read_journal(&file) {
        if old.app_name == journal.app_name && old.source == journal.source && old.destination == journal.destination {
            resuming = true;
        } else if validate(&old).is_ok() && matches!(decide(&old), Decision::FinishCopy | Decision::Record) {
            return OpResult::err(tr!(
                "The move of {game} was interrupted and has to finish first (it resumes when the launcher starts)",
                game = old.app_name
            ));
        } else {
            clear_journal(&file);
        }
    }
    let merge = resuming || has_files(&destination);
    if destination.exists() && has_files(&destination) && !resuming {
        return OpResult::err(tr!("{path} already exists and is not empty", path = destination.display()));
    }
    if destination.is_file() {
        return OpResult::err(tr!("{path} already exists and is not empty", path = destination.display()));
    }
    if let Err(err) = fs::create_dir_all(&parent) {
        return OpResult::err(format!("{err}"));
    }
    // Written before the first file moves: after this the move can be finished.
    if let Err(err) = write_journal(&file, &journal) {
        return OpResult::err(tr!("Could not write the move journal: {error}", error = format!("{err:#}")));
    }
    run_copy_and_record(data_paths, legendary, tools, &journal, merge)
}

/// The copy phase and what follows it.
fn run_copy_and_record(data_paths: &DataPaths, legendary: &Legendary, tools: &Tools, j: &MoveJournal, merge: bool) -> OpResult {
    let (source, destination) = (Path::new(&j.source), Path::new(&j.destination));
    if let Err(message) = move_dir(tools, source, destination, merge) {
        if !has_files(destination) {
            // Nothing moved: the failure left the game where it was.
            remove_empty_tree(destination);
            clear_journal(&journal_path(data_paths));
        }
        return OpResult::err(message);
    }
    finish_move(data_paths, legendary, j)
}

/// Every file is in the new folder: drop the old one and record the path.
fn finish_move(data_paths: &DataPaths, legendary: &Legendary, j: &MoveJournal) -> OpResult {
    let file = journal_path(data_paths);
    let source = Path::new(&j.source);
    let recording = MoveJournal { phase: Phase::Recording, ..j.clone() };
    if let Err(err) = write_journal(&file, &recording) {
        log::warn!("updating the move journal: {err:#}");
    }
    // Only empty folders may be left in the source now.
    if has_files(source) {
        return OpResult::err(tr!("Some files could not be moved out of {path}", path = source.display()));
    }
    if source.exists() {
        if let Err(e) = fs::remove_dir_all(source) {
            return OpResult::err(tr!("Copied, but the old folder could not be removed: {error}", error = e));
        }
    }
    let args = ["move", j.app_name.as_str(), j.new_parent.as_str(), "--skip-move"];
    match legendary.run(&args, &[]) {
        Err(err) => OpResult::err(format!("{err:#}")),
        Ok(out) if out.success() => {
            library::sync_logged(data_paths);
            clear_journal(&file);
            OpResult::ok(j.destination.clone())
        }
        Ok(out) => OpResult::err(tr!("Moved, but legendary could not record the new path: {error}", error = out.error_lines())),
    }
}

/// Finishes the move an earlier run was interrupted in.
pub fn resume_interrupted_move(data_paths: &DataPaths, legendary: &Legendary) -> Option<OpResult> {
    resume_interrupted_move_with(data_paths, legendary, &Tools::detect())
}

pub fn resume_interrupted_move_with(data_paths: &DataPaths, legendary: &Legendary, tools: &Tools) -> Option<OpResult> {
    let j = pending_move(data_paths)?;
    let file = journal_path(data_paths);
    let title = game_title(data_paths, &j.app_name).unwrap_or_else(|| j.app_name.clone());
    let decision = decide(&j);
    log::info!("resuming the interrupted move of {} ({:?}, {decision:?})", j.app_name, j.phase);
    let result = match decision {
        Decision::NeverStarted => {
            remove_empty_tree(Path::new(&j.destination));
            clear_journal(&file);
            return Some(OpResult::ok(tr!("The move of {title} never started; nothing was changed", title)));
        }
        Decision::Lost => {
            clear_journal(&file);
            return Some(OpResult::err(tr!(
                "The move of {title} was interrupted and neither {source} nor {destination} has files any more",
                title,
                source = j.source,
                destination = j.destination
            )));
        }
        Decision::FinishCopy => run_copy_and_record(data_paths, legendary, tools, &j, true),
        Decision::Record => finish_move(data_paths, legendary, &j),
    };
    Some(if result.ok { OpResult::ok(tr!("Finished moving {title}", title)) } else { result })
}

fn game_title(data_paths: &DataPaths, app_name: &str) -> Option<String> {
    let library = CacheStore::library(data_paths).get("library")?;
    library
        .as_array()?
        .iter()
        .find(|g| g.get("app_name").and_then(|v| v.as_str()) == Some(app_name))?
        .get("title")?
        .as_str()
        .map(str::to_string)
}

/// Moves the contents of `source` into `destination` (which may exist and be
/// empty, or hold part of the files when `merge`).
fn move_dir(tools: &Tools, source: &Path, destination: &Path, merge: bool) -> Result<(), String> {
    if cfg!(windows) {
        return native_move(source, destination, merge);
    }
    let run = |cmd: &mut Command| -> Result<(), String> {
        let out = proc::output(cmd).map_err(|e| e.to_string())?;
        if out.success() {
            Ok(())
        } else {
            let why = out.stderr_text().trim().to_string();
            Err(if why.is_empty() { format!("{:?} exited with {:?}", cmd.get_program(), out.code) } else { why })
        }
    };
    if let Some(rsync) = &tools.rsync {
        let origin = format!("{}/", source.display());
        return run(Command::new(rsync).args(["--archive", "--no-human-readable", "--remove-source-files"]).arg(&origin).arg(destination));
    }
    if merge {
        // `mv` would nest the folder inside a destination that already exists.
        let origin = format!("{}/.", source.display());
        run(Command::new("cp").arg("-a").arg(&origin).arg(format!("{}/", destination.display())))?;
        return fs::remove_dir_all(source).map_err(|e| tr!("Copied, but the old folder could not be removed: {error}", error = e));
    }
    if destination.is_dir() {
        // `mv src dest` puts src inside an existing folder: an empty one is replaced instead.
        fs::remove_dir(destination).map_err(|e| format!("{} already exists: {e}", destination.display()))?;
    }
    run(Command::new("mv").arg("-f").arg(source).arg(destination))
}

#[cfg_attr(not(windows), allow(dead_code))]
fn native_move(source: &Path, destination: &Path, merge: bool) -> Result<(), String> {
    if !merge {
        if destination.is_dir() {
            // An empty folder is replaced: a rename refuses to land on it.
            fs::remove_dir(destination).map_err(|e| format!("{} already exists: {e}", destination.display()))?;
        }
        match fs::rename(source, destination) {
            Ok(()) => return Ok(()),
            // Another drive (or a folder Windows will not rename at once):
            // file by file below.
            Err(e) => log::info!("moving {} file by file ({e})", source.display()),
        }
    }
    move_files(source, destination).map_err(|e| e.to_string())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn move_files(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let (from, to) = (entry.path(), destination.join(entry.file_name()));
        if entry.file_type()?.is_dir() {
            move_files(&from, &to)?;
            continue;
        }
        if fs::rename(&from, &to).is_ok() {
            continue;
        }
        fs::copy(&from, &to).map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", from.display())))?;
        if let Err(e) = fs::remove_file(&from) {
            // Read-only files (some games ship them) cannot be removed as they are.
            let mut perms = fs::metadata(&from)?.permissions();
            if !perms.readonly() {
                return Err(e);
            }
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            fs::set_permissions(&from, perms)?;
            fs::remove_file(&from)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod native_tests {
    use super::*;
    use crate::cmd::testing::{fake_tool, FakeTool, Reply};

    struct Fx {
        _dir: tempfile::TempDir,
        data_paths: DataPaths,
        tool: FakeTool,
        lg: Legendary,
        parent: PathBuf,
    }

    const NO_RSYNC: Tools = Tools { rsync: None };

    impl Fx {
        fn new(reply: Reply) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let data_paths = DataPaths::at(dir.path().join("h"));
            fs::create_dir_all(data_paths.legendary_config_dir()).unwrap();
            let tool = fake_tool(dir.path()).otherwise(reply);
            let lg = Legendary::with_bin(tool.bin(), data_paths.legendary_config_dir());
            let source = dir.path().join("old").join("Control");
            fs::create_dir_all(source.join("sub")).unwrap();
            fs::write(source.join("a.txt"), "a").unwrap();
            fs::write(source.join("sub").join("b.txt"), "b").unwrap();
            let parent = dir.path().join("new");
            Self { _dir: dir, data_paths, tool, lg, parent }
        }

        fn dest(&self) -> PathBuf {
            self.parent.join("Control")
        }

        fn journal(&self) -> Option<MoveJournal> {
            read_journal(&journal_path(&self.data_paths))
        }

        fn moves(&self) -> Vec<String> {
            self.tool.calls().into_iter().filter(|c| c.starts_with("move ")).collect()
        }
    }

    #[test]
    fn journals_with_paths_too_close_to_the_root_are_dropped() {
        let fx = Fx::new(Reply::new());
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        let j = MoveJournal {
            app_name: "Calluna".into(),
            source: root.into(),
            destination: fx.dest().to_string_lossy().into(),
            new_parent: fx.parent.to_string_lossy().into(),
            phase: Phase::Recording,
        };
        write_journal(&journal_path(&fx.data_paths), &j).unwrap();
        assert!(resume_interrupted_move_with(&fx.data_paths, &fx.lg, &NO_RSYNC).is_none());
        assert!(fx.journal().is_none() && fx.moves().is_empty());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::cmd::testing::{calls, fake};
    use std::os::unix::fs::PermissionsExt;

    struct Fx {
        dir: tempfile::TempDir,
        data_paths: DataPaths,
        lg: Legendary,
        source: PathBuf,
        parent: PathBuf,
    }

    impl Fx {
        fn new(legendary_body: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let data_paths = DataPaths::at(dir.path().join("h"));
            fs::create_dir_all(data_paths.legendary_config_dir()).unwrap();
            let lg = fake(dir.path(), legendary_body);
            let source = dir.path().join("old/Control");
            fs::create_dir_all(source.join("sub")).unwrap();
            fs::write(source.join("a.txt"), "a").unwrap();
            fs::write(source.join("sub/b.txt"), "b").unwrap();
            let parent = dir.path().join("new");
            Self { dir, data_paths, lg, source, parent }
        }

        fn dest(&self) -> PathBuf {
            self.parent.join("Control")
        }

        fn journal(&self) -> Option<MoveJournal> {
            read_journal(&journal_path(&self.data_paths))
        }

        fn mv(&self, tools: &Tools) -> OpResult {
            move_install_with(&self.data_paths, &self.lg, tools, "Calluna", self.source.to_str().unwrap(), self.parent.to_str().unwrap())
        }

        fn resume(&self, tools: &Tools) -> Option<OpResult> {
            resume_interrupted_move_with(&self.data_paths, &self.lg, tools)
        }

        fn legendary_moves(&self) -> usize {
            calls(self.dir.path()).iter().filter(|c| c.starts_with("move ")).count()
        }

        fn fake_rsync(&self, name: &str, body: &str) -> Tools {
            let bin = self.dir.path().join(name);
            fs::write(&bin, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
            Tools { rsync: Some(bin.to_string_lossy().into_owned()) }
        }

        fn complete_rsync(&self) -> Tools {
            self.fake_rsync("rsync-ok", "mkdir -p \"$5\" && cp -a \"$4.\" \"$5/\" && find \"$4\" -type f -delete")
        }

        fn dying_rsync(&self) -> Tools {
            self.fake_rsync("rsync-dies", "mkdir -p \"$5/sub\" && mv \"$4a.txt\" \"$5/a.txt\" && exit 20")
        }
    }

    const NO_RSYNC: Tools = Tools { rsync: None };

    #[test]
    fn an_interrupted_copy_is_finished_by_the_resume() {
        let fx = Fx::new("true");
        let r = fx.mv(&fx.dying_rsync());
        assert!(!r.ok);
        assert!(fx.dest().join("a.txt").exists() && fx.source.join("sub/b.txt").exists());
        assert_eq!(fx.journal().unwrap().phase, Phase::Copying);
        assert_eq!(decide(&fx.journal().unwrap()), Decision::FinishCopy);
        assert_eq!(fx.legendary_moves(), 0);

        let r = fx.resume(&fx.complete_rsync()).unwrap();
        assert!(r.ok, "{}", r.message);
        assert_eq!(r.message, "Finished moving Calluna");
        assert!(fx.dest().join("a.txt").exists() && fx.dest().join("sub/b.txt").exists());
        assert!(!fx.source.exists());
        assert!(fx.journal().is_none());
        assert_eq!(fx.legendary_moves(), 1);
        assert!(fx.resume(&fx.complete_rsync()).is_none());
    }

    #[test]
    fn another_unfinished_move_blocks_a_new_one_but_a_dead_one_does_not() {
        let fx = Fx::new("true");
        assert!(!fx.mv(&fx.dying_rsync()).ok);
        let other = fx.dir.path().join("other/Hades");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("f"), "x").unwrap();
        let r = move_install_with(
            &fx.data_paths,
            &fx.lg,
            &NO_RSYNC,
            "Other",
            other.to_str().unwrap(),
            fx.dir.path().join("n2").to_str().unwrap(),
        );
        assert!(!r.ok && r.message.contains("Calluna"), "{}", r.message);
        assert!(other.join("f").exists());

        fs::remove_dir_all(&fx.source).unwrap();
        fs::remove_dir_all(fx.dest()).unwrap();
        let r = move_install_with(
            &fx.data_paths,
            &fx.lg,
            &NO_RSYNC,
            "Other",
            other.to_str().unwrap(),
            fx.dir.path().join("n2").to_str().unwrap(),
        );
        assert!(r.ok, "{}", r.message);
    }
}
