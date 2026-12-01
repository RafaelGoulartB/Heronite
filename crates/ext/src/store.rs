//! Installed general extensions, under the data folder `<root>`:
//!
//! - `<root>/extensions/general/<id>/`: the package's files as checked,
//!   and `install.json` ([`InstallRecord`]), written together and swapped
//!   in whole ([`heronite_package::store`]), so a crash leaves the old or
//!   the new version;
//! - `<root>/extensions/general/.kept/<id>.json` ([`Kept`]): who made an
//!   extension removed with its settings kept, and where it connected, so
//!   a later install by someone else (or to other hosts) is shown as such
//!   before those settings reach it;
//! - `<root>/extensions/data/<id>/`: what the extension keeps (settings,
//!   storage, grants, caches), never replaced by an update.
//!
//! Nothing revoked is installed or loaded ([`check_revoked`]), and an
//! installed folder whose files are not the ones installed (their digest
//! differs) does not load.

use std::path::{Path, PathBuf};

use heronite_data::temps::write_atomic;
use heronite_package::id::{content_digest, valid_id};
use heronite_package::revocation::{revoked, RevokedEntry};
use heronite_package::store as folders;
use serde::{Deserialize, Serialize};

use crate::manifest::Manifest;
use crate::package::{self, ExtPackage, RECORD};
use crate::permissions::{permissions_digest, PermissionDiff};
use crate::ExtError;

/// Under the data folder: installed packages.
pub const PACKAGES_DIR: &str = "extensions/general";
/// Under the data folder: what each extension keeps.
pub const DATA_DIR: &str = "extensions/data";
const KEPT_DIR: &str = ".kept";

/// Where an installed extension came from.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "kind", content = "at")]
pub enum InstallOrigin {
    /// A file or folder the user chose.
    #[default]
    File,
    /// Heronite's own list.
    Heronite,
    /// A list the user added (its address).
    List(String),
    /// A list on this computer (its path).
    Local(String),
}

/// `install.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallRecord {
    /// ISO 8601, UTC.
    pub installed_at: String,
    /// The file, folder or address it was installed from.
    pub from: String,
    pub origin: InstallOrigin,
    /// [`ExtPackage::sha256`].
    pub sha256: String,
    /// [`ExtPackage::content_sha256`]: what the folder is checked against.
    pub content_sha256: String,
    pub version: String,
    pub author: String,
    /// [`permissions_digest`] of what the user approved.
    pub permissions_digest: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub failures_in_a_row: u32,
    /// Why it was stopped (the circuit breaker, a revocation), until the
    /// user enables it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_reason: Option<String>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

fn yes() -> bool {
    true
}

/// What is kept of an extension removed with its settings
/// (`.kept/<id>.json`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    pub author: String,
    /// `[permissions.network] hosts`, as the manifest wrote them.
    pub hosts: Vec<String>,
    pub permissions_digest: String,
    pub version: String,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// An installed extension, read back.
#[derive(Debug, Clone)]
pub struct Installed {
    pub id: String,
    pub dir: PathBuf,
    pub package: ExtPackage,
    pub record: InstallRecord,
}

/// What [`ExtStore::install`] did.
#[derive(Debug, Clone)]
pub struct InstallOutcome {
    pub installed: Installed,
    /// The version it replaced, if any.
    pub replaced: Option<String>,
    /// What was kept of an earlier removal: the caller asks the user before
    /// settings and secrets reach a new author (see [`Kept`]).
    pub kept: Option<Kept>,
}

/// Whether a list revoked `m`'s version.
pub fn check_revoked(list: &[RevokedEntry], m: &Manifest) -> Result<(), ExtError> {
    let version = m.version.to_string();
    match revoked(list, &m.id, &version) {
        Some(r) => Err(ExtError::Revoked { id: m.id.clone(), version, reason: heronite_package::id::one_line(&r.reason) }),
        None => Ok(()),
    }
}

fn store_err(e: impl std::fmt::Display) -> ExtError {
    ExtError::Store(e.to_string())
}

fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// The installed general extensions under one data folder.
#[derive(Debug, Clone)]
pub struct ExtStore {
    root: PathBuf,
}

