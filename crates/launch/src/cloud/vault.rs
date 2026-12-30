//! Private, content-addressed save copies. Only a fully verified copy may enter the journal.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use anyhow::{ensure, Context, Result};
use heronite_data::{temps, DataPaths};
use heronite_i18n::tr;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use super::{Files, Folders, Item, State};

const DIR: &str = "cloud-save-protection";
pub(super) const MAX_FILE: u64 = 4 << 30;

/// Stable identity for provider revisions and local namespaces. Never use an external id as a path.
pub fn fingerprint(value: &impl serde::Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

/// On Unix the file and the directory entry that publishes it have separate durability barriers.
pub(super) fn sync_parent(path: &Path) -> Result<()> {
    if cfg!(unix) {
        File::open(path.parent().context("Missing parent directory")?)?.sync_all()?;
    }
    Ok(())
}

fn private_dir(path: &Path) -> Result<()> {
    match fs::create_dir(path) {
        Ok(()) => {
            heronite_platform::fs::make_private(path)?;
            sync_parent(path)?;
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            ensure!(plain(path)?.is_dir(), "Invalid cloud save directory");
        }
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

pub(super) fn plain(path: &Path) -> io::Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path)?;
    // On Windows Rust checks the name-surrogate bit. This rejects junctions
    // and symlinks while allowing ordinary OneDrive files that we can read.
    if meta.is_symlink() || !(meta.is_file() || meta.is_dir()) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("Unsafe save path: {}", path.display())));
    }
    Ok(meta)
}

/// A game or folder lock belongs to its operation. A process spawned on
/// another thread may still hold a duplicate descriptor between fork and
/// exec, so simply closing our handle can leave the next operation blocked.
#[derive(Debug)]
pub struct SaveLock(File);

impl Drop for SaveLock {
    fn drop(&mut self) {
        if let Err(error) = self.0.unlock() {
            log::warn!("releasing cloud save lock: {error}");
        }
    }
}

fn lock(paths: &DataPaths, key: &str, shared: bool) -> Result<SaveLock> {
    ensure!(key.len() == 64 && key.bytes().all(|c| c.is_ascii_hexdigit()), "Invalid save lock identity");
    fs::create_dir_all(&paths.root)?;
    let dir = paths.root.join(DIR);
    private_dir(&dir)?;
    let path = dir.join(format!("{key}.lock"));
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path)?;
    ensure!(plain(&path)?.is_file(), "Invalid save lock");
    let result = if shared { file.try_lock_shared() } else { file.try_lock() };
    result.context(tr!("Another operation is running for this game"))?;
    Ok(SaveLock(file))
}

/// Held for the whole game session, or the whole manual operation, including any time spent waiting for the player.
pub fn game_lock(paths: &DataPaths, runner: &str, app: &str) -> Result<SaveLock> {
    lock(paths, &fingerprint(&(runner, app))?, false)
}

/// A local, non-secret identity for offline launch checks. The map contains
/// hashed canonical folders (exclusive) and ancestors (shared), never raw paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalScope {
    account: Option<String>,
    folders: BTreeMap<String, bool>,
}

impl LocalScope {
    pub fn resolve(paths: &DataPaths, account: Option<&str>, folders: &Folders) -> Result<Self> {
        Self::new(account, &super::local::resolve(paths, folders)?)
    }

    pub(super) fn new(account: Option<&str>, roots: &Folders) -> Result<Self> {
        // Different games may share a directory, or one may sync a subfolder of the other.
        // Shared ancestor locks permit unrelated transfers while a comparison is open.
        let mut wanted = BTreeMap::new();
        for root in roots.values() {
            for path in root.ancestors() {
                let name = path.to_str().context("Invalid save path")?;
                let name = if cfg!(windows) { name.to_lowercase() } else { name.to_owned() };
                let id = fingerprint(&("folder", name))?;
                let shared = path != root;
                wanted.entry(id).and_modify(|prior| *prior &= shared).or_insert(shared);
            }
        }
        Ok(Self { account: account.map(|id| fingerprint(&id)).transpose()?, folders: wanted })
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.folders.iter().any(|(id, &shared)| other.folders.get(id).is_some_and(|&also_shared| !shared || !also_shared))
    }

