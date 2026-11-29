//! The lists of themes the gallery shows: the app's own
//! ([`HERONITE_THEMES_LIST`]) and the ones the user added
//! (`desktopThemeLists` in `appearance.json`). Each is fetched over `https`,
//! checked strictly ([`crate::index`]) and its last good copy kept in
//! `store_cache/extensions/themes/` with when it was read, so the gallery
//! opens offline.
//!
//! A list may also be a file on this computer ([`ListLocation::File`]: a
//! debug build reads `mirror/themes/desktop/index.json` of a clone of
//! heronite-addons next to the repository). It is
//! read as strictly, without the network and without a kept copy, and its
//! entries' files come from beside it, never from their addresses: the
//! package by its file name under `packages/` (or next to the list), else
//! the theme's folder `<id>/` as a working copy; the previews from `<id>/`.
//! Nothing outside the list's folder is read, links that leave it included.
//!
//! Installing an entry downloads its package (public addresses only, up to
//! [`MAX_PACKAGE_REDIRECTS`] redirects, each `https`), checks its size and
//! SHA-256 against the list, reads it as any package is read and checks
//! that it is what the entry says ([`ThemeLists::prepare`]); the user then
//! confirms what [`PreparedTheme::info`] shows ([`ThemeLists::install_prepared`]).
//! Nothing updates by itself: [`updates`] only says which installed themes
//! their list offers in a newer version.
//!
//! Everything is blocking (network, files): call it from a worker thread.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use heronite_data::appearance::{DesktopThemePrefs, MAX_THEME_LISTS};
use heronite_data::paths::{AppPaths, DataPaths};
use heronite_metadata::http::{BodyTooLarge, Http, Response, APP_UA};
use heronite_package::id::{https_url, is_windows_reserved, one_line};
use heronite_package::lists as shared;
pub use heronite_package::lists::{host_of, is_local, IndexFile, ListLocation, Origin};

use crate::index::{self, IndexError, ThemeIndex, ThemeIndexEntry, MAX_INDEX_BYTES};
use crate::manifest::BaseScheme;
use crate::package::{self, ThemePackage};
use crate::store::{self, InstallOutcome, InstalledTheme, ThemeInfo};
use crate::ThemeError;

/// The app's own list: `themes/desktop/index.json` of heronite-addons,
/// Heronite's list of add-ons (an entry per theme, its package pinned in its
/// author's repository; `scripts/addons.py` there builds it).
pub const HERONITE_THEMES_LIST: &str = "https://raw.githubusercontent.com/RafaelGoulartB/heronite-addons/main/themes/desktop/index.json";

/// The longest a list or a file of an entry may take to come.
const TIMEOUT: Duration = Duration::from_secs(30);

/// The most redirects a package's or a preview's address may take (a
/// release asset's address answers with one to where it is stored).
pub const MAX_PACKAGE_REDIRECTS: usize = 4;

/// Why a list could not be read now, added or removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListError {
    /// The address is not `https` (or has a user and password).
    NotHttps,
    /// No answer (offline, DNS, timeout).
    Unreachable(String),
    /// The server answered with this status.
    Status(u16),
    /// Over [`MAX_INDEX_BYTES`].
    TooLarge,
    /// Not a list of themes this build reads.
    Invalid(IndexError),
    /// The list is in use already.
    AlreadyAdded,
    /// [`MAX_THEME_LISTS`] lists are in use.
    TooMany,
    /// Saving the settings failed.
    Io(String),
    /// A list on this computer cannot be read; the text says which and why.
    NoFile(String),
}