impl ExtStore {
    /// `root`: the data folder (`DataPaths`' root).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn packages_dir(&self) -> PathBuf {
        self.root.join(PACKAGES_DIR)
    }

    fn package_dir(&self, id: &str) -> Result<PathBuf, ExtError> {
        if !valid_id(id) {
            return Err(ExtError::NotInstalled(crate::manifest::shown(id)));
        }
        Ok(self.packages_dir().join(id))
    }

    /// `<root>/extensions/data/<id>/` (not created).
    pub fn data_dir(&self, id: &str) -> Result<PathBuf, ExtError> {
        if !valid_id(id) {
            return Err(ExtError::NotInstalled(crate::manifest::shown(id)));
        }
        Ok(self.root.join(DATA_DIR).join(id))
    }

    /// [`Self::data_dir`], created (readable only by the user).
    pub fn ensure_data_dir(&self, id: &str) -> Result<PathBuf, ExtError> {
        let dir = self.data_dir(id)?;
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        Ok(dir)
    }

    /// Puts back what an interrupted install left (call once at startup).
    pub fn recover(&self) {
        folders::recover(&self.packages_dir());
    }

    fn kept_file(&self, id: &str) -> Option<PathBuf> {
        valid_id(id).then(|| self.packages_dir().join(KEPT_DIR).join(format!("{id}.json")))
    }

    pub fn read_kept(&self, id: &str) -> Option<Kept> {
        serde_json::from_str(&std::fs::read_to_string(self.kept_file(id)?).ok()?).ok()
    }

    pub fn delete_kept(&self, id: &str) {
        if let Some(file) = self.kept_file(id) {
            let _ = std::fs::remove_file(file);
        }
    }

    fn write_kept(&self, id: &str, kept: &Kept) -> Result<(), ExtError> {
        let Some(file) = self.kept_file(id) else { return Ok(()) };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(kept).map_err(store_err)?;
        write_atomic(&file, text.as_bytes(), None)?;
        Ok(())
    }

    /// The record of installed extension `id`.
    pub fn read_record(&self, id: &str) -> Option<InstallRecord> {
        let text = std::fs::read_to_string(self.package_dir(id).ok()?.join(RECORD)).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn write_record(&self, id: &str, record: &InstallRecord) -> Result<(), ExtError> {
        let dir = self.package_dir(id)?;
        if !dir.is_dir() {
            return Err(ExtError::NotInstalled(id.to_owned()));
        }
        let text = serde_json::to_string_pretty(record).map_err(store_err)?;
        write_atomic(&dir.join(RECORD), text.as_bytes(), None)?;
        Ok(())
    }

    /// Changes installed extension `id`'s record.
    pub fn update_record(&self, id: &str, f: impl FnOnce(&mut InstallRecord)) -> Result<InstallRecord, ExtError> {
        let mut record = self.read_record(id).ok_or_else(|| ExtError::NotInstalled(id.to_owned()))?;
        f(&mut record);
        self.write_record(id, &record)?;
        Ok(record)
    }

    /// Turns it on or off (on again clears what stopped it).
    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<InstallRecord, ExtError> {
        self.update_record(id, |r| {
            r.enabled = enabled;
            if enabled {
                r.failures_in_a_row = 0;
                r.stopped_reason = None;
            }
        })
    }

    /// Notes a failure; at `max_failures` in a row it is stopped with
    /// `reason`.
    pub fn record_failure(&self, id: &str, reason: &str, max_failures: u32) -> Result<InstallRecord, ExtError> {
        let reason = heronite_package::net::scrub(&heronite_package::id::one_line(reason));
        self.update_record(id, |r| {
            r.failures_in_a_row = r.failures_in_a_row.saturating_add(1);
            if r.failures_in_a_row >= max_failures {
                r.stopped_reason = Some(reason);
            }
        })
    }

    /// Marks `id` stopped with `reason` (the circuit breaker's end): it is not
    /// loaded again until the user enables it ([`Self::set_enabled`]).
    pub fn record_stopped(&self, id: &str, reason: &str) -> Result<(), ExtError> {
        let reason = heronite_package::net::scrub(&heronite_package::id::one_line(reason));
        self.update_record(id, |r| {
            if r.stopped_reason.is_none() {
                r.stopped_reason = Some(reason);
            }
        })
        .map(|_| ())
    }

    /// The manifest of installed `id`, read leniently (`None` when it is not
    /// there or cannot be read: nothing is checked against the record), for
    /// cleaning up after an extension that no longer loads.
    pub fn read_installed_manifest(&self, id: &str) -> Option<Manifest> {
        package::read_installed(&self.package_dir(id).ok()?).ok().map(|p| p.manifest)
    }

    /// A run went well: the count of failures in a row starts again.
    pub fn record_success(&self, id: &str) -> Result<(), ExtError> {
        if self.read_record(id).is_some_and(|r| r.failures_in_a_row == 0) {
            return Ok(());
        }
        self.update_record(id, |r| r.failures_in_a_row = 0).map(|_| ())
    }

    /// What updating installed `id` to `new` changes in its permissions
    /// (`None` when it is not installed: see [`Self::read_kept`]).
    pub fn update_diff(&self, new: &Manifest) -> Option<PermissionDiff> {
        let installed = package::read_installed(&self.package_dir(&new.id).ok()?).ok()?;
        Some(PermissionDiff::between(&installed.manifest, new))
    }

    /// Installs `pkg` (replacing the version installed, keeping whether it
    /// was enabled), recording where it came from. A version a list in
    /// `revoked` revokes, or one for another system, is refused.
    pub fn install(
        &self,
        pkg: &ExtPackage,
        from: &str,
        origin: InstallOrigin,
        revoked: &[RevokedEntry],
    ) -> Result<InstallOutcome, ExtError> {
        let m = &pkg.manifest;
        check_revoked(revoked, m)?;
        if !m.supports_current_os() {
            return Err(ExtError::Package(format!("{} does not run on this system", m.name)));
        }
        let previous = self.read_record(&m.id);
        let record = InstallRecord {
            installed_at: now_iso(),
            from: from.to_owned(),
            origin,
            sha256: pkg.sha256.clone(),
            content_sha256: pkg.content_sha256.clone(),
            version: m.version.to_string(),
            author: m.author.clone(),
            permissions_digest: permissions_digest(m),
            enabled: previous.as_ref().is_none_or(|r| r.enabled),
            failures_in_a_row: 0,
            stopped_reason: None,
            extra: Default::default(),
        };
        let mut files = pkg.files();
        files.push((RECORD.to_owned(), serde_json::to_vec_pretty(&record).map_err(store_err)?));
        let dir = folders::atomic_install(&self.packages_dir(), &m.id, &files).map_err(store_err)?;
        let kept = self.read_kept(&m.id);
        Ok(InstallOutcome {
            installed: Installed { id: m.id.clone(), dir, package: pkg.clone(), record },
            replaced: previous.map(|r| r.version),
            kept,
        })
    }

    /// Removes `id`. With `keep_settings`, its data folder stays and what is
    /// needed to tell a later install apart is kept (`.kept/<id>.json`);
    /// without, its data folder goes too. Secrets in the keyring are the
    /// caller's to delete (their keys: `SettingsSchema::secret_keys`).
    pub fn remove(&self, id: &str, keep_settings: bool) -> Result<bool, ExtError> {
        let dir = self.package_dir(id)?;
        if !dir.is_dir() {
            return Ok(false);
        }
        if keep_settings {
            let installed = package::read_installed(&dir).ok();
            let record = self.read_record(id).unwrap_or_default();
            let kept = Kept {
                author: installed.as_ref().map_or(record.author.clone(), |p| p.manifest.author.clone()),
                hosts: installed
                    .as_ref()
                    .map(|p| p.manifest.permissions.network.hosts.iter().map(|h| h.text()).collect())
                    .unwrap_or_default(),
                permissions_digest: installed.as_ref().map_or(record.permissions_digest.clone(), |p| permissions_digest(&p.manifest)),
                version: record.version.clone(),
                extra: Default::default(),
            };
            self.write_kept(id, &kept)?;
        } else {
            self.delete_kept(id);
            let data = self.data_dir(id)?;
            if data.exists() {
                std::fs::remove_dir_all(&data)?;
            }
        }
        folders::delete(&self.packages_dir(), id).map_err(store_err)
    }

    /// Reads installed `id`: its files checked against the record (a folder
    /// changed since it was installed does not load), and refused when a
    /// list revokes its version.
    pub fn load(&self, id: &str, revoked: &[RevokedEntry]) -> Result<Installed, ExtError> {
        let dir = self.package_dir(id)?;
        if !dir.is_dir() {
            return Err(ExtError::NotInstalled(id.to_owned()));
        }
        let record = self.read_record(id).ok_or_else(|| ExtError::Store(format!("{id}: {RECORD} is missing or cannot be read")))?;
        let package = package::read_installed(&dir)?;
        if package.manifest.id != id {
            return Err(ExtError::Store(format!("the folder {id} holds extension {}", package.manifest.id)));
        }
        let digest = content_digest(&package.files());
        if !record.content_sha256.is_empty() && digest != record.content_sha256 {
            return Err(ExtError::Store(format!("{id}: its files changed since it was installed")));
        }
        check_revoked(revoked, &package.manifest)?;
        Ok(Installed { id: id.to_owned(), dir, package, record })
    }

    /// Every installed extension, by id: each read as [`Self::load`] does.
    pub fn list(&self, revoked: &[RevokedEntry]) -> Vec<(String, Result<Installed, ExtError>)> {
        folders::folders(&self.packages_dir()).into_iter().map(|(id, _)| (id.clone(), self.load(&id, revoked))).collect()
    }

    /// The data folder's root, for tests and the backup.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
