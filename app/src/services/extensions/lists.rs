//! Where extensions come from: the lists (Heronite's own, then the ones the
//! user added), their updates and revocations, a package to inspect before
//! installing, installing what the user approved, and removing.
//!
//! The app's own list is `HERONITE_GENERAL_EXTENSIONS_INDEX` when set (an
//! `https` address or the path of an `index.json`), else
//! [`HERONITE_GENERAL_EXTENSIONS_LIST`]. The lists the user added are kept in
//! `extensions/general/.lists.json` (with the installed extensions, so a
//! backup keeps them). A list is read from the network only by
//! [`ExtensionsService::fetch_lists`]; startup reads its offline copy.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_ext::index::{self, IndexEntry};
use heronite_ext::lists::{self, Available, InstalledVersion, ListCopy};
use heronite_ext::package::{self, ExtPackage};
use heronite_ext::permissions::{PermissionDiff, PermissionItem};
use heronite_ext::store::{InstallOrigin, InstallRecord};
use heronite_ext::{ExtManager, RiskLevel, UreqListFetcher};
use heronite_package::lists::{delete_cached_body, read_cached_body, ListLocation};
use heronite_package::revocation::RevokedEntry;
use serde_json::{json, Value};

use super::{disabled_error, ExtensionsEvent, ExtensionsService, HERONITE_GENERAL_EXTENSIONS_LIST};

const LISTS_FILE: &str = ".lists.json";

/// The lists in use and what they offer, as last read.
#[derive(Clone, Debug)]
pub struct ListsState {
    own: ListLocation,
    /// The lists the user added, by [`ListLocation::key`], in their order.
    extra: Vec<String>,
    /// Every list in use, the app's own first (after [`ExtensionsService::fetch_lists`]).
    pub copies: Vec<ListCopy>,
    /// Newer versions the lists offer of installed extensions.
    pub available: Vec<Available>,
    /// The lists are being read from the network.
    pub reading: bool,
    pub read_at: Option<SystemTime>,
}

fn lists_file(data: &DataPaths) -> PathBuf {
    data.general_extensions_dir().join(LISTS_FILE)
}

/// The app's own list (see the module).
fn own_list(env: Option<String>) -> ListLocation {
    match env {
        Some(text) => match ListLocation::of(&text) {
            ListLocation::File(path) => ListLocation::File(std::path::absolute(&path).unwrap_or(path)),
            address => address,
        },
        None => ListLocation::Address(HERONITE_GENERAL_EXTENSIONS_LIST.to_owned()),
    }
}

impl ListsState {
    pub(super) fn load(data: &DataPaths) -> Self {
        let extra = std::fs::read_to_string(lists_file(data))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.get("lists").and_then(Value::as_array).cloned())
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        Self {
            own: own_list(crate::env::value("HERONITE_GENERAL_EXTENSIONS_INDEX")),
            extra,
            copies: Vec::new(),
            available: Vec::new(),
            reading: false,
            read_at: None,
        }
    }

    /// Every list in use, the app's own first.
    pub fn locations(&self) -> Vec<ListLocation> {
        let own_key = self.own.key();
        std::iter::once(self.own.clone()).chain(self.extra.iter().filter(|k| **k != own_key).map(|k| ListLocation::of(k))).collect()
    }

    pub fn own_key(&self) -> String {
        self.own.key()
    }

    /// The lists the user added.
    pub fn extra(&self) -> &[String] {
        &self.extra
    }

    /// The list known by `key` and its entry `id`, as last read.
    pub fn entry(&self, key: &str, id: &str) -> Option<(ListLocation, IndexEntry)> {
        let copy = self.copies.iter().find(|c| c.key == key)?;
        Some((ListLocation::of(key), copy.index.as_ref()?.get(id)?.clone()))
    }

    /// Every list's revocations from their offline copies. Blocking.
    pub(super) fn cached_revocations(&self, data: &DataPaths) -> Vec<RevokedEntry> {
        let cache = data.general_extensions_cache_dir();
        self.locations()
            .iter()
            .filter_map(|loc| {
                let text = match loc {
                    ListLocation::Address(url) => read_cached_body(&cache, url)?.body,
                    ListLocation::File(path) => std::fs::read_to_string(path).ok()?,
                };
                index::parse(&text).ok()
            })
            .flat_map(|i| i.revoked)
            .collect()
    }
}