    fn acquire(&self, paths: &DataPaths, owner: Option<&str>) -> Result<Vec<SaveLock>> {
        let locks = self.folders.iter().map(|(id, &shared)| lock(paths, id, shared)).collect::<Result<Vec<_>>>()?;
        // A terminated process releases its locks, but a different account,
        // title or store can still point at the same half-installed files.
        // Only read journals with an outstanding local write. The journal,
        // not the presence of a possibly stale marker, decides if recovery is due.
        for entry in fs::read_dir(paths.root.join(DIR))? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(key) = name.to_str().and_then(|s| s.strip_suffix(".installing")) else { continue };
            if Some(key) == owner {
                continue;
            }
            let dir = entry.path().with_extension("");
            ensure!(plain(&dir)?.is_dir(), super::Blocked);
            let other = Vault { dir: dir.canonicalize()?, _locks: vec![] };
            let state = other.state().or_else(|_| other.recover()).context(super::Blocked)?;
            if state.install.is_some() {
                ensure!(!self.overlaps(&state.scope.context(super::Blocked)?), super::Blocked);
            }
        }
        Ok(locks)
    }
}

/// The game lock is held. Even if discovery or the network is unavailable,
/// never let the game start on an interrupted local replacement. Unknown
/// locations fail closed. A known, unrelated prefix cannot block this launch.
pub(crate) fn check_launch(
    paths: &DataPaths,
    runner: &str,
    app: &str,
    automatic: bool,
    active: Option<&LocalScope>,
) -> Result<Vec<SaveLock>> {
    let prefix = format!("{}.", fingerprint(&(runner, app))?);
    for entry in fs::read_dir(paths.root.join(DIR))? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(key) = name.to_str().and_then(|s| s.strip_prefix(&prefix)) else { continue };
        if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        ensure!(plain(&entry.path())?.is_dir(), super::Blocked);
        let vault = Vault { dir: entry.path().canonicalize()?, _locks: vec![] };
        let state = vault.state().context(super::Blocked)?;
        if let Some((now, prior)) = active.zip(state.scope.as_ref()) {
            if !now.overlaps(prior) {
                continue;
            }
            // Torn files affect every account using this path. An unresolved
            // cloud choice only belongs to the account and locations it compared.
            ensure!(state.install.is_none(), super::Blocked);
            if now.folders != prior.folders || (now.account.is_some() && now.account != prior.account) {
                continue;
            }
        }
        ensure!(state.install.is_none() && (!automatic || !state.pending), super::Blocked);
    }
    active.map_or_else(|| Ok(Vec::new()), |scope| scope.acquire(paths, None))
}

pub(super) fn hash(mut input: impl Read, mut output: impl Write) -> Result<(String, u64)> {
    let mut sha = Sha256::new();
    let mut buf = [0; 64 * 1024];
    let mut size = 0;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        ensure!(size <= MAX_FILE, "Save file is too large");
        sha.update(&buf[..n]);
        output.write_all(&buf[..n])?;
    }
    Ok((format!("{:x}", sha.finalize()), size))
}

/// A torn or misplaced reference must never turn two divergent saves into a one-sided edit.
#[derive(Serialize, Deserialize)]
struct Journal<T> {
    #[serde(flatten)]
    state: T,
    checksum: String,
}

/// The live launch owns the directory locks even while the game is running. Cloning
/// or checkpointing a plan only keeps its identity, so stale plans cannot retain a lock.
#[derive(Default, Debug)]
pub struct Session {
    pub(super) key: OnceLock<String>,
    pub(super) held: Mutex<Option<Vault>>,
}

impl Session {
    pub fn verified(&self) -> bool {
        self.key.get().is_some()
    }

