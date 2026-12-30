//! Shared protection for Epic and GOG. A store can inspect or stage data without ever receiving
//! the player's save path. Only this module can install a staged copy or advance the common base.

mod decision;
mod local;
mod vault;

use std::collections::BTreeMap;

use anyhow::{bail, ensure, Context, Result};
use heronite_data::DataPaths;
use heronite_i18n::tr;
use serde::{Deserialize, Serialize};

use decision::{ask, covers, plan, with_missing_folders, Plan};
pub use decision::{Choice, Mode, Outcome, Question, Reason, Source, Version};
pub use local::{checked_subfolder, valid_component, valid_relative, Folders};
pub(crate) use vault::check_launch;
pub use vault::{fingerprint, game_lock, LocalScope, SaveLock, Session, Vault};

/// The launch cannot safely proceed with a pending decision or a partially applied download.
#[derive(Debug)]
pub struct Blocked;

impl std::fmt::Display for Blocked {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(tr!("Check the protected copies in Cloud saves before playing."))
    }
}

impl std::error::Error for Blocked {}

/// Preserve the actionable reason shown by the settings panel while also stopping launch.
fn blocked(error: anyhow::Error) -> anyhow::Error {
    let message = error.to_string();
    error.context(Blocked).context(message)
}

fn backup_problem() -> &'static str {
    tr!("Could not verify a backup. Check disk space and folder permissions.")
}

fn interrupted() -> &'static str {
    tr!("Sync stopped before verification. Check the protected copies in Cloud saves.")
}

fn changed() -> &'static str {
    tr!("Saves changed during sync. Compare the copies again.")
}

pub struct Request<'a> {
    pub mode: Mode,
    pub session: Option<&'a Session>,
    pub ask: &'a dyn Fn(Question) -> Choice,
    /// Re-check cancellation, account and settings after a wait and before committing.
    pub check: &'a dyn Fn() -> Result<()>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    digest: String,
    pub size: u64,
    pub modified: Option<i64>,
}

// Clock skew, coarse timestamps, and a game touching unchanged files must not decide a conflict.
impl PartialEq for Item {
    fn eq(&self, other: &Self) -> bool {
        self.size == other.size && self.digest == other.digest
    }
}

pub type Files = BTreeMap<String, Item>;

pub trait Provider {
    /// A read-only, content-sensitive identity of the current cloud snapshot. No access tokens or signed URLs.
    fn revision(&mut self) -> Result<String>;
    /// Materialise the inspected revision, failing on an incomplete response.
    fn download(&self, vault: &Vault, check: &dyn Fn() -> Result<()>) -> Result<Files>;
    /// A provider may forbid syncing particular PC files (for example, GOG's don't-sync marker).
    fn check_pc(&self, _pc: &Files) -> Result<()> {
        Ok(())
    }
    /// Only publish verified private copies. Check again immediately before each destructive request.
    fn upload(
        &mut self,
        vault: &Vault,
        pc: &Files,
        cloud: &Files,
        check: &dyn Fn() -> Result<()>,
        commit: &dyn Fn() -> Result<()>,
    ) -> Result<()>;
}