/// A package checked and described, waiting for the user's approval.
#[derive(Clone, Debug)]
pub struct Inspected {
    pub package: Arc<ExtPackage>,
    pub origin: InstallOrigin,
    pub risk_level: RiskLevel,
    pub permissions_summary: Vec<PermissionItem>,
    /// The version installed now, when this replaces it.
    pub replaces: Option<String>,
    /// What changes against the installed version, or against the settings
    /// kept from a removed one (its author and hosts).
    pub diff: Option<PermissionDiff>,
    /// Settings of an earlier install were kept and can be carried over.
    pub has_kept_settings: bool,
}

fn inspected(manager: &ExtManager, pkg: ExtPackage, origin: InstallOrigin) -> Inspected {
    let m = &pkg.manifest;
    let (risk_level, permissions_summary) = super::describe(m);
    let replaces = manager.store().read_record(&m.id).map(|r| r.version);
    let kept = manager.store().read_kept(&m.id);
    let diff = manager.store().update_diff(m).or_else(|| kept.as_ref().map(|k| PermissionDiff::from_kept(&k.author, &k.hosts, m)));
    Inspected { risk_level, permissions_summary, replaces, diff, has_kept_settings: kept.is_some(), origin, package: Arc::new(pkg) }
}

fn installed_versions(manager: &ExtManager, own_key: &str, revoked: &[RevokedEntry]) -> Vec<InstalledVersion> {
    manager
        .store()
        .list(revoked)
        .into_iter()
        .filter_map(|(id, loaded)| {
            let rec = loaded.ok()?.record;
            let list = match &rec.origin {
                InstallOrigin::List(key) => Some(key.clone()),
                InstallOrigin::Heronite => Some(own_key.to_owned()),
                InstallOrigin::File | InstallOrigin::Local(_) => None,
            };
            Some(InstalledVersion {
                id,
                version: semver::Version::parse(&rec.version).ok()?,
                list,
                permissions_digest: rec.permissions_digest,
            })
        })
        .collect()
}

/// What an install records it came from.
fn origin_text(origin: &InstallOrigin) -> String {
    match origin {
        InstallOrigin::File => "file".into(),
        InstallOrigin::Heronite => HERONITE_GENERAL_EXTENSIONS_LIST.into(),
        InstallOrigin::List(key) | InstallOrigin::Local(key) => key.clone(),
    }
}

impl ExtensionsService {
    pub fn lists(&self) -> &ListsState {
        &self.lists
    }

    /// Newer versions the lists offer, as last read.
    pub fn updates(&self) -> &[Available] {
        &self.lists.available
    }

