//! Where extensions come from: the lists (Heronite's own, then the ones the
//! user added), their updates and revocations, a package to inspect before
//! installing, installing what the user approved, and removing.
//!
//! The app's own list is `HERONITE_GENERAL_EXTENSIONS_INDEX` when set (an
//! `https` address or the path of an `index.json`), else, in a debug build,
//! `mirror/extensions/index.json` of a clone of heronite-addons (or
//! heronite-addons-official) next to this repository when it is there, else
//! [`HERONITE_GENERAL_EXTENSIONS_LIST`]. The lists the user added are kept in
//! `extensions/general/.lists.json` (with the installed extensions, so a
//! backup keeps them). A list is read from the network only by
//! [`ExtensionsService::fetch_lists`] (when the dialog opens, soon after
//! startup, then every 12 hours); startup reads its offline copy.

#[cfg(debug_assertions)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_ext::index::{self, IndexEntry};
use heronite_ext::lists::{self, Available, InstalledVersion, ListCopy};
use heronite_ext::manifest::Manifest;
use heronite_ext::package::{self, ExtPackage};
use heronite_ext::permissions::{PermissionDiff, PermissionItem};
use heronite_ext::store::{InstallOrigin, InstallRecord};
use heronite_ext::{ExtManager, RiskLevel, UreqListFetcher};
use heronite_package::lists::{delete_cached_body, read_cached_body, ListLocation};
use heronite_package::revocation::RevokedEntry;
use serde_json::{json, Value};

use super::revocations::merge_revoked;
use super::{disabled_error, lifecycle, ExtensionsEvent, ExtensionsService, HERONITE_GENERAL_EXTENSIONS_LIST};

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

/// The app's own list (see the module): `env` wins, then the clone of
/// heronite-addons next to this repository (`checkout`, debug builds only).
fn own_list(env: Option<String>, checkout: Option<PathBuf>) -> ListLocation {
    match (env, checkout) {
        (Some(text), _) => match ListLocation::of(&text) {
            // A relative path is taken from where the app was started.
            ListLocation::File(path) => ListLocation::File(std::path::absolute(&path).unwrap_or(path)),
            address => address,
        },
        (None, Some(index)) => ListLocation::File(index),
        (None, None) => ListLocation::Address(HERONITE_GENERAL_EXTENSIONS_LIST.to_owned()),
    }
}

/// The folders next to this repository that may hold a clone of the add-ons.
#[cfg(debug_assertions)]
const ADDONS_CHECKOUTS: [&str; 2] = ["heronite-addons", "heronite-addons-official"];

/// `mirror/extensions/index.json` of the add-ons' clone next to the folder of
/// the repository this build was made from, when it is there (never in a
/// release build). Built from the crate's absolute folder, never
/// canonicalized: on Windows that gives a `\\?\C:\…` path, shown in the
/// gallery and recorded in `install.json`.
#[cfg(debug_assertions)]
fn checkout_index() -> Option<PathBuf> {
    let beside = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?.parent()?;
    ADDONS_CHECKOUTS.iter().map(|name| beside.join(name).join("mirror").join("extensions").join("index.json")).find(|p| p.is_file())
}

