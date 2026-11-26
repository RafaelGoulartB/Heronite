//! Desktop themes (☰ → Themes): the theme in use, its
//! variant and options, the installed themes, the lists of themes and a
//! theme folder being worked on (`--theme-dev <dir>`).
//!
//! [`init_startup`] runs before the first window: the theme saved in
//! `appearance.json` is read, resolved, its fonts given to GPUI and its
//! tokens made active, so the first frame is already drawn in it. Applying
//! a theme is guarded ([`heronite_themes::store::mark_activating`]): when a
//! theme crashed the app before the guard was cleared, the next start
//! leaves it off and says so ([`ThemeService::crash_notice`]).
//!
//! Reading lists, installing and removing run off the UI thread; each
//! change announces [`ThemeEvent::Changed`].
//!
//! The texts of [`ThemeEvent::Notice`] and [`ThemeService::crash_notice`]
//! are English: whoever shows them translates them.

// The themes dialog (☰ → Themes) uses most of this.
#![allow(dead_code, reason = "the API of the themes dialog")]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::StreamExt;
use gpui_kit::*;
use heronite_data::appearance::{DesktopThemePrefs, ThemeOptionsState};
use heronite_data::{AppPaths, DataPaths};
use heronite_themes::lists::{self as theme_lists, ListError, ListLocation, ThemeUpdate};
use heronite_themes::store::{self, InstallOutcome};
use heronite_themes::{
    package, resolve, InstalledTheme, PreparedTheme, ResolvedTheme, ThemeError, ThemeIndexEntry, ThemeInfo, ThemeListCopy, ThemeLists,
    ThemePackage, HERONITE_THEMES_LIST,
};

use crate::theme;

/// How long a theme just applied must keep the app alive before the crash
/// guard is cleared.
const CRASH_GUARD: Duration = Duration::from_secs(5);

/// A theme folder being worked on is read again this long after its last
/// change (an editor saves in a few steps).
const DEV_SETTLE: Duration = Duration::from_millis(150);

/// How often a theme folder is looked at where changes are not reported
/// (inside a Flatpak, files of the host).
const DEV_POLL: Duration = Duration::from_secs(1);

/// What the themes dialog opens on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemesRequest {
    /// Installed themes, variants, options and recommended look.
    Manage,
    /// The gallery, on the theme `pick` (an id) when given.
    Gallery { pick: Option<String> },
    /// A package or folder to install (a file opened with the app, dropped).
    File(PathBuf),
    /// "From a repository…" with this address, downloaded at once (empty:
    /// the field, to fill).
    Repo(String),
}

/// What a list's entry is to what is installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeOfferState {
    /// Not installed.
    New,
    /// Installed in this version or a newer one.
    Installed,
    /// Installed in an older version: the one installed.
    Update(String),
    /// For a later build of the app.
    Unsupported,
}

/// A theme a list offers.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeOffer {
    /// The list's address or path.
    pub list: String,
    /// The app's own list.
    pub builtin: bool,
    pub entry: ThemeIndexEntry,
    pub state: ThemeOfferState,
}

/// What is installed and what the lists offer, as last read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeSnapshot {
    pub installed: Vec<InstalledTheme>,
    /// Every list in use, the app's own first.
    pub copies: Vec<ThemeListCopy>,
    /// Every entry of every list, in the lists' order.
    pub offers: Vec<ThemeOffer>,
    /// The installed themes their list offers in a newer version.
    pub updates: Vec<ThemeUpdate>,
    /// When it was read; `None` before the first read.
    pub read_at: Option<SystemTime>,
}