    /// Reacquire the session's original folder locks after restarting the app.
    /// Never derive a path from an unchecked running.json entry.
    pub(crate) fn resume(&self, paths: &DataPaths, runner: &str, app: &str) -> Result<()> {
        let Some(key) = self.key.get() else { return Ok(()) };
        let prefix = format!("{}.", fingerprint(&(runner, app))?);
        let scope_id = key.strip_prefix(&prefix).context(super::Blocked)?;
        ensure!(scope_id.len() == 64 && scope_id.bytes().all(|c| c.is_ascii_hexdigit()), super::Blocked);
        let dir = paths.root.join(DIR).join(key);
        ensure!(plain(&dir)?.is_dir(), super::Blocked);
        let mut vault = Vault { dir: dir.canonicalize()?, _locks: vec![] };
        let scope = vault.state()?.scope.context(super::Blocked)?;
        vault._locks = scope.acquire(paths, Some(key))?;
        *self.held.lock().map_err(|_| super::Blocked)? = Some(vault);
        Ok(())
    }

    pub(crate) fn checked(&self) -> bool {
        self.held.lock().is_ok_and(|held| held.is_some())
    }

    pub(crate) fn release(&self) {
        self.held.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

impl Clone for Session {
    fn clone(&self) -> Self {
        Self { key: self.key.clone(), ..Self::default() }
    }
}

impl PartialEq for Session {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for Session {}

impl Serialize for Session {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.key.get().serialize(s)
    }
}

impl<'de> Deserialize<'de> for Session {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self { key: Option::<String>::deserialize(d)?.map(OnceLock::from).unwrap_or_default(), ..Self::default() })
    }
}

/// Store adapters only receive handles to private copies, never a live save directory.
#[derive(Debug)]
pub struct Vault {
    dir: PathBuf,
    _locks: Vec<SaveLock>,
}

impl Vault {
    pub(super) fn open(paths: &DataPaths, key: &str, scope: &LocalScope) -> Result<Self> {
        let locks = scope.acquire(paths, Some(key))?;
        let dir = paths.root.join(DIR).join(key);
        private_dir(&dir)?;
        let vault = Self { dir: dir.canonicalize()?, _locks: locks };
        // An unclean process exit can leave unpublished chunks behind. The folder
        // locks ensure no other transfer is using them.
        for entry in fs::read_dir(&vault.dir)?.flatten() {
            if entry.file_name().to_string_lossy().starts_with(".stage-") {
                let _ = fs::remove_file(entry.path());
            }
        }
        // Give a first, cancelled comparison the same safe pruning point as any
        // later operation. Never initialise over an existing or damaged index.
        if fs::read_dir(&vault.dir)?.next().is_none() && !vault.dir.with_added_extension("installing").try_exists()? {
            vault.save(&State { scope: Some(scope.clone()), ..Default::default() }).context(super::backup_problem())?;
        }
        Ok(vault)
    }

    fn check_dir(&self) -> Result<()> {
        ensure!(plain(&self.dir)?.is_dir() && self.dir.canonicalize()? == self.dir, "Save backup folder changed");
        Ok(())
    }

    fn checksum(&self, state: &State) -> Result<String> {
        fingerprint(&(self.dir.file_name(), state))
    }

    fn read(&self, path: &Path) -> Result<State> {
        ensure!(plain(path)?.is_file(), "Invalid save journal");
        let journal: Journal<State> = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(journal.checksum == self.checksum(&journal.state)?, "Damaged cloud save journal");
        Ok(journal.state)
    }

    pub(super) fn state(&self) -> Result<State> {
        self.check_dir()?;
        // Only open() may initialise a genuinely new, empty vault. Missing
        // indices beside existing blobs cannot be treated as a first sync.
        self.read(&self.dir.join("state.json"))
    }

    /// A second index keeps the original file names recoverable if the journal is lost.
    /// It can never authorize an automatic write or stand in for a fresh cloud reading.
    pub(super) fn recover(&self) -> Result<State> {
        self.check_dir()?;
        let mut state = self.read(&self.dir.join("recovery.json"))?;
        state.pending = true;
        if let Some(base) = &mut state.confirmed {
            base.revision.clear();
        }
        Ok(state)
    }