    /// Reads every list from the network (each keeps its offline copy),
    /// finds updates, and stops the installed extensions a list revoked.
    pub fn fetch_lists(&mut self, cx: &mut Context<Self>) {
        let Some(manager) = self.manager.clone() else { return };
        self.lists.reading = true;
        cx.notify();
        let (locations, own_key, cache) = (self.lists.locations(), self.lists.own_key(), self.data_paths.general_extensions_cache_dir());
        cx.spawn(async move |this, cx| {
            let (copies, revoked, available) = cx
                .background_spawn(async move {
                    let fetcher = UreqListFetcher::default();
                    let copies: Vec<ListCopy> = locations.iter().map(|loc| lists::read_list(&fetcher, &cache, loc)).collect();
                    let revoked = lists::all_revoked(&copies);
                    let installed = installed_versions(&manager, &own_key, &[]);
                    let pairs: Vec<(String, String)> = installed.iter().map(|i| (i.id.clone(), i.version.to_string())).collect();
                    for (id, entry) in lists::revocations(&copies, &pairs) {
                        log::warn!("extension {id} was revoked: {}", entry.reason);
                        manager.unregister(&id);
                    }
                    let available = lists::updates(&copies, &installed);
                    (copies, revoked, available)
                })
                .await;
            this.update(cx, |s, cx| {
                s.lists.copies = copies;
                s.lists.available = available;
                s.lists.reading = false;
                s.lists.read_at = Some(SystemTime::now());
                s.revoked = Arc::new(revoked);
                s.refresh_installed(cx);
                cx.emit(ExtensionsEvent::Changed);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Adds the list at `text` (an `https` address or the path of an
    /// `index.json`), then reads the lists again.
    pub fn add_list(&mut self, text: &str, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let location = ListLocation::of(text);
        match &location {
            ListLocation::Address(url) if !heronite_package::id::https_url(url) => {
                return Task::ready(Err("A list must be an https address or an index.json on this computer.".into()));
            }
            ListLocation::File(path) if !path.is_absolute() => return Task::ready(Err("The path of a list must be absolute.".into())),
            _ => {}
        }
        let key = location.key();
        if key == self.lists.own_key() || self.lists.extra.contains(&key) {
            return Task::ready(Ok(()));
        }
        self.lists.extra.push(key);
        self.save_lists(cx)
    }

    /// Stops using the list `key` (the app's own stays) and forgets its offline copy.
    pub fn remove_list(&mut self, key: &str, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let before = self.lists.extra.len();
        self.lists.extra.retain(|k| k != key);
        if self.lists.extra.len() == before {
            return Task::ready(Ok(()));
        }
        self.lists.copies.retain(|c| c.key != key);
        if let ListLocation::Address(url) = ListLocation::of(key) {
            let cache = self.data_paths.general_extensions_cache_dir();
            cx.background_spawn(async move { delete_cached_body(&cache, &url) }).detach();
        }
        self.save_lists(cx)
    }

    fn save_lists(&mut self, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let (file, extra) = (lists_file(&self.data_paths), self.lists.extra.clone());
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_spawn(async move {
                    if let Some(dir) = file.parent() {
                        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                    }
                    let text = serde_json::to_string_pretty(&json!({ "lists": extra })).map_err(|e| e.to_string())?;
                    heronite_data::temps::write_atomic(&file, text.as_bytes(), None).map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |s, cx| s.fetch_lists(cx)).ok();
            saved
        })
    }

    /// Checks the package (a `.heronite-ext` zip or a folder) at `path` and
    /// describes it for the install prompt. Nothing is installed.
    pub fn inspect_file(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Task<Result<Inspected, String>> {
        let Some(manager) = self.manager.clone() else { return Task::ready(Err(disabled_error())) };
        cx.background_spawn(async move {
            let pkg = package::read(&path).map_err(|e| e.to_string())?;
            Ok(inspected(&manager, pkg, InstallOrigin::File))
        })
    }

    /// Downloads the entry `id` of the list `key` (every file checked against
    /// the list) and describes it for the install prompt.
    pub fn download_entry(&mut self, key: &str, id: &str, cx: &mut Context<Self>) -> Task<Result<Inspected, String>> {
        let Some(manager) = self.manager.clone() else { return Task::ready(Err(disabled_error())) };
        let Some((location, entry)) = self.lists.entry(key, id) else { return Task::ready(Err(format!("{id} is not in the list {key}"))) };
        let origin = if key == self.lists.own_key() { InstallOrigin::Heronite } else { InstallOrigin::List(key.to_owned()) };
        cx.background_spawn(async move {
            let pkg = lists::download(&UreqListFetcher::default(), &location, &entry).map_err(|e| e.to_string())?;
            Ok(inspected(&manager, pkg, origin))
        })
    }

    /// Installs `pkg` the user approved (replacing the installed version),
    /// carrying over the settings kept from an earlier install only when
    /// `keep_settings`, then starts it when it is enabled.
    pub fn install_approved(
        &mut self,
        pkg: Arc<ExtPackage>,
        origin: InstallOrigin,
        keep_settings: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<InstallRecord, String>> {
        let Some(manager) = self.manager.clone() else { return Task::ready(Err(disabled_error())) };
        let revoked = self.revoked.clone();
        let id = pkg.manifest.id.clone();
        self.forget_ext(&id, cx);
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    let m = &pkg.manifest;
                    manager.unregister(&m.id);
                    if !keep_settings && manager.store().read_record(&m.id).is_none() {
                        manager.store().delete_kept(&m.id);
                        if let Ok(dir) = manager.store().data_dir(&m.id) {
                            if dir.exists() {
                                std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
                            }
                        }
                    }
                    let out = manager.store().install(&pkg, &origin_text(&origin), origin.clone(), &revoked).map_err(|e| e.to_string())?;
                    manager.store().delete_kept(&m.id);
                    if out.installed.record.enabled {
                        manager.register_installed(&out.installed).map_err(|e| e.to_string())?;
                        // An update may ask for less: grants it no longer may use go.
                        if let Some(grants) = manager.grants(&m.id) {
                            grants.retain_allowed(m).map_err(|e| e.to_string())?;
                        }
                    }
                    Ok(out.installed.record)
                })
                .await;
            this.update(cx, |s, cx| {
                match &outcome {
                    Ok(r) => cx.emit(ExtensionsEvent::Notice(format!("{id} {} installed", r.version))),
                    Err(e) => cx.emit(ExtensionsEvent::Notice(format!("{id} could not be installed: {e}"))),
                }
                s.refresh_installed(cx);
                s.fetch_lists_if_read(cx);
            })
            .ok();
            outcome
        })
    }

    /// Reads the lists again (for their updates) when they were read before.
    fn fetch_lists_if_read(&mut self, cx: &mut Context<Self>) {
        if self.lists.read_at.is_some() {
            let own_key = self.lists.own_key();
            if let Some(manager) = self.manager.clone() {
                let copies = self.lists.copies.clone();
                let revoked = self.revoked.clone();
                cx.spawn(async move |this, cx| {
                    let available = cx
                        .background_spawn(async move { lists::updates(&copies, &installed_versions(&manager, &own_key, &revoked)) })
                        .await;
                    this.update(cx, |s, cx| {
                        s.lists.available = available;
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// Removes `id`. With `keep_settings` its settings, data and grants stay
    /// for a later install; without, they go with its secrets, its login
    /// sessions and its undo journal.
    pub fn remove(&mut self, id: &str, keep_settings: bool, cx: &mut Context<Self>) -> Task<Result<bool, String>> {
        let Some(manager) = self.manager.clone() else { return Task::ready(Err(disabled_error())) };
        let id = id.to_owned();
        self.forget_ext(&id, cx);
        let local = self.data_paths.general_extensions_local_dir();
        cx.spawn(async move |this, cx| {
            let removed = cx
                .background_spawn({
                    let id = id.clone();
                    async move {
                        if !keep_settings {
                            wipe_private(&manager, &id, &local);
                        }
                        manager.unregister(&id);
                        manager.store().remove(&id, keep_settings).map_err(|e| e.to_string())
                    }
                })
                .await;
            this.update(cx, |s, cx| s.refresh_installed(cx)).ok();
            removed
        })
    }
}

/// Deletes what `id` keeps outside its data folder: its secrets in the
/// keyring, its sealed login cookies, its grants and its undo journal.
fn wipe_private(manager: &ExtManager, id: &str, local: &Path) {
    let manifest = manager.store().load(id, &[]).ok().map(|i| i.package.manifest);
    // A disabled extension is not registered: its keyring entries are reached directly.
    let settings = manager.settings(id).or_else(|| {
        let dir = manager.store().data_dir(id).ok()?;
        Some(Arc::new(heronite_ext::ExtSettingsStore::open_os(id, &dir)))
    });
    if let (Some(settings), Some(m)) = (settings, &manifest) {
        if let Err(e) = settings.delete_all_secrets(&m.settings) {
            log::warn!("extension {id}: its secrets could not be deleted: {e}");
        }
    }
    if let Some(m) = &manifest {
        for login in &m.permissions.auth.web_login {
            if let Err(e) = manager.cookies().clear_session(id, &login.id) {
                log::warn!("extension {id}: its {} session could not be deleted: {e}", login.id);
            }
        }
    }
    if let Some(grants) = manager.grants(id) {
        let _ = grants.revoke_all();
    }
    if heronite_package::id::valid_id(id) {
        let journal = local.join(id);
        if journal.is_dir() {
            if let Err(e) = std::fs::remove_dir_all(&journal) {
                log::warn!("extension {id}: its undo journal could not be deleted: {e}");
            }
        }
    }
}