#[cfg(not(debug_assertions))]
fn checkout_index() -> Option<PathBuf> {
    None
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
            own: own_list(crate::env::value("HERONITE_GENERAL_EXTENSIONS_INDEX"), checkout_index()),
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
    /// The file, folder or list it was read from (written in its install record).
    pub from: String,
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

fn inspected(manager: &ExtManager, pkg: ExtPackage, origin: InstallOrigin, from: String) -> Inspected {
    let m = &pkg.manifest;
    let (risk_level, permissions_summary) = super::describe(m);
    let replaces = manager.store().read_record(&m.id).map(|r| r.version);
    let kept = manager.store().read_kept(&m.id);
    let diff = manager.store().update_diff(m).or_else(|| kept.as_ref().map(|k| PermissionDiff::from_kept(&k.author, &k.hosts, m)));
    Inspected { risk_level, permissions_summary, replaces, diff, has_kept_settings: kept.is_some(), origin, from, package: Arc::new(pkg) }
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
                InstallOrigin::Local(key) => Some(key.clone()),
                InstallOrigin::File => None,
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

/// What an install of an entry of the list `key` records it came from, and its origin:
/// a list on this computer is [`InstallOrigin::Local`], the app's own address
/// [`InstallOrigin::Heronite`], any other address a list the user added.
fn origin_of_list(location: &ListLocation, own_key: &str) -> (InstallOrigin, String) {
    let key = location.key();
    match location {
        ListLocation::File(_) => (InstallOrigin::Local(key.clone()), key),
        ListLocation::Address(_) if key == own_key => (InstallOrigin::Heronite, HERONITE_GENERAL_EXTENSIONS_LIST.to_owned()),
        ListLocation::Address(_) => (InstallOrigin::List(key.clone()), key),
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

    /// Reads every list from the network (each keeps its offline copy; one
    /// that cannot be read keeps what was known of it), finds updates, and
    /// stops the installed extensions a list revoked
    /// ([`Self::apply_revocations`]).
    pub fn fetch_lists(&mut self, cx: &mut Context<Self>) {
        let Some(manager) = self.manager.clone() else { return };
        if self.lists.reading {
            return;
        }
        self.lists.reading = true;
        cx.notify();
        let (locations, own_key, cache) = (self.lists.locations(), self.lists.own_key(), self.data_paths.general_extensions_cache_dir());
        let before = self.revoked.clone();
        cx.spawn(async move |this, cx| {
            let (copies, revoked, available) = cx
                .background_spawn(async move {
                    let fetcher = UreqListFetcher::default();
                    let copies: Vec<ListCopy> = locations.iter().map(|loc| lists::read_list(&fetcher, &cache, loc)).collect();
                    let revoked = merge_revoked(&before, &copies);
                    let installed = installed_versions(&manager, &own_key, &[]);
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
                s.apply_revocations(cx);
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
            Ok(inspected(&manager, pkg, InstallOrigin::File, path.display().to_string()))
        })
    }

    /// Downloads the entry `id` of the list `key` (every file checked against
    /// the list) and describes it for the install prompt.
    pub fn download_entry(&mut self, key: &str, id: &str, cx: &mut Context<Self>) -> Task<Result<Inspected, String>> {
        let Some(manager) = self.manager.clone() else { return Task::ready(Err(disabled_error())) };
        let Some((location, entry)) = self.lists.entry(key, id) else { return Task::ready(Err(format!("{id} is not in the list {key}"))) };
        let (origin, from) = origin_of_list(&location, &self.lists.own_key());
        cx.background_spawn(async move {
            let pkg = lists::download(&UreqListFetcher::default(), &location, &entry).map_err(|e| e.to_string())?;
            Ok(inspected(&manager, pkg, origin, from))
        })
    }

    /// Installs what the user approved (replacing the installed version),
    /// carrying over the settings of an earlier install only when
    /// `keep_settings`, then starts it when it is enabled. Without
    /// `keep_settings` everything the earlier install kept goes: its data
    /// folder (settings, grants, storage, cookies), its secrets and its
    /// undo journal, whoever made the new version.
    ///
    /// The installed version is replaced in one step: when the install
    /// fails it stays registered as it was.
    pub fn install_approved(
        &mut self,
        approved: Inspected,
        keep_settings: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<InstallRecord, String>> {
        let Some(manager) = self.manager.clone() else { return Task::ready(Err(disabled_error())) };
        let Inspected { package: pkg, origin, from, .. } = approved;
        let revoked = self.revoked.clone();
        let (library_seen, startup_sent) = (self.library_seen, self.startup_sent);
        let id = pkg.manifest.id.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    let m = &pkg.manifest;
                    // Read before the swap: what the installed version keeps in
                    // the keyring and the cookie jar is named by its manifest.
                    let old = package::read_installed(&manager.store().packages_dir().join(&m.id)).ok();
                    let out = manager.store().install(&pkg, &from, origin, &revoked).map_err(|e| e.to_string())?;
                    manager.unregister(&m.id);
                    manager.store().delete_kept(&m.id);
                    if !keep_settings {
                        let manifests: Vec<&Manifest> = old.iter().map(|p| &p.manifest).chain([m]).collect();
                        wipe_private(&manager, &m.id, &manifests)?;
                    }
                    if out.installed.record.enabled {
                        manager.register_installed(&out.installed).map_err(|e| e.to_string())?;
                        // An update may ask for less: grants it no longer may use go.
                        if let Some(grants) = manager.grants(&m.id) {
                            grants.retain_allowed(m).map_err(|e| e.to_string())?;
                        }
                        lifecycle::catch_up(&manager, m, library_seen, startup_sent);
                    }
                    Ok(out.installed.record)
                })
                .await;
            this.update(cx, |s, cx| {
                match &outcome {
                    Ok(r) => {
                        // What the replaced version showed goes with it.
                        s.forget_ext(&id, cx);
                        cx.emit(ExtensionsEvent::Notice(format!("{id} {} installed", r.version)));
                    }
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
        cx.spawn(async move |this, cx| {
            let removed = cx
                .background_spawn({
                    let id = id.clone();
                    async move {
                        // Read first: even a folder that does not load names its secrets.
                        let old = package::read_installed(&manager.store().packages_dir().join(&id)).ok();
                        // Its process ends before its data goes.
                        manager.unregister(&id);
                        if !keep_settings {
                            let manifests: Vec<&Manifest> = old.iter().map(|p| &p.manifest).collect();
                            wipe_private(&manager, &id, &manifests)?;
                        }
                        manager.store().remove(&id, keep_settings).map_err(|e| e.to_string())
                    }
                })
                .await;
            this.update(cx, |s, cx| s.refresh_installed(cx)).ok();
            removed
        })
    }
}

/// Deletes everything `id` keeps outside its package folder: its data folder
/// (settings, grants, storage, caches), its secrets in the keyring, its
/// sealed login cookies, its undo journal and what is kept of an earlier
/// removal. `manifests` are the versions that may have written secrets and
/// logins (the installed one and the new one): read from the folder as it
/// is, so a damaged, changed or revoked extension is wiped as well. Blocking.
fn wipe_private(manager: &ExtManager, id: &str, manifests: &[&Manifest]) -> Result<(), String> {
    // A registered one's grants are in memory too.
    if let Some(grants) = manager.grants(id) {
        let _ = grants.revoke_all();
    }
    // The secrets every version given here declares (the old one's and the
    // new one's on an update): the keyring cannot be listed.
    let data_dir = manager.store().data_dir(id).map_err(|e| e.to_string())?;
    let settings = manager.settings(id).unwrap_or_else(|| Arc::new(heronite_ext::ExtSettingsStore::open_os(id, &data_dir)));
    for m in manifests {
        if let Err(e) = settings.delete_all_secrets(&m.settings) {
            log::warn!("extension {id}: its secrets could not be deleted: {e}");
        }
    }
    // Then the rest: the secrets it wrote itself, its cookie jars, its data
    // folder, undo journal and kept record, without its package having to load.
    manager.forget_private(id).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use heronite_ext::store::InstallOrigin;
    use heronite_package::lists::ListLocation;

    use super::{origin_of_list, own_list, HERONITE_GENERAL_EXTENSIONS_LIST};

    #[test]
    fn the_environment_names_the_list_before_a_checkout_does() {
        let checkout = Some(PathBuf::from("/code/heronite-addons/mirror/extensions/index.json"));
        assert_eq!(
            own_list(Some("https://example.org/index.json".into()), checkout.clone()),
            ListLocation::Address("https://example.org/index.json".into())
        );
        assert_eq!(own_list(None, checkout), ListLocation::File(PathBuf::from("/code/heronite-addons/mirror/extensions/index.json")));
        assert_eq!(own_list(None, None), ListLocation::Address(HERONITE_GENERAL_EXTENSIONS_LIST.into()));
    }

    #[test]
    fn a_list_on_this_computer_is_a_local_origin_even_as_the_apps_own() {
        let own = ListLocation::File(PathBuf::from("/x/index.json"));
        let (origin, from) = origin_of_list(&own, &own.key());
        assert_eq!(origin, InstallOrigin::Local("/x/index.json".into()));
        assert_eq!(from, "/x/index.json");
    }

    #[test]
    fn an_address_is_heronite_only_when_it_is_the_apps_own() {
        let own = ListLocation::Address(HERONITE_GENERAL_EXTENSIONS_LIST.into());
        assert_eq!(origin_of_list(&own, &own.key()).0, InstallOrigin::Heronite);
        let other = ListLocation::Address("https://example.org/index.json".into());
        assert_eq!(origin_of_list(&other, &own.key()), (InstallOrigin::List(other.key()), other.key()));
    }
}