impl ThemeSnapshot {
    /// The installed theme `id`.
    pub fn installed(&self, id: &str) -> Option<&InstalledTheme> {
        self.installed.iter().find(|t| t.id == id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeEvent {
    /// The theme in use, its options, what is installed or the lists changed.
    Changed,
    /// Something asks for the themes dialog.
    OpenDialog(ThemesRequest),
    /// Something to tell the user (an install done, a theme that failed).
    Notice(String),
    /// A theme was turned on (or Heronite's own look), with the views it
    /// opens in (`[start]`; none for most): the Collection switches to them
    /// once, then the user's choices stay, and gives back the views an
    /// earlier theme set.
    Start(heronite_themes::manifest::StartView),
}

/// See the module.
pub struct ThemeService {
    data_paths: DataPaths,
    app_paths: AppPaths,
    lists: ThemeLists,
    /// The app's own list when it is the mirror of heronite-addons next to
    /// this repository (`checkout_index`), by its key.
    checkout: Option<String>,
    snapshot: ThemeSnapshot,
    prefs: DesktopThemePrefs,
    active_package: Option<Arc<ThemePackage>>,
    active_resolved: Option<Arc<ResolvedTheme>>,
    /// The theme folder being worked on (`--theme-dev`): it is what is
    /// drawn while it reads, whatever theme is saved.
    dev_dir: Option<PathBuf>,
    /// Why the folder being worked on does not read now (the theme drawn
    /// is its last good state).
    dev_error: Option<String>,
    /// The lists are being read from the network.
    reading: bool,
    /// The theme that crashed the app last time, left off.
    crash_notice: Option<String>,
    /// `--safe-mode` or `HERONITE_NO_THEME`: no theme for this run.
    safe_mode: bool,
    /// Bumped by each read of the lists; an older one that ends later is dropped.
    generation: u64,
    /// Bumped by each guarded apply; only the latest clears the guard.
    guard_generation: u64,
    /// Bumped by each [`Self::activate_theme`]; a theme that finishes reading
    /// after a later choice is dropped.
    activation: u64,
    /// Stops the watcher of [`Self::dev_dir`] when dropped or replaced.
    dev_watch: Option<DevWatch>,
}

impl EventEmitter<ThemeEvent> for ThemeService {}

struct ThemesGlobal(Entity<ThemeService>);
impl Global for ThemesGlobal {}

/// The service when [`init_startup`] (or [`themes`]) started it already.
pub fn themes_started(cx: &App) -> Option<Entity<ThemeService>> {
    cx.try_global::<ThemesGlobal>().map(|g| g.0.clone())
}

/// The service (started on first use without a theme when [`init_startup`]
/// did not run).
pub fn themes(cx: &mut App) -> Entity<ThemeService> {
    if let Some(e) = themes_started(cx) {
        return e;
    }
    let data_paths = DataPaths::detect();
    let app_paths = AppPaths::for_data(&data_paths);
    let entity = cx.new(|_| ThemeService::new(data_paths, app_paths, false));
    cx.set_global(ThemesGlobal(entity.clone()));
    entity
}

/// Starts the service before the first window and applies the saved theme
/// (or the folder `dev_dir`), so the first frame is drawn in it. See the
/// module.
pub fn init_startup(data_paths: DataPaths, app_paths: AppPaths, safe_mode: bool, dev_dir: Option<PathBuf>, cx: &mut App) {
    if themes_started(cx).is_some() {
        return;
    }
    store::recover(&data_paths);
    let no_theme = safe_mode || crate::env::flag("HERONITE_NO_THEME");
    let entity = cx.new(|cx| {
        let mut s = ThemeService::new(data_paths, app_paths, no_theme);
        s.start(dev_dir, cx);
        s
    });
    cx.set_global(ThemesGlobal(entity));
}

/// Where the app's own list is read from (as for metadata extensions):
/// `HERONITE_THEMES_INDEX` when set (an `https` address or the path of an
/// `index.json`), else in a debug build `mirror/themes/desktop/index.json`
/// of a clone of heronite-addons next to this repository when it is there
/// (`scripts/addons.py mirror mirror` writes it), else
/// [`HERONITE_THEMES_LIST`].
fn own_list(debug: bool, env: Option<String>, checkout_index: Option<PathBuf>) -> ListLocation {
    match (env, checkout_index) {
        (Some(text), _) => match ListLocation::of(&text) {
            ListLocation::File(path) => ListLocation::File(std::path::absolute(&path).unwrap_or(path)),
            address => address,
        },
        (None, Some(index)) if debug => ListLocation::File(index),
        _ => ListLocation::Address(HERONITE_THEMES_LIST.to_owned()),
    }
}

/// `heronite-addons/mirror/themes/desktop/index.json` beside the folder of
/// the repository this build was made from, when it is there (never in a
/// release build).
#[cfg(debug_assertions)]
fn checkout_index() -> Option<PathBuf> {
    let addons = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?.parent()?.join("heronite-addons");
    Some(addons.join("mirror").join("themes").join("desktop").join("index.json")).filter(|p| p.is_file())
}

#[cfg(not(debug_assertions))]
fn checkout_index() -> Option<PathBuf> {
    None
}

/// Every entry of `copies` with what it is to `installed`.
fn offers_of(copies: &[ThemeListCopy], installed: &[InstalledTheme]) -> Vec<ThemeOffer> {
    let mut out = Vec::new();
    for copy in copies {
        let Some(index) = &copy.index else { continue };
        for entry in &index.entries {
            let state = if !entry.supported() {
                ThemeOfferState::Unsupported
            } else {
                match installed.iter().find(|t| t.id == entry.id) {
                    None => ThemeOfferState::New,
                    Some(t) => match semver::Version::parse(&t.version) {
                        Ok(have) if have < entry.version => ThemeOfferState::Update(t.version.clone()),
                        Ok(_) => ThemeOfferState::Installed,
                        // Damaged or unversioned: offering it again repairs it.
                        Err(_) => ThemeOfferState::Update(t.version.clone()),
                    },
                }
            };
            out.push(ThemeOffer { list: copy.url.clone(), builtin: copy.builtin, entry: entry.clone(), state });
        }
    }
    out
}

fn read_snapshot(lists: &ThemeLists, data: &DataPaths, app: &AppPaths, network: bool) -> ThemeSnapshot {
    let copies = if network { lists.refresh(data, app) } else { lists.cached(data, app) };
    let installed = store::list_installed(data);
    let updates = theme_lists::updates(&copies, &installed);
    let offers = offers_of(&copies, &installed);
    ThemeSnapshot { installed, copies, offers, updates, read_at: Some(SystemTime::now()) }
}

/// Reads and resolves the installed theme `id` for `choices`.
fn load_installed(data: &DataPaths, id: &str, choices: &ThemeOptionsState) -> Result<(Arc<ThemePackage>, Arc<ResolvedTheme>), ThemeError> {
    let pkg = store::load_installed(data, id)?;
    let resolved = resolve(&pkg, choices, Some(store::root(data).join(id)));
    Ok((Arc::new(pkg), Arc::new(resolved)))
}

/// Reads and resolves the theme folder `dir` for what was picked for it.
fn load_dev(dir: &Path, prefs: &DesktopThemePrefs) -> Result<(Arc<ThemePackage>, Arc<ResolvedTheme>), ThemeError> {
    let pkg = package::read(dir)?;
    let resolved = resolve(&pkg, &prefs.options_of(pkg.id()), Some(dir.to_path_buf()));
    Ok((Arc::new(pkg), Arc::new(resolved)))
}

fn list_error(e: ListError) -> String {
    format!("The list of themes could not be changed: {e}")
}

impl ThemeService {
    fn new(data_paths: DataPaths, app_paths: AppPaths, safe_mode: bool) -> Self {
        let checkout = checkout_index();
        let own = own_list(cfg!(debug_assertions), crate::env::value("HERONITE_THEMES_INDEX"), checkout.clone()).key();
        let checkout = checkout.map(|p| ListLocation::File(p).key()).filter(|k| *k == own);
        let prefs = DesktopThemePrefs::load(&app_paths);
        Self {
            lists: ThemeLists::new(own, heronite_metadata::http::Http::default()),
            data_paths,
            app_paths,
            checkout,
            snapshot: ThemeSnapshot::default(),
            prefs,
            active_package: None,
            active_resolved: None,
            dev_dir: None,
            dev_error: None,
            reading: false,
            crash_notice: None,
            safe_mode,
            generation: 0,
            guard_generation: 0,
            activation: 0,
            dev_watch: None,
        }
    }

    /// The startup half of [`init_startup`].
    fn start(&mut self, dev_dir: Option<PathBuf>, cx: &mut Context<Self>) {
        if let Some(id) = store::check_interrupted(&self.app_paths) {
            store::clear_activating(&self.app_paths);
            let name = if id.is_empty() { self.prefs.active_theme.clone().unwrap_or_default() } else { id };
            log::warn!("the desktop theme {name:?} did not finish applying last time: starting with the app's own look");
            match DesktopThemePrefs::update(&self.app_paths, |p| p.active_theme = None) {
                Ok(p) => self.prefs = p,
                Err(e) => {
                    log::error!("turning the desktop theme off: {e:#}");
                    self.prefs.active_theme = None;
                }
            }
            self.crash_notice = Some(if name.is_empty() {
                "The theme in use made Heronite close last time, so it was turned off.".to_owned()
            } else {
                format!("The theme “{name}” made Heronite close last time, so it was turned off.")
            });
            return;
        }
        if self.safe_mode {
            log::info!("safe mode: no desktop theme for this run");
            return;
        }
        if let Some(dir) = dev_dir {
            let dir = std::path::absolute(&dir).unwrap_or(dir);
            self.link_dev(dir, cx);
            return;
        }
        // Read cached theme lists off disk so ☰ → Themes can show update dots
        // right away without waiting for the modal to open.
        self.refresh_lists(false, cx);
        let Some(id) = self.prefs.active_theme.clone() else { return };
        match load_installed(&self.data_paths, &id, &self.prefs.options_of(&id)) {
            Ok((pkg, resolved)) => {
                log::info!("desktop theme: {} {}", resolved.id, resolved.version);
                self.guard(&id, cx);
                self.apply(Some(pkg), Some(resolved), cx);
            }
            Err(e) => log::warn!("the desktop theme {id} could not be read: {e}; the app's own look is used"),
        }
    }

    pub fn data_paths(&self) -> &DataPaths {
        &self.data_paths
    }

    pub fn app_paths(&self) -> &AppPaths {
        &self.app_paths
    }

    /// The lists of themes (to fetch an entry or its preview off the UI thread).
    pub fn lists(&self) -> &ThemeLists {
        &self.lists
    }

    /// Whether the list known by `url` is this repository's own.
    pub fn is_checkout(&self, url: &str) -> bool {
        self.checkout.as_deref() == Some(url)
    }

    pub fn snapshot(&self) -> &ThemeSnapshot {
        &self.snapshot
    }

    pub fn prefs(&self) -> &DesktopThemePrefs {
        &self.prefs
    }

    /// The package of the theme drawn now.
    pub fn active_package(&self) -> Option<&Arc<ThemePackage>> {
        self.active_package.as_ref()
    }

    /// The theme drawn now (what [`theme::pack::active`] gives).
    pub fn active_resolved(&self) -> Option<&Arc<ResolvedTheme>> {
        self.active_resolved.as_ref()
    }

    /// The id of the theme saved as the one in use.
    pub fn active_id(&self) -> Option<&str> {
        self.prefs.active_theme.as_deref()
    }

    pub fn dev_dir(&self) -> Option<&Path> {
        self.dev_dir.as_deref()
    }

    pub fn dev_error(&self) -> Option<&str> {
        self.dev_error.as_deref()
    }

    pub fn reading(&self) -> bool {
        self.reading
    }

    pub fn crash_notice(&self) -> Option<&str> {
        self.crash_notice.as_deref()
    }

    /// Forgets the crash notice once it was shown.
    pub fn dismiss_crash_notice(&mut self, cx: &mut Context<Self>) {
        if self.crash_notice.take().is_some() {
            cx.emit(ThemeEvent::Changed);
            cx.notify();
        }
    }

    pub fn safe_mode(&self) -> bool {
        self.safe_mode
    }

    /// Draws `resolved` (`None`: the app's own look) from the next frame.
    fn apply(&mut self, pkg: Option<Arc<ThemePackage>>, resolved: Option<Arc<ResolvedTheme>>, cx: &mut Context<Self>) {
        if let Some(t) = &resolved {
            crate::assets::register_theme_fonts(&t.fonts, cx);
            for w in &t.warnings {
                log::info!("desktop theme {}: {w}", t.id);
            }
        }
        theme::pack::set_active(resolved.clone());
        self.active_package = pkg;
        self.active_resolved = resolved;
        // Refreshes every window too.
        theme::apply_component_theme(cx);
        cx.emit(ThemeEvent::Changed);
        cx.notify();
    }

    /// Notes that `id` is being applied and forgets it after
    /// [`CRASH_GUARD`] (see the module).
    fn guard(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(e) = store::mark_activating(&self.app_paths, id) {
            log::warn!("the desktop theme's crash guard: {e}");
            return;
        }
        self.guard_generation += 1;
        let generation = self.guard_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CRASH_GUARD).await;
            this.update(cx, |s, _| {
                if s.guard_generation == generation {
                    store::clear_activating(&s.app_paths);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Uses the installed theme `id` (`None`: the app's own look) and saves
    /// it as the theme in use. A theme folder being worked on is let go.
    ///
    /// The theme is read and checked off the UI thread (its pictures, icons
    /// and fonts are decoded to be checked), so the click does not hold the
    /// window; a later activation that ends first wins.
    pub fn activate_theme(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.activation += 1;
        let activation = self.activation;
        let Some(theme_id) = id else {
            self.finish_activation(None, None, cx);
            return;
        };
        let (data, choices) = (self.data_paths.clone(), self.prefs.options_of(&theme_id));
        let started = std::time::Instant::now();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn({
                    let id = theme_id.clone();
                    async move { load_installed(&data, &id, &choices) }
                })
                .await;
            this.update(cx, |s, cx| {
                if s.activation != activation {
                    return;
                }
                match loaded {
                    Ok(loaded) => {
                        s.finish_activation(Some(theme_id.clone()), Some(loaded), cx);
                        log::info!("desktop theme {theme_id} applied {:?} after the click", started.elapsed());
                    }
                    Err(e) => cx.emit(ThemeEvent::Notice(format!("The theme “{theme_id}” could not be used: {e}"))),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Saves `id` as the theme in use and draws `loaded` (`None`: the app's
    /// own look).
    fn finish_activation(&mut self, id: Option<String>, loaded: Option<(Arc<ThemePackage>, Arc<ResolvedTheme>)>, cx: &mut Context<Self>) {
        self.unlink_dev();
        let saved = id.clone();
        match DesktopThemePrefs::update(&self.app_paths, |p| p.active_theme = saved) {
            Ok(p) => self.prefs = p,
            Err(e) => {
                log::error!("saving the desktop theme: {e:#}");
                self.prefs.active_theme = id.clone();
            }
        }
        match loaded {
            Some((pkg, resolved)) => {
                let start = resolved.start;
                self.guard(&resolved.id.clone(), cx);
                self.apply(Some(pkg), Some(resolved), cx);
                cx.emit(ThemeEvent::Start(start));
            }
            None => {
                store::clear_activating(&self.app_paths);
                self.apply(None, None, cx);
                cx.emit(ThemeEvent::Start(heronite_themes::manifest::StartView::default()));
            }
        }
    }

    /// Draws the theme in use again for what is saved for it (after its
    /// variant or options changed, or a new version was installed).
    fn reresolve(&mut self, theme_id: &str, cx: &mut Context<Self>) {
        if self.dev_dir.is_some() {
            if self.active_resolved.as_ref().is_some_and(|t| t.id == theme_id) {
                self.reload_dev(cx);
            }
            return;
        }
        if self.safe_mode || self.prefs.active_theme.as_deref() != Some(theme_id) {
            return;
        }
        match load_installed(&self.data_paths, theme_id, &self.prefs.options_of(theme_id)) {
            Ok((pkg, resolved)) => {
                self.guard(theme_id, cx);
                self.apply(Some(pkg), Some(resolved), cx);
            }
            Err(e) => cx.emit(ThemeEvent::Notice(format!("The theme “{theme_id}” could not be read: {e}"))),
        }
    }

    /// Changes what is saved for `theme_id` with `f`, then draws it again
    /// when it is the theme in use.
    fn change_options(&mut self, theme_id: &str, f: impl FnOnce(&mut ThemeOptionsState), cx: &mut Context<Self>) {
        let id = theme_id.to_owned();
        let result = DesktopThemePrefs::update(&self.app_paths, |p| {
            let mut state = p.options_of(&id);
            f(&mut state);
            if state.is_empty() {
                p.theme_options.remove(&id);
            } else {
                p.theme_options.insert(id.clone(), state);
            }
        });
        match result {
            Ok(p) => self.prefs = p,
            Err(e) => {
                cx.emit(ThemeEvent::Notice(format!("The theme's settings could not be saved: {e:#}")));
                return;
            }
        }
        self.redraw_with_options(theme_id, cx);
        cx.emit(ThemeEvent::Changed);
        cx.notify();
    }

    /// [`Self::reresolve`] after only the variant or an option changed: the
    /// package drawn now is resolved again, without reading and checking the
    /// theme's files (its pictures, icons and fonts) from disk again.
    fn redraw_with_options(&mut self, theme_id: &str, cx: &mut Context<Self>) {
        let loaded = self.active_package.clone().filter(|p| p.id() == theme_id);
        match loaded {
            Some(pkg) if self.dev_dir.is_none() && !self.safe_mode && self.prefs.active_theme.as_deref() == Some(theme_id) => {
                let resolved = resolve(&pkg, &self.prefs.options_of(theme_id), Some(store::root(&self.data_paths).join(theme_id)));
                self.guard(theme_id, cx);
                self.apply(Some(pkg), Some(Arc::new(resolved)), cx);
            }
            _ => self.reresolve(theme_id, cx),
        }
    }

    /// Picks the variant of `theme_id` (`None`: its own colours).
    pub fn set_variant(&mut self, theme_id: &str, variant: Option<String>, cx: &mut Context<Self>) {
        self.change_options(theme_id, |s| s.variant = variant, cx);
    }

    /// Sets the option `key` of `theme_id` to `value` (as its manifest types it).
    pub fn set_option(&mut self, theme_id: &str, key: &str, value: serde_json::Value, cx: &mut Context<Self>) {
        let key = key.to_owned();
        self.change_options(
            theme_id,
            |s| {
                s.options.insert(key, value);
            },
            cx,
        );
    }

    /// Reads the installed themes and the lists again off the UI thread
    /// (the network only when `network`), then announces
    /// [`ThemeEvent::Changed`].
    pub fn refresh_lists(&mut self, network: bool, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        if network {
            self.reading = true;
            cx.notify();
        }
        let (lists, data, app) = (self.lists.clone(), self.data_paths.clone(), self.app_paths.clone());
        cx.spawn(async move |this, cx| {
            let snapshot = cx.background_spawn(async move { read_snapshot(&lists, &data, &app, network) }).await;
            this.update(cx, |s, cx| {
                if network {
                    s.reading = false;
                }
                if generation != s.generation {
                    // A later read is coming; what this one found is older.
                    cx.notify();
                    return;
                }
                s.snapshot = snapshot;
                cx.emit(ThemeEvent::Changed);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Adds the list at `url` and reads the lists from the network.
    pub fn add_list(&mut self, url: String, cx: &mut Context<Self>) {
        let (lists, app) = (self.lists.clone(), self.app_paths.clone());
        cx.spawn(async move |this, cx| {
            let added = cx.background_spawn(async move { lists.add(&app, &url) }).await;
            this.update(cx, |s, cx| {
                s.prefs = DesktopThemePrefs::load(&s.app_paths);
                match added {
                    Ok(_) => s.refresh_lists(true, cx),
                    Err(e) => cx.emit(ThemeEvent::Notice(list_error(e))),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Stops reading the list at `url` (its themes stay installed).
    pub fn remove_list(&mut self, url: String, cx: &mut Context<Self>) {
        let (lists, data, app) = (self.lists.clone(), self.data_paths.clone(), self.app_paths.clone());
        cx.spawn(async move |this, cx| {
            let removed = cx.background_spawn(async move { lists.remove(&data, &app, &url) }).await;
            this.update(cx, |s, cx| {
                s.prefs = DesktopThemePrefs::load(&s.app_paths);
                if let Err(e) = removed {
                    cx.emit(ThemeEvent::Notice(list_error(e)));
                }
                s.refresh_lists(false, cx);
            })
            .ok();
        })
        .detach();
    }

    /// What installing the package or folder at `path` would do (nothing written).
    pub fn inspect_file(&self, path: PathBuf, cx: &mut Context<Self>) -> Task<Result<ThemeInfo, ThemeError>> {
        let data = self.data_paths.clone();
        cx.background_spawn(async move { store::inspect(&data, &path) })
    }

    /// Fetches and checks `entry` of the list `list`, for the user to
    /// confirm before [`Self::install_prepared`].
    pub fn prepare_entry(
        &self,
        list: String,
        entry: ThemeIndexEntry,
        cx: &mut Context<Self>,
    ) -> Task<Result<Arc<PreparedTheme>, ThemeError>> {
        let (lists, data) = (self.lists.clone(), self.data_paths.clone());
        cx.background_spawn(async move { lists.prepare(&data, &list, &entry).map(Arc::new) })
    }

    /// What an install did: told, the lists read again, and the theme in
    /// use drawn again when it was the one replaced.
    fn installed(&mut self, result: Result<InstallOutcome, ThemeError>, cx: &mut Context<Self>) {
        match result {
            Ok(out) => {
                let text = match &out.replaced {
                    Some(old) if *old != out.version => format!("“{}” was updated from {old} to {}.", out.id, out.version),
                    _ => format!("“{}” {} was installed.", out.id, out.version),
                };
                cx.emit(ThemeEvent::Notice(text));
                self.reresolve(&out.id, cx);
            }
            Err(e) => cx.emit(ThemeEvent::Notice(format!("The theme could not be installed: {e}"))),
        }
        self.refresh_lists(false, cx);
    }

    /// Installs the package or folder at `path`; the same or an older
    /// version than the one installed needs `confirmed`.
    pub fn install_file(&mut self, path: PathBuf, confirmed: bool, cx: &mut Context<Self>) {
        let data = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { store::install(&data, &path, confirmed) }).await;
            this.update(cx, |s, cx| s.installed(result, cx)).ok();
        })
        .detach();
    }

    /// Installs what [`Self::prepare_entry`] checked.
    pub fn install_prepared(&mut self, prepared: Arc<PreparedTheme>, confirmed: bool, cx: &mut Context<Self>) {
        let (lists, data) = (self.lists.clone(), self.data_paths.clone());
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { lists.install_prepared(&data, &prepared, confirmed) }).await;
            this.update(cx, |s, cx| s.installed(result, cx)).ok();
        })
        .detach();
    }

    /// Deletes the installed theme `id`; the app's own look first when it
    /// is the theme in use.
    pub fn remove_installed(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.prefs.active_theme.as_deref() == Some(id) {
            self.activate_theme(None, cx);
        }
        let (data, id) = (self.data_paths.clone(), id.to_owned());
        cx.spawn(async move |this, cx| {
            let removed = cx
                .background_spawn({
                    let id = id.clone();
                    async move { store::remove(&data, &id) }
                })
                .await;
            this.update(cx, |s, cx| {
                if let Err(e) = removed {
                    cx.emit(ThemeEvent::Notice(format!("The theme “{id}” could not be removed: {e}")));
                }
                s.refresh_lists(false, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Works on the theme folder `dir`: drawn at once and again each time it
    /// changes. `None` lets it go and goes back to the saved theme.
    pub fn link_dev_folder(&mut self, dir: Option<PathBuf>, cx: &mut Context<Self>) {
        match dir {
            Some(dir) => self.link_dev(dir, cx),
            None => {
                if self.dev_dir.is_none() {
                    return;
                }
                self.unlink_dev();
                let saved = self.prefs.active_theme.clone().filter(|_| !self.safe_mode);
                match saved.map(|id| load_installed(&self.data_paths, &id, &self.prefs.options_of(&id))) {
                    Some(Ok((pkg, resolved))) => self.apply(Some(pkg), Some(resolved), cx),
                    Some(Err(e)) => {
                        cx.emit(ThemeEvent::Notice(format!("The saved theme could not be read: {e}")));
                        self.apply(None, None, cx);
                    }
                    None => self.apply(None, None, cx),
                }
            }
        }
    }

    fn link_dev(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.unlink_dev();
        log::info!("working on the theme folder {}", dir.display());
        self.dev_dir = Some(dir.clone());
        self.reload_dev(cx);
        self.dev_watch = Some(DevWatch::start(dir, cx));
    }

    fn unlink_dev(&mut self) {
        self.dev_watch = None;
        self.dev_dir = None;
        self.dev_error = None;
    }

    /// Reads the theme folder being worked on again; when it does not read,
    /// its last good state stays and [`Self::dev_error`] says why.
    pub fn reload_dev(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.dev_dir.clone() else { return };
        match load_dev(&dir, &self.prefs) {
            Ok((pkg, resolved)) => {
                self.dev_error = None;
                log::info!("theme folder {}: {} {} drawn", dir.display(), resolved.id, resolved.version);
                self.apply(Some(pkg), Some(resolved), cx);
            }
            Err(e) => {
                log::warn!("theme folder {}: {e}", dir.display());
                self.dev_error = Some(e.to_string());
                cx.emit(ThemeEvent::Notice(format!("The theme folder does not read: {e}")));
                cx.emit(ThemeEvent::Changed);
                cx.notify();
            }
        }
    }

    /// Asks for the themes dialog.
    pub fn request_dialog(&mut self, req: ThemesRequest, cx: &mut Context<Self>) {
        cx.emit(ThemeEvent::OpenDialog(req));
    }

    /// Announces an appearance change made from the themes dialog (e.g.
    /// applying a theme's recommended look) so the Collection redraws.
    pub fn notify_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(ThemeEvent::Changed);
        cx.notify();
    }

    /// `pkg` resolved for what is saved for it, for a preview drawn with
    /// [`theme::drawn_as_theme`] (register its fonts with
    /// [`crate::assets::register_theme_fonts`] for them to show).
    pub fn preview_theme_in_memory(&self, pkg: &ThemePackage) -> Arc<ResolvedTheme> {
        let installed = store::root(&self.data_paths).join(pkg.id());
        let root = installed.is_dir().then_some(installed);
        let resolved = Arc::new(resolve(pkg, &self.prefs.options_of(pkg.id()), root));
        crate::assets::set_theme_icons(&resolved.sha256, &resolved.icons);
        resolved
    }
}

/// Watches a theme folder for changes (see [`ThemeService::link_dev_folder`]);
/// dropping it stops the watch.
struct DevWatch {
    stop: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for DevWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl DevWatch {
    fn start(dir: PathBuf, cx: &mut Context<ThemeService>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = unbounded::<()>();
        let thread_stop = stop.clone();
        let spawned = std::thread::Builder::new().name("theme-dev-watch".into()).spawn(move || watch_folder(&dir, &tx, &thread_stop));
        if let Err(e) = spawned {
            log::warn!("watching the theme folder: {e}");
        }
        let task = cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                if this.update(cx, |s, cx| s.reload_dev(cx)).is_err() {
                    break;
                }
            }
        });
        Self { stop, _task: task }
    }
}

/// The newest change under `dir` (files and folders), to notice a change
/// where the folder's events do not come.
fn newest_change(dir: &Path) -> Option<SystemTime> {
    let mut newest = std::fs::metadata(dir).and_then(|m| m.modified()).ok();
    let mut stack = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            seen += 1;
            if seen > 2048 {
                return newest;
            }
            let Ok(meta) = e.metadata() else { continue };
            if let Ok(m) = meta.modified() {
                newest = newest.max(Some(m));
            }
            if meta.is_dir() {
                stack.push(e.path());
            }
        }
    }
    newest
}

/// Sends on `tx` each time something under `dir` changes (once things
/// settle), until `stop` or the receiver is gone. Polls the folder where
/// its events do not come (a Flatpak, a watch refused).
fn watch_folder(dir: &Path, tx: &UnboundedSender<()>, stop: &AtomicBool) {
    use notify::{RecursiveMode, Watcher};
    let alive = || !stop.load(Ordering::Relaxed) && !tx.is_closed();
    let (events_tx, events) = std::sync::mpsc::channel();
    let watcher = if heronite_platform::flatpak::active() {
        None
    } else {
        match notify::recommended_watcher(events_tx) {
            Ok(mut w) => match w.watch(dir, RecursiveMode::Recursive) {
                Ok(()) => Some(w),
                Err(e) => {
                    log::info!("watching the theme folder {}: {e}; looking at it every second", dir.display());
                    None
                }
            },
            Err(e) => {
                log::info!("watching the theme folder: {e}; looking at it every second");
                None
            }
        }
    };
    if let Some(_watcher) = watcher {
        while alive() {
            match events.recv_timeout(DEV_POLL) {
                Ok(Ok(ev)) if matches!(ev.kind, notify::EventKind::Access(_)) => {}
                Ok(_) => {
                    while events.recv_timeout(DEV_SETTLE).is_ok() {}
                    if tx.unbounded_send(()).is_err() {
                        return;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
        return;
    }
    let mut last = newest_change(dir);
    while alive() {
        std::thread::sleep(DEV_POLL);
        let now = newest_change(dir);
        if now != last {
            last = now;
            if tx.unbounded_send(()).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's own `test` macro would shadow `#[test]`.
    use std::path::{Path, PathBuf};

    use heronite_themes::lists::{self as theme_lists, ListLocation};
    use heronite_themes::{InstalledTheme, ThemeListCopy, HERONITE_THEMES_LIST};

    use super::{offers_of, own_list, ThemeOfferState};

    #[test]
    fn the_own_list() {
        let env = Some("https://example.org/themes.json".to_owned());
        assert_eq!(own_list(true, env, None).key(), "https://example.org/themes.json");
        let index = PathBuf::from("/repo/extensions/themes/index.json");
        assert_eq!(own_list(true, None, Some(index.clone())), ListLocation::File(index.clone()));
        assert_eq!(own_list(false, None, Some(index)).key(), HERONITE_THEMES_LIST);
    }

    #[test]
    fn offers_say_what_is_installed() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/themes/tests/fixtures/showcase/index.json");
        let Ok((_, index)) = theme_lists::read_list_file(&dir) else { return };
        let Some(first) = index.entries.first().cloned() else { return };
        let copy = ThemeListCopy { url: "list".into(), builtin: true, index: Some(index), read_at: None, error: None };
        let installed = |version: &str| InstalledTheme {
            id: first.id.clone(),
            dir: PathBuf::new(),
            name: first.name.clone(),
            version: version.to_owned(),
            record: None,
            error: None,
        };
        let state = |installed: &[InstalledTheme]| {
            offers_of(std::slice::from_ref(&copy), installed).into_iter().find(|o| o.entry.id == first.id).unwrap().state
        };
        assert_eq!(state(&[]), ThemeOfferState::New);
        assert_eq!(state(&[installed(&first.version.to_string())]), ThemeOfferState::Installed);
        assert_eq!(state(&[installed("0.0.1")]), ThemeOfferState::Update("0.0.1".into()));
    }
}