impl std::fmt::Display for ListError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotHttps => write!(f, "not an https address"),
            Self::Unreachable(m) => write!(f, "no answer: {m}"),
            Self::Status(s) => write!(f, "HTTP {s}"),
            Self::TooLarge => write!(f, "larger than {MAX_INDEX_BYTES} bytes"),
            Self::Invalid(e) => write!(f, "{e}"),
            Self::AlreadyAdded => write!(f, "already in use"),
            Self::TooMany => write!(f, "at most {MAX_THEME_LISTS} lists"),
            Self::Io(m) => write!(f, "{m}"),
            Self::NoFile(m) => write!(f, "cannot read {m}"),
        }
    }
}

impl std::error::Error for ListError {}

/// One list in use, as last read.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeListCopy {
    /// Its address, or its path ([`ListLocation::key`]).
    pub url: String,
    /// The app's own list (it cannot be removed).
    pub builtin: bool,
    /// The list, read now or the copy kept; `None` when there is none.
    pub index: Option<ThemeIndex>,
    /// When `index` was read.
    pub read_at: Option<SystemTime>,
    /// Why it could not be read now (`index`, if any, is the copy kept).
    pub error: Option<ListError>,
}

/// An installed theme its list offers in a newer version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeUpdate {
    pub id: String,
    pub installed: String,
    pub offered: semver::Version,
    /// The list that offers it (the one it was installed from).
    pub list: String,
}

/// A list's entry fetched and checked, waiting for the user to confirm what
/// [`Self::info`] shows.
#[derive(Debug, Clone)]
pub struct PreparedTheme {
    pub info: ThemeInfo,
    /// The list's address or path.
    pub list: String,
    /// Where the package came from (its address, or the file or folder
    /// beside a list on this computer), recorded when it is installed.
    pub from: String,
    /// What is installed: the files checked.
    pub package: ThemePackage,
}

/// The lists of themes: the app's own (`builtin`: [`HERONITE_THEMES_LIST`],
/// or what a debug build or a test reads instead, an address or a path)
/// and the user's, fetched with `http`.
#[derive(Clone)]
pub struct ThemeLists {
    pub builtin: String,
    pub http: Http,
}

impl Default for ThemeLists {
    fn default() -> Self {
        Self::new(HERONITE_THEMES_LIST, Http::default())
    }
}

impl std::fmt::Debug for ThemeLists {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThemeLists").field("builtin", &self.builtin).finish_non_exhaustive()
    }
}

/// The client of an entry's files, whose addresses whoever keeps the list
/// chose: public addresses only, never through a proxy.
fn public_client() -> &'static Http {
    static CLIENT: OnceLock<Http> = OnceLock::new();
    CLIENT.get_or_init(|| Http::default().public_only())
}

pub(crate) fn send(http: &Http, url: &str, max: u64, public: bool) -> Result<Response, ListError> {
    let (to, routed) = http.route(url);
    let client = if public && !routed { public_client() } else { http };
    client.get(to).header("User-Agent", APP_UA).max_bytes(max).timeout(TIMEOUT).no_redirects().send().map_err(|e| {
        if e.downcast_ref::<BodyTooLarge>().is_some() {
            ListError::TooLarge
        } else {
            ListError::Unreachable(format!("{e:#}"))
        }
    })
}

/// GETs `url` (an entry's file, public addresses only), following up to
/// [`MAX_PACKAGE_REDIRECTS`] redirects, each to an `https` address. What
/// comes is checked against the list's SHA-256 anyway.
pub(crate) fn get_following(http: &Http, url: &str, max: u64) -> Result<Vec<u8>, ListError> {
    if !https_url(url) {
        return Err(ListError::NotHttps);
    }
    let mut at = url.to_owned();
    for _ in 0..=MAX_PACKAGE_REDIRECTS {
        let resp = send(http, &at, max, true)?;
        if !(300..400).contains(&resp.status) {
            if !resp.ok() {
                return Err(ListError::Status(resp.status));
            }
            return Ok(resp.body);
        }
        let location = resp.headers.iter().find(|(name, _)| name == "location").map(|(_, v)| v.trim().to_owned());
        let next = location.and_then(|l| url::Url::parse(&at).ok()?.join(&l).ok()).map(String::from);
        match next {
            Some(next) if https_url(&next) => at = next,
            _ => return Err(ListError::Status(resp.status)),
        }
    }
    Err(ListError::Unreachable(format!("more than {MAX_PACKAGE_REDIRECTS} redirects")))
}