#[derive(Serialize, Deserialize)]
struct Confirmed {
    revision: String,
    files: Files,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Pair {
    pc: Files,
    cloud: Files,
}

/// Only the two endpoints of a local installation are complete game states.
/// An interrupted retry can also have a mixture of those endpoints on disk.
#[derive(Serialize, Deserialize)]
struct Installation {
    original: Files,
    target: Files,
    restore: bool,
    partial: Option<Files>,
}

impl Installation {
    /// Removing a whole location is only safe when the interrupted transfer
    /// introduced it and every file on disk still matches a protected endpoint.
    fn can_revert_added_locations(&self, pc: &Files) -> bool {
        if self.original.is_empty() || covers(&self.original, pc) {
            return false;
        }
        let original = local::names_for(&self.original, pc);
        let target = local::names_for(&self.target, pc);
        pc.iter().all(|(name, file)| original.get(name) == Some(file) || target.get(name) == Some(file))
    }
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    scope: Option<LocalScope>,
    confirmed: Option<Confirmed>,
    /// An unanswered comparison, interrupted write, or restore prevents an automatic upload on exit.
    pending: bool,
    /// Keep both sides of the last explicit decision across subsequent automatic syncs.
    /// A retry can also need the originals from before a partial write or deferred launch.
    decision: Vec<Pair>,
    /// A comparison, however often it is deferred, must not retire the originals
    /// from the last actual replacement.
    backup: Option<Pair>,
    comparison: Option<Pair>,
    undo: Option<Files>,
    interrupted: Option<Pair>,
    /// The previous undo remains available until a restore actually succeeds.
    install: Option<Installation>,
    uploading: bool,
}

impl State {
    fn begin_install(&mut self, pc: Files, target: Files, restore: bool) {
        let (original, partial) = match self.install.take() {
            // Never promote a partly installed PC copy to the new rollback point.
            Some(previous) => (previous.original, Some(pc)),
            None => (pc, None),
        };
        self.install = Some(Installation { original, target, restore, partial });
    }

    /// Reconcile the durable intent with a fresh scan after success, rollback or a crash.
    /// A failed undo cannot release the only reference to the selected backup.
    fn finish_install(&mut self, pc: &Files) -> bool {
        let Some(install) = &self.install else { return false };
        if !local::same(pc, &install.original) {
            if !local::same(pc, &install.target) {
                return false;
            }
            if install.restore {
                self.undo = Some(install.original.clone());
            }
        }
        self.install = None;
        true
    }

    fn backups<'a>(&'a self) -> Vec<(Source, &'a Files)> {
        let mut backups: Vec<(Source, &Files)> = Vec::new();
        let mut add = |source, files: &'a Files| {
            if !files.is_empty() && !backups.iter().any(|(_, other)| local::same(other, files)) {
                backups.push((source, files));
            }
        };
        if let Some(files) = &self.undo {
            add(Source::BeforeRestore, files);
        }
        for pair in self.interrupted.iter().chain(&self.comparison).chain(&self.decision) {
            add(Source::BackupPc, &pair.pc);
            add(Source::BackupCloud, &pair.cloud);
        }
        if let Some(base) = &self.confirmed {
            add(Source::LastSync, &base.files);
        }
        if let Some(pair) = &self.backup {
            add(Source::BackupPc, &pair.pc);
            add(Source::BackupCloud, &pair.cloud);
        }
        if let Some(install) = &self.install {
            add(Source::BackupPc, &install.original);
            add(Source::Recovery, &install.target);
        }
        backups
    }

    fn copies(&self) -> impl Iterator<Item = &Files> {
        // Retain the bytes from an interrupted attempt, but never offer
        // that partial state as a working copy.
        self.backups().into_iter().map(|(_, files)| files).chain(self.install.as_ref().and_then(|op| op.partial.as_ref()))
    }
}

pub struct Game<'a> {
    pub paths: &'a DataPaths,
    pub runner: &'a str,
    pub app: &'a str,
    pub account: &'a str,
    /// Identifies the prefix, client and selection filters in addition to the actual save folders.
    pub scope: &'a str,
    pub folders: Folders,
    /// Re-resolve the store's locations at transfer boundaries. A Wine profile or
    /// Windows known folder can change without changing the configured prefix.
    pub locations_current: &'a dyn Fn() -> bool,
    pub include: &'a dyn Fn(&str) -> bool,
}