    pub(super) fn save(&self, state: &State) -> Result<()> {
        self.check_dir()?;
        let journal = Journal { state, checksum: self.checksum(state)? };
        let bytes = serde_json::to_vec(&journal)?;
        // Publish the cross-game guard before arming the journal. A leftover
        // marker is harmless once the journal says the installation is complete.
        let marker = self.dir.with_added_extension("installing");
        if state.install.is_some() {
            temps::write_atomic(&marker, &[], Some(0o600))?;
            sync_parent(&marker)?;
        }
        let recovery = self.dir.join("recovery.json");
        temps::write_atomic(&recovery, &bytes, Some(0o600))?;
        ensure!(fs::read(&recovery)? == bytes, "Could not verify save index");
        temps::write_atomic(&self.dir.join("state.json"), &bytes, Some(0o600))?;
        #[cfg(unix)]
        File::open(&self.dir)?.sync_all()?;
        if state.install.is_none() {
            let _ = fs::remove_file(marker);
        }
        Ok(())
    }

    /// Keep unpublished objects on the same private drive as the protected copies.
    pub fn stage(&self) -> Result<NamedTempFile> {
        self.check_dir()?;
        Ok(tempfile::Builder::new().prefix(".stage-").tempfile_in(&self.dir)?)
    }

    /// Copies bytes from a PC file or a validated store response. Timestamps only inform the player and the game.
    pub fn put(&self, input: impl Read, modified: Option<i64>) -> Result<Item> {
        let mut temp = self.stage()?;
        let (digest, size) = hash(input, &mut temp)?;
        temp.as_file().sync_all()?;
        let item = Item { digest, size, modified };
        let path = self.dir.join(&item.digest);
        if !path.try_exists()? {
            temp.persist_noclobber(path)?;
        } else if self.verify(&item).is_err() {
            // A fresh copy of the same content can repair a damaged blob, never a link or directory.
            ensure!(plain(&path)?.is_file(), "Unsafe save copy");
            temp.persist(path)?;
        }
        self.verify(&item)?;
        Ok(item)
    }

    pub fn open_copy(&self, item: &Item) -> Result<File> {
        self.check_dir()?;
        ensure!(item.digest.len() == 64 && item.digest.bytes().all(|b| b.is_ascii_hexdigit()), "Invalid save digest");
        let path = self.dir.join(&item.digest);
        ensure!(plain(&path)?.is_file(), "Missing save copy");
        Ok(File::open(path)?)
    }

    /// Verify the exact bytes written to a temporary file or compressed upload.
    pub fn copy_checked(&self, item: &Item, output: impl Write) -> Result<()> {
        let (digest, size) = hash(self.open_copy(item)?, output)?;
        ensure!(digest == item.digest && size == item.size, "Damaged save copy");
        Ok(())
    }

    fn verify(&self, item: &Item) -> Result<()> {
        self.copy_checked(item, io::sink())
    }

    pub(super) fn verify_all(&self, files: &Files) -> Result<()> {
        for item in files.values() {
            self.verify(item)?;
        }
        Ok(())
    }

    /// Prune only after the new journal is durable. An interrupted sync must leave both sides available.
    pub(super) fn prune(&self, state: &State) {
        if self.check_dir().is_err() || !plain(&self.dir.join("state.json")).is_ok_and(|m| m.is_file()) {
            return;
        }
        // An error between index writes must not discard data needed for recovery.
        let Ok(recovery) = self.read(&self.dir.join("recovery.json")) else { return };
        let mut keep = HashSet::new();
        for files in state.copies().chain(recovery.copies()) {
            keep.extend(files.values().map(|item| item.digest.as_str()));
        }
        if let Ok(entries) = fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit()) && !keep.contains(&*name) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
}

#[cfg(all(test, unix))]
#[test]
fn a_descriptor_inherited_during_spawn_cannot_keep_a_finished_operation_busy() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let acquire = || game_lock(&paths, "gog", "42");
    let operation = acquire().unwrap();
    // A fork on another thread can retain the open file description until exec.
    let inherited = operation.0.try_clone().unwrap();
    assert!(acquire().is_err());
    drop(operation);
    let next = acquire().unwrap();
    drop(inherited);
    assert!(acquire().is_err());
    drop(next);
    assert!(acquire().is_ok());
}