/// Downloads `file` of a list (one byte over its size at most) and checks
/// it is the file the list names.
pub(crate) fn download(http: &Http, file: &IndexFile, name: &str) -> Result<Vec<u8>, ThemeError> {
    let bytes = match get_following(http, &file.url, file.size + 1) {
        Ok(b) => b,
        Err(ListError::TooLarge) => return Err(ThemeError::Checksum(name.to_owned())),
        Err(e) => return Err(ThemeError::Download(format!("{name}: {e}"))),
    };
    if !file.matches(&bytes) {
        return Err(ThemeError::Checksum(name.to_owned()));
    }
    Ok(bytes)
}

/// Downloads and checks the list at `url`: its text and what it says. The
/// list itself is fetched without following redirects (it could move to
/// plain `http` otherwise).
pub fn fetch_list(http: &Http, url: &str) -> Result<(String, ThemeIndex), ListError> {
    if !https_url(url) {
        return Err(ListError::NotHttps);
    }
    let resp = send(http, url, MAX_INDEX_BYTES, false)?;
    if !resp.ok() {
        return Err(ListError::Status(resp.status));
    }
    checked(resp.body)
}

/// Reads and checks the list at `path` on this computer.
pub fn read_list_file(path: &Path) -> Result<(String, ThemeIndex), ListError> {
    let no_file = |e: std::io::Error| ListError::NoFile(format!("{}: {e}", path.display()));
    let file = std::fs::File::open(path).map_err(no_file)?;
    let mut body = Vec::new();
    file.take(MAX_INDEX_BYTES + 1).read_to_end(&mut body).map_err(no_file)?;
    if body.len() as u64 > MAX_INDEX_BYTES {
        return Err(ListError::TooLarge);
    }
    checked(body)
}

fn checked(body: Vec<u8>) -> Result<(String, ThemeIndex), ListError> {
    let index = index::parse(&body).map_err(ListError::Invalid)?;
    let text = String::from_utf8(body).map_err(|_| ListError::Invalid(IndexError::NotJson("not UTF-8".into())))?;
    Ok((text, index))
}

fn local_copy(url: &str, builtin: bool, path: &Path) -> ThemeListCopy {
    match read_list_file(path) {
        Ok((_, index)) => ThemeListCopy { url: url.to_owned(), builtin, index: Some(index), read_at: Some(SystemTime::now()), error: None },
        Err(e) => {
            log::info!("The list of themes {url} could not be read: {}", one_line(&e.to_string()));
            ThemeListCopy { url: url.to_owned(), builtin, index: None, read_at: None, error: Some(e) }
        }
    }
}

/// The last part of `url`'s path when it is a plain file name (letters,
/// digits, `._-+`, not hidden, one a system can hold).
pub(crate) fn file_name_of(url: &str) -> Option<String> {
    let last = url::Url::parse(url).ok()?.path_segments()?.next_back()?.to_owned();
    let plain = (1..=128).contains(&last.len())
        && !last.starts_with('.')
        && last.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
        && !is_windows_reserved(&last);
    plain.then_some(last)
}

/// The folder of a list on this computer, links resolved: nothing outside
/// it is read for the list.
pub(crate) fn list_root(index: &Path) -> Result<PathBuf, ThemeError> {
    let index = std::path::absolute(index).unwrap_or_else(|_| index.to_path_buf());
    index.parent().and_then(|p| p.canonicalize().ok()).ok_or_else(|| ThemeError::MissingFile(index.display().to_string()))
}