impl Game<'_> {
    fn validate_locations(&self) -> Result<()> {
        ensure!((self.locations_current)(), tr!("Save settings changed. Please sync again."));
        Ok(())
    }

    pub fn run<P: Provider>(&self, request: &Request, connect: impl FnOnce() -> Result<P>) -> Result<Outcome> {
        ensure!(!self.account.is_empty() && !self.app.is_empty(), "Missing save identity");
        (request.check)()?;
        let roots = local::resolve(self.paths, &self.folders).context(tr!("Check the save paths and folder permissions."))?;
        let key =
            format!("{}.{}", fingerprint(&(self.runner, self.app))?, fingerprint(&(self.account, self.scope, local::identity(&roots)))?);
        let scope = LocalScope::new(Some(self.account), &roots)?;
        let mut held = None;
        if let Some(session) = request.session {
            match request.mode {
                Mode::BeforePlay => ensure!(!session.verified(), "Save session already started"),
                Mode::AfterPlay => {
                    ensure!(session.key.get() == Some(&key), "Save account or folders changed while playing");
                    held = session.held.lock().map_err(|_| Blocked)?.take();
                }
                _ => {}
            }
        }
        let vault = match held {
            Some(vault) => vault,
            None => Vault::open(self.paths, &key, &scope).map_err(blocked)?,
        };
        let result = self.run_locked(request, connect, &roots, &vault, scope);
        if let Some(session) = request.session {
            let ready_to_play =
                request.mode == Mode::BeforePlay && matches!(result, Ok(Outcome::Verified | Outcome::Skipped | Outcome::PlayOffline));
            if ready_to_play && matches!(result, Ok(Outcome::Verified | Outcome::Skipped)) {
                session.key.set(key).map_err(|_| Blocked)?;
            }
            // A mod mount can still be writing files after the post-game sync.
            // The launcher releases these folders when all its cleanup is done.
            if ready_to_play || request.mode == Mode::AfterPlay {
                *session.held.lock().map_err(|_| Blocked)? = Some(vault);
            }
        }
        result
    }

    fn run_locked<P: Provider>(
        &self,
        request: &Request,
        connect: impl FnOnce() -> Result<P>,
        roots: &Folders,
        vault: &Vault,
        scope: LocalScope,
    ) -> Result<Outcome> {
        let mut state = match vault.state() {
            Ok(state) => state,
            Err(_) if matches!(request.mode, Mode::Both | Mode::Restore) => vault.recover().context(Blocked)?,
            Err(error) => return Err(error.context(Blocked)),
        };
        ensure!(state.scope.as_ref().is_none_or(|s| *s == scope), Blocked);
        state.scope = Some(scope);
        let result = self.transfer(request, connect, roots, vault, &mut state);
        // A failed read can leave staged objects, and the in-memory state can be ahead of
        // the journal. Only prune against the latest durable references.
        if !matches!(result, Ok(Outcome::Verified | Outcome::Restored)) {
            if let Ok(mut durable) = vault.state() {
                if durable.install.is_some() && local::scan(roots, self.include, None).is_ok_and(|files| durable.finish_install(&files)) {
                    vault.save(&durable).context(Blocked)?;
                }
                vault.prune(&durable);
            }
        }
        if state.pending {
            result.map_err(blocked)
        } else {
            result
        }
    }

    fn transfer<P: Provider>(
        &self,
        request: &Request,
        connect: impl FnOnce() -> Result<P>,
        roots: &Folders,
        vault: &Vault,
        state: &mut State,
    ) -> Result<Outcome> {
        if state.pending && request.mode == Mode::AfterPlay {
            return Ok(Outcome::Deferred);
        }
        let check = || {
            (request.check)()?;
            ensure!(local::identity(&local::resolve(self.paths, &self.folders)?) == local::identity(roots), changed());
            Ok(())
        };
        let scan = || local::scan(roots, self.include, None);
        let pc = scan().context(tr!("Check the save paths and folder permissions."))?;
        let check_locations = || {
            check()?;
            self.validate_locations()
        };
        let recheck = || {
            check_locations()?;
            ensure!(scan()? == pc, changed());
            Ok(())
        };
        if state.finish_install(&pc) {
            vault.save(state).context(Blocked)?;
        }
        if request.mode == Mode::Restore {
            return self.restore(request, vault, roots, state, &pc, &check, &recheck);
        }
        ensure!(state.install.is_none(), Blocked);
        let mut remote = connect().context(tr!("Could not connect to cloud saves. Check your connection and sign-in."))?;
        let mut revision = remote.revision().context(tr!("Could not verify the cloud copy. Please try again."))?;
        remote.check_pc(&pc)?;
        let cloud = match &state.confirmed {
            Some(base) if base.revision == revision && vault.verify_all(&base.files).is_ok() => {
                if !state.pending && local::same(&base.files, &pc) {
                    recheck()?;
                    return Ok(Outcome::Verified);
                }
                base.files.clone()
            }
            // If the disk copy was lost, repair it only from a fresh reading of the store.
            _ => remote.download(vault, &check).context(tr!("Could not verify the cloud copy. Please try again."))?,
        };
        local::validate(roots, &cloud, self.include).context(tr!("Could not verify the cloud copy. Please try again."))?;
        let decision = plan(request.mode, &pc, &cloud, state);
        if decision == Plan::Skip {
            check_locations()?;
            return Ok(Outcome::Skipped);
        }
        if decision != Plan::Equal {
            let conflict = plan(Mode::Both, &pc, &cloud, state) == Plan::Ask;
            // A known conflict must stop launch even if protecting the PC copy
            // fails before we can persist the question or show it to the player.
            state.pending |= conflict;
            let saved = local::scan(roots, self.include, Some(vault)).context(backup_problem())?;
            ensure!(saved == pc, changed());
            vault.verify_all(&cloud).context(backup_problem())?;
            let pair = Pair { pc: saved, cloud: cloud.clone() };
            // Journal an unresolved conflict before asking. Cancelling an optional
            // force action alone must not turn a one-sided edit into a conflict.
            if conflict {
                let original = state.interrupted.get_or_insert_with(|| pair.clone());
                state.comparison = (*original != pair).then(|| pair.clone());
                vault.save(state).context(backup_problem())?;
            }
            let action = match decision {
                Plan::Upload => Choice::UsePc,
                Plan::Download => Choice::UseCloud,
                _ => {
                    check()?;
                    match ask(request, state, &pc, &cloud) {
                        Choice::PlayOffline => {
                            check_locations()?;
                            return Ok(Outcome::PlayOffline);
                        }
                        Choice::Later => return Ok(Outcome::Deferred),
                        choice => choice,
                    }
                }
            };
            vault.verify_all(&pc).context(backup_problem())?;
            vault.verify_all(&cloud).context(backup_problem())?;
            recheck()?;
            ensure!(remote.revision().context(tr!("Could not verify the cloud copy. Please try again."))? == revision, changed());
            recheck()?;
            // A stale answer is not a torn download. Arm recovery only after revalidation.
            if decision == Plan::Ask {
                state.decision = state.interrupted.iter().cloned().collect();
                if state.decision.first() != Some(&pair) {
                    state.decision.push(pair.clone());
                }
            }
            state.comparison = None;
            state.backup = Some(pair);
            // Do not rotate out the last complete cloud copy when retrying a partial upload.
            if !state.uploading {
                state.interrupted = state.backup.clone();
            }
            let upload = matches!(action, Choice::UsePc | Choice::CopyPcFolders);
            let extra = match action {
                Choice::CopyPcFolders => Some(with_missing_folders(&cloud, &pc)),
                Choice::CopyCloudFolders => Some(with_missing_folders(&pc, &cloud)),
                _ => None,
            };
            if upload {
                state.uploading = true;
            } else {
                state.begin_install(pc.clone(), extra.as_ref().unwrap_or(&cloud).clone(), false);
            }
            state.pending = true;
            vault.save(state).context(backup_problem())?;
            if upload {
                let target = local::names_for(extra.as_ref().unwrap_or(&pc), &cloud);
                remote.upload(vault, &target, &cloud, &check, &recheck).context(interrupted())?;
                revision = remote.revision().context(interrupted())?;
                let readback = remote.download(vault, &check).context(interrupted())?;
                ensure!(readback == *target, interrupted());
            } else {
                let target = extra.as_ref().unwrap_or(&cloud);
                local::apply(vault, roots, &pc, target, &check).context(interrupted())?;
                let installed = scan().context(interrupted())?;
                ensure!(local::same(&installed, target) && state.finish_install(&installed), interrupted());
            }
            state.uploading = false;
            if let Some(extra) = extra {
                ensure!(remote.revision()? == revision && local::same(&scan()?, if upload { &pc } else { &extra }), changed());
                check_locations()?;
                // The requested transfer succeeded, but the two sets still differ.
                // The next comparison needs a choice, never a post-game upload.
                vault.save(state).context(interrupted())?;
                return Ok(Outcome::CopiedFolders);
            }
            let files = if upload { local::names_for(&pc, &cloud).into_owned() } else { cloud };
            state.confirmed = Some(Confirmed { revision, files });
        } else {
            // A retry can find the stores already in agreement, including after
            // a lost response. It is not a new explicit choice or replacement.
            if let Some(original) = state.interrupted.take().filter(|pair| state.backup.as_ref() != Some(pair)) {
                state.comparison = Some(original);
            }
            state.confirmed = Some(Confirmed { revision, files: cloud });
        }
        let base = state.confirmed.as_ref().context("Missing sync result")?;
        ensure!(
            remote.revision().context(interrupted())? == base.revision && local::same(&scan().context(interrupted())?, &base.files),
            changed()
        );
        check_locations()?;
        state.interrupted = None;
        state.uploading = false;
        state.pending = false;
        vault.save(state).context(Blocked)?;
        vault.prune(state);
        Ok(Outcome::Verified)
    }

    fn restore(
        &self,
        request: &Request,
        vault: &Vault,
        roots: &Folders,
        state: &mut State,
        pc: &Files,
        check: &dyn Fn() -> Result<()>,
        recheck: &dyn Fn() -> Result<()>,
    ) -> Result<Outcome> {
        let choices = state.backups();
        if choices.is_empty() {
            bail!(tr!("No protected save copy is available for these folders."));
        }
        let mut versions = vec![Version::new(Source::Pc, pc, &Files::new(), None)];
        // A missing folder may be left alone during a normal restore, but it
        // could contain half of an interrupted download during recovery.
        let rollback = state
            .install
            .as_ref()
            .filter(|op| op.can_revert_added_locations(pc))
            .and_then(|op| choices.iter().position(|(_, files)| local::same(files, &op.original)));
        let usable = |files: &Files| state.install.is_none() || covers(files, pc);
        for (i, (source, files)) in choices.iter().enumerate() {
            if rollback == Some(i) {
                versions.push(Version::new(Source::BeforeInterruption, files, pc, Some(Choice::Restore(i))));
                continue;
            }
            let choice = (usable(files) && !local::same(&with_missing_folders(files, pc), pc)).then_some(Choice::Restore(i));
            versions.push(Version::new(*source, files, pc, choice));
        }
        let Choice::Restore(i) = (request.ask)(Question { mode: Mode::Restore, reason: Reason::Restore, versions }) else {
            return Ok(Outcome::Deferred);
        };
        let Some((_, files)) = choices.get(i) else { return Ok(Outcome::Deferred) };
        let files = if rollback == Some(i) {
            (*files).clone()
        } else {
            ensure!(usable(files), Blocked);
            with_missing_folders(files, pc)
        };
        if local::same(&files, pc) {
            return Ok(Outcome::Deferred);
        }
        local::validate(roots, &files, self.include)?;
        let saved = local::scan(roots, self.include, Some(vault)).context(backup_problem())?;
        vault.verify_all(&files).context(backup_problem())?;
        ensure!(saved == *pc, changed());
        recheck()?;
        if state.install.is_some() {
            // A previous recovery attempt may itself have stopped or been
            // blocked by an excluded file. Keep its earlier paths usable.
            for attempted in state.copies() {
                local::clear_interrupted_parents(roots, attempted, &files);
            }
        }
        // Keep both endpoints of the interrupted operation across another
        // cancellation or crash while returning to its original PC copy.
        if rollback != Some(i) {
            state.begin_install(saved, files.clone(), true);
        }
        state.pending = true;
        vault.save(state).context(backup_problem())?;
        local::apply(vault, roots, pc, &files, check).context(Blocked)?;
        let installed = local::scan(roots, self.include, None).context(Blocked)?;
        check()?;
        self.validate_locations()?;
        ensure!(local::same(&installed, &files) && state.finish_install(&installed), Blocked);
        vault.save(state).context(Blocked)?;
        vault.prune(state);
        Ok(Outcome::Restored)
    }
}

#[cfg(test)]
mod tests;