/// `rel` (`/`-separated plain names) under `root`, when it is a plain file
/// inside it, links resolved.
pub(crate) fn inside(root: &Path, rel: &str) -> Result<Option<PathBuf>, ThemeError> {
    let path = rel.split('/').fold(root.to_path_buf(), |p, part| p.join(part));
    if !path.exists() {
        return Ok(None);
    }
    let real = path.canonicalize()?;
    if !real.starts_with(root) {
        return Err(ThemeError::UnsafePath(format!("{} leaves the list's folder", path.display())));
    }
    Ok(Some(real))
}

/// Reads the plain file `real` (inside the list's folder) and checks it is
/// `file` of the list.
pub(crate) fn read_checked(real: &Path, file: &IndexFile, name: &str) -> Result<Vec<u8>, ThemeError> {
    if !real.metadata()?.is_file() {
        return Err(ThemeError::UnexpectedFile(real.display().to_string()));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(real)?.take(file.size + 1).read_to_end(&mut bytes)?;
    if !file.matches(&bytes) {
        return Err(ThemeError::Checksum(name.to_owned()));
    }
    Ok(bytes)
}

/// Whether `pkg` is what `entry` says.
fn check_as_listed(pkg: &ThemePackage, entry: &ThemeIndexEntry) -> Result<(), ThemeError> {
    let m = &pkg.manifest;
    let wrong = |what: String| Err(ThemeError::NotAsListed(what));
    if m.id != entry.id {
        return wrong(format!("its id is \"{}\", the list says \"{}\"", m.id, entry.id));
    }
    if m.version != entry.version {
        return wrong(format!("its version is {}, the list says {}", m.version, entry.version));
    }
    if m.kind != entry.kind || m.api != entry.api {
        return wrong("its kind or contract is not the one the list says".into());
    }
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    let schemes = |s: &[BaseScheme]| sorted(s.iter().map(|s| s.as_str().to_owned()).collect());
    if schemes(&m.schemes) != schemes(&entry.schemes) {
        return wrong("its schemes are not the ones the list says".into());
    }
    let layouts = sorted(pkg.layouts.keys().map(|t| t.as_str().to_owned()).collect());
    if layouts != sorted(entry.layouts.iter().map(|t| t.as_str().to_owned()).collect()) {
        return wrong(format!("it replaces the layouts {}, which the list does not say", layouts.join(", ")));
    }
    if sorted(m.variants.iter().map(|v| v.id.clone()).collect()) != sorted(entry.variants.iter().map(|v| v.id.clone()).collect()) {
        return wrong("its variants are not the ones the list says".into());
    }
    if sorted(m.options.iter().map(|o| o.id().to_owned()).collect()) != sorted(entry.options.iter().map(|o| o.id.clone()).collect()) {
        return wrong("its options are not the ones the list says".into());
    }
    Ok(())
}

/// [`ThemeLists::origin`] knowing the lists in use.
pub fn origin_among(lists: &ThemeLists, in_use: &[(String, bool)], list: Option<&str>) -> Origin {
    match list {
        None => Origin::File,
        Some(u) if is_local(u) => Origin::Local(u.to_owned()),
        Some(HERONITE_THEMES_LIST) => Origin::Heronite,
        Some(u) if u == lists.builtin || in_use.iter().any(|(x, _)| x == u) => Origin::List(u.to_owned()),
        Some(u) => Origin::GoneList(u.to_owned()),
    }
}

/// The installed themes whose list (the one each came from) has a higher
/// version this build can install.
pub fn updates(copies: &[ThemeListCopy], installed: &[InstalledTheme]) -> Vec<ThemeUpdate> {
    installed
        .iter()
        .filter_map(|t| {
            let list = t.list()?;
            let entry = copies.iter().find(|c| c.url == list)?.index.as_ref()?.get(&t.id)?;
            let have = semver::Version::parse(&t.version).ok()?;
            (entry.version > have && entry.supported()).then(|| ThemeUpdate {
                id: t.id.clone(),
                installed: t.version.clone(),
                offered: entry.version.clone(),
                list: list.to_owned(),
            })
        })
        .collect()
}

impl ThemeLists {
    pub fn new(builtin: impl Into<String>, http: Http) -> Self {
        Self { builtin: builtin.into(), http }
    }

    /// Whether `url` is the app's own list (also its usual address when
    /// something else is read in its place).
    pub fn is_builtin(&self, url: &str) -> bool {
        url == self.builtin || url == HERONITE_THEMES_LIST
    }

    /// The lists in use, the app's own first: `(address, builtin)`.
    pub fn in_use(&self, app: &AppPaths) -> Vec<(String, bool)> {
        let mut out = vec![(self.builtin.clone(), true)];
        for url in DesktopThemePrefs::load(app).theme_lists {
            if !out.iter().any(|(u, _)| *u == url) && !self.is_builtin(&url) {
                out.push((url, false));
            }
        }
        out
    }

    fn read_cache(data: &DataPaths, url: &str, builtin: bool) -> ThemeListCopy {
        let mut copy = ThemeListCopy { url: url.to_owned(), builtin, index: None, read_at: None, error: None };
        let Some(cached) = shared::read_cached_body(&data.theme_lists_cache_dir(), url) else { return copy };
        match index::parse(cached.body.as_bytes()) {
            Ok(i) => {
                copy.index = Some(i);
                copy.read_at = Some(cached.read_time());
            }
            Err(e) => copy.error = Some(ListError::Invalid(e)),
        }
        copy
    }

    /// The lists as last read, without the network (a list on this computer
    /// is read now).
    pub fn cached(&self, data: &DataPaths, app: &AppPaths) -> Vec<ThemeListCopy> {
        self.in_use(app)
            .into_iter()
            .map(|(url, builtin)| match ListLocation::of(&url) {
                ListLocation::File(path) => local_copy(&url, builtin, &path),
                ListLocation::Address(_) => Self::read_cache(data, &url, builtin),
            })
            .collect()
    }

    /// Reads one list from the network and keeps it; when that fails, the
    /// copy kept with why. A list on this computer is read from its file.
    pub fn read(&self, data: &DataPaths, url: &str) -> ThemeListCopy {
        let builtin = self.is_builtin(url);
        if let ListLocation::File(path) = ListLocation::of(url) {
            return local_copy(url, builtin, &path);
        }
        match fetch_list(&self.http, url) {
            Ok((body, index)) => {
                let now = SystemTime::now();
                if let Err(e) = shared::write_cached_body(&data.theme_lists_cache_dir(), url, &body, now) {
                    log::warn!("Could not keep the list of themes {url}: {e:#}");
                }
                ThemeListCopy { url: url.to_owned(), builtin, index: Some(index), read_at: Some(now), error: None }
            }
            Err(e) => {
                log::info!("The list of themes {url} could not be read: {}", one_line(&e.to_string()));
                let mut copy = Self::read_cache(data, url, builtin);
                copy.error = Some(e);
                copy
            }
        }
    }

    /// Reads every list in use from the network ([`Self::read`]).
    pub fn refresh(&self, data: &DataPaths, app: &AppPaths) -> Vec<ThemeListCopy> {
        self.in_use(app).into_iter().map(|(url, _)| self.read(data, &url)).collect()
    }

    /// Adds the list at `url` (an `https` address) after the others; the
    /// next [`Self::refresh`] reads it. Returns the address as saved.
    pub fn add(&self, app: &AppPaths, url: &str) -> Result<String, ListError> {
        let url = url.trim().to_owned();
        if !https_url(&url) {
            return Err(ListError::NotHttps);
        }
        if self.is_builtin(&url) || self.in_use(app).iter().any(|(u, _)| *u == url) {
            return Err(ListError::AlreadyAdded);
        }
        let mut full = false;
        let saved = url.clone();
        DesktopThemePrefs::update(app, |p| {
            if p.theme_lists.len() >= MAX_THEME_LISTS {
                full = true;
            } else {
                p.theme_lists.push(saved);
            }
        })
        .map_err(|e| ListError::Io(format!("{e:#}")))?;
        if full {
            return Err(ListError::TooMany);
        }
        Ok(url)
    }

    /// Stops reading the list at `url` and forgets its copy. The themes
    /// installed from it stay ([`Origin::GoneList`]). The app's own list
    /// cannot be removed.
    pub fn remove(&self, data: &DataPaths, app: &AppPaths, url: &str) -> Result<(), ListError> {
        if self.is_builtin(url) {
            return Ok(());
        }
        DesktopThemePrefs::update(app, |p| p.theme_lists.retain(|u| u != url)).map_err(|e| ListError::Io(format!("{e:#}")))?;
        shared::delete_cached_body(&data.theme_lists_cache_dir(), url);
        Ok(())
    }

    /// Where an installed theme came from.
    pub fn origin(&self, app: &AppPaths, theme: &InstalledTheme) -> Origin {
        origin_among(self, &self.in_use(app), theme.list())
    }

    /// Fetches `entry` of the list at `list` (or reads it beside a list on
    /// this computer), checks it against the list and reads it as a file
    /// would be read (see the module).
    pub fn prepare(&self, data: &DataPaths, list: &str, entry: &ThemeIndexEntry) -> Result<PreparedTheme, ThemeError> {
        if !entry.supported() {
            return Err(ThemeError::NewerApi(entry.api));
        }
        let (package, from) = match ListLocation::of(list) {
            ListLocation::Address(_) => {
                let name = file_name_of(&entry.package.url).unwrap_or_else(|| format!("{}{}", entry.id, package::SUFFIX));
                let bytes = download(&self.http, &entry.package, &name)?;
                (package::read_zip(&bytes)?, entry.package.url.clone())
            }
            ListLocation::File(index) => local_package(&index, entry)?,
        };
        check_as_listed(&package, entry)?;
        let info = store::inspect_package(data, &package);
        Ok(PreparedTheme { info, list: list.to_owned(), from, package })
    }

    /// Installs what [`Self::prepare`] checked; the same or an older
    /// version than the installed one needs `confirmed`.
    pub fn install_prepared(&self, data: &DataPaths, prepared: &PreparedTheme, confirmed: bool) -> Result<InstallOutcome, ThemeError> {
        store::install_package(data, &prepared.package, &prepared.from, Some(&prepared.list), confirmed)
    }

    /// The preview of `entry` for `scheme` as a file: beside a list on this
    /// computer, or downloaded (checked against the list, and as a picture)
    /// and kept in `store_cache/extensions/themes/previews/<sha256>.webp`.
    pub fn load_preview(&self, data: &DataPaths, list: &str, entry: &ThemeIndexEntry, scheme: BaseScheme) -> Result<PathBuf, ThemeError> {
        let file = entry.preview_for(scheme);
        let default_name = if std::ptr::eq(file, &entry.preview) { package::PREVIEW } else { package::PREVIEW_LIGHT };
        let name = file_name_of(&file.url).filter(|n| n.ends_with(".webp")).unwrap_or_else(|| default_name.to_owned());
        if let ListLocation::File(index) = ListLocation::of(list) {
            let root = list_root(&index)?;
            let real = inside(&root, &format!("{}/{name}", entry.id))?
                .or(inside(&root, &format!("{}/{default_name}", entry.id))?)
                .ok_or_else(|| ThemeError::MissingFile(format!("{}/{name}", entry.id)))?;
            read_checked(&real, file, &name)?;
            return Ok(real);
        }
        let dir = data.theme_lists_cache_dir().join("previews");
        let path = dir.join(format!("{}.webp", file.sha256));
        if let Ok(bytes) = std::fs::read(&path) {
            if file.matches(&bytes) {
                return Ok(path);
            }
            let _ = std::fs::remove_file(&path);
        }
        let bytes = download(&self.http, file, &name)?;
        crate::validate::validate_preview(&bytes, &name)?;
        std::fs::create_dir_all(&dir)?;
        heronite_data::temps::write_atomic(&path, &bytes, None)?;
        Ok(path)
    }
}

/// The package of `entry` beside the list `index` on this computer: its
/// file (`packages/<name>`, then `<name>`), checked against the list, or
/// else the theme's folder `<id>/`, read as a package.
fn local_package(index: &Path, entry: &ThemeIndexEntry) -> Result<(ThemePackage, String), ThemeError> {
    let root = list_root(index)?;
    let name = file_name_of(&entry.package.url).unwrap_or_else(|| format!("{}{}", entry.id, package::SUFFIX));
    for rel in [format!("packages/{name}"), name.clone()] {
        if let Some(real) = inside(&root, &rel)? {
            let bytes = read_checked(&real, &entry.package, &name)?;
            return Ok((package::read_zip(&bytes)?, real.display().to_string()));
        }
    }
    match inside(&root, &entry.id)? {
        Some(dir) if dir.is_dir() => Ok((package::read(&dir)?, dir.display().to_string())),
        _ => Err(ThemeError::MissingFile(format!("packages/{name} or {}/ beside the list", entry.id))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(dir: &Path) -> (DataPaths, AppPaths) {
        (DataPaths::at(dir.join("data")), AppPaths { config: dir.join("cfg"), cache: dir.join("cache") })
    }

    #[test]
    fn lists_in_use_added_and_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let (data, app) = paths(tmp.path());
        let lists = ThemeLists::default();
        assert_eq!(lists.in_use(&app), [(HERONITE_THEMES_LIST.to_owned(), true)]);
        assert_eq!(lists.add(&app, "http://x.org/index.json"), Err(ListError::NotHttps));
        assert_eq!(lists.add(&app, HERONITE_THEMES_LIST), Err(ListError::AlreadyAdded));
        let url = "https://themes.example.org/index.json";
        assert_eq!(lists.add(&app, &format!(" {url} ")).unwrap(), url);
        assert_eq!(lists.add(&app, url), Err(ListError::AlreadyAdded));
        assert_eq!(lists.in_use(&app)[1], (url.to_owned(), false));
        assert_eq!(DesktopThemePrefs::load(&app).theme_lists, [url]);
        shared::write_cached_body(&data.theme_lists_cache_dir(), url, "{}", SystemTime::now()).unwrap();
        let cached = lists.cached(&data, &app);
        assert!(cached[0].index.is_none() && cached[0].error.is_none(), "nothing kept for the app's list");
        assert!(matches!(cached[1].error, Some(ListError::Invalid(_))), "the copy kept is read as strictly");
        lists.remove(&data, &app, url).unwrap();
        assert_eq!(lists.in_use(&app).len(), 1);
        assert!(shared::read_cached_body(&data.theme_lists_cache_dir(), url).is_none());
        lists.remove(&data, &app, HERONITE_THEMES_LIST).unwrap();
        for i in 0..MAX_THEME_LISTS {
            lists.add(&app, &format!("https://l{i}.example.org/index.json")).unwrap();
        }
        assert_eq!(lists.add(&app, "https://one-more.example.org/index.json"), Err(ListError::TooMany));
    }

    #[test]
    fn origins_and_updates() {
        let lists = ThemeLists::new("/repo/extensions/themes/index.json", Http::default());
        let in_use = vec![(lists.builtin.clone(), true), ("https://a.org/i.json".to_owned(), false)];
        assert_eq!(origin_among(&lists, &in_use, None), Origin::File);
        assert_eq!(origin_among(&lists, &in_use, Some(HERONITE_THEMES_LIST)), Origin::Heronite);
        assert_eq!(
            origin_among(&lists, &in_use, Some("/repo/extensions/themes/index.json")),
            Origin::Local("/repo/extensions/themes/index.json".into())
        );
        assert_eq!(origin_among(&lists, &in_use, Some("https://a.org/i.json")), Origin::List("https://a.org/i.json".into()));
        assert_eq!(origin_among(&lists, &in_use, Some("https://gone.org/i.json")), Origin::GoneList("https://gone.org/i.json".into()));

        let body = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/showcase/index.json")).unwrap();
        let index = index::parse(&body).unwrap();
        let offered = index.get("frosted-glass").unwrap().version.to_string();
        let copy = ThemeListCopy { url: "https://a.org/i.json".into(), builtin: false, index: Some(index), read_at: None, error: None };
        let theme = |id: &str, version: &str, list: Option<&str>| InstalledTheme {
            id: id.into(),
            dir: PathBuf::new(),
            name: id.into(),
            version: version.into(),
            record: Some(store::ThemeInstallRecord { version: version.into(), list: list.map(str::to_owned), ..Default::default() }),
            error: None,
        };
        let installed = vec![
            theme("frosted-glass", "0.9.0", Some("https://a.org/i.json")),
            theme("bento-grid", "1.0.0", Some("https://a.org/i.json")),
            theme("paper-editorial", "0.1.0", None),
            theme("missing", "0.1.0", Some("https://a.org/i.json")),
        ];
        let up = updates(&[copy], &installed);
        assert_eq!(up.len(), 1);
        assert_eq!((up[0].id.as_str(), up[0].offered.to_string()), ("frosted-glass", offered));
    }

    #[test]
    fn names_of_files() {
        assert_eq!(file_name_of("https://a.org/r/cinema-hero-1.0.0.heronite-theme").as_deref(), Some("cinema-hero-1.0.0.heronite-theme"));
        assert_eq!(file_name_of("https://a.org/x/..%2Fetc"), None);
        assert_eq!(file_name_of("https://a.org/x/.hidden"), None);
        assert_eq!(file_name_of("https://a.org/x/nul.zip"), None);
        assert_eq!(file_name_of("https://a.org/"), None);
    }

    #[test]
    fn a_kept_preview_is_used_and_a_wrong_one_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let (data, _) = paths(tmp.path());
        let body = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/showcase/index.json")).unwrap();
        let entry = index::parse(&body).unwrap().get("bento-grid").unwrap().clone();
        let preview = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/showcase/bento-grid/preview.webp")).unwrap();
        let dir = data.theme_lists_cache_dir().join("previews");
        std::fs::create_dir_all(&dir).unwrap();
        let kept = dir.join(format!("{}.webp", entry.preview.sha256));
        std::fs::write(&kept, &preview).unwrap();
        // Routed nowhere: a kept preview is used without the network.
        let lists = ThemeLists::new(HERONITE_THEMES_LIST, Http::default());
        assert_eq!(lists.load_preview(&data, HERONITE_THEMES_LIST, &entry, BaseScheme::Dark).unwrap(), kept);
        // Not the file the list names: fetched again (from an address that
        // leads nowhere here, so it fails) and the wrong copy is gone.
        std::fs::write(&kept, b"not it").unwrap();
        let mut offline = entry.clone();
        offline.preview.url = "https://127.0.0.1/preview.webp".into();
        assert!(lists.load_preview(&data, HERONITE_THEMES_LIST, &offline, BaseScheme::Dark).is_err());
        assert!(!kept.exists());
    }

    #[test]
    fn a_package_address_that_is_not_https_or_public_is_refused() {
        assert_eq!(get_following(&Http::default(), "http://a.org/x.heronite-theme", 10), Err(ListError::NotHttps));
        let e = get_following(&Http::default(), "https://localhost/x.heronite-theme", 10).unwrap_err();
        assert!(matches!(e, ListError::Unreachable(m) if m.contains("local network") || m.contains("localhost")));
    }
}
