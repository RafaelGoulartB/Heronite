pub mod changelog;
mod debug;
pub mod notes;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui_kit::*;
use heronite_data::AppPaths;
use heronite_i18n::{n_, tr};
use heronite_update::{
    Asset, Fetched, History, InstallError, Package, Prefs, Progress, Release, ReleaseNotes, Target, Unsupported, Version,
};
#[cfg(windows)]
use heronite_update::{Installer, Portable, WindowsAsset};

const FIRST_CHECK: Duration = Duration::from_secs(3);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
/// A start this soon after the last check waits for the next period instead.
const RECHECK_AFTER: Duration = Duration::from_secs(30 * 60);
/// Notes that take longer than this after the start do not open by themselves.
const ARRIVAL_WAIT: Duration = Duration::from_secs(10);
/// What an AUR copy shows for a new version, instead of the Update button.
pub const AUR_UPDATE: &str = n_!("Update with your AUR helper, for example yay -Syu");
/// What Scoop's copy shows for a new version, instead of the Update button.
pub const SCOOP_UPDATE: &str = n_!("Update with Scoop: scoop update heronite");
/// What the COPR's copy shows for a new version, instead of the Update button.
pub const COPR_UPDATE: &str = n_!("Update with dnf: sudo dnf upgrade");
/// [`COPR_UPDATE`] on Fedora's atomic desktops (Silverblue, Kinoite, Bazzite).
pub const COPR_OSTREE_UPDATE: &str = n_!("Update with rpm-ostree: rpm-ostree upgrade");
/// What the Nix flake's copy shows for a new version, instead of the Update button.
pub const NIX_UPDATE: &str = n_!("Update through Nix, for example nix flake update");
/// What a distro's own package shows for a new version, instead of the Update button.
pub const DISTRO_UPDATE: &str = n_!("Update with your distro's package manager");

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Checking,
    UpToDate,
    /// [`Updater::release`] is newer than this build.
    Available,
    Downloading(Progress),
    /// The package manager is installing the downloaded package.
    Installing,
    /// The new version is in place; it runs from the next start.
    Ready,
    CheckFailed(String),
    InstallFailed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Banner {
    Available,
    Downloading,
    Ready,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Method {
    #[cfg_attr(windows, allow(dead_code))]
    AppImage(Target),
    /// Our system package; `exe` is this binary, read at start (once the package manager replaced it, `/proc/self/exe` names a deleted file).
    Package { kind: Package, exe: PathBuf },
    #[cfg(windows)]
    Installer(Installer),
    #[cfg(windows)]
    Portable(Portable),
}

impl Method {
    /// A copy installed by Scoop, else by our setup, else a portable one (the setup owns the files it installed, even next to a portable marker; Scoop's manifest takes that marker out, but an older copy of it may still have one).
    #[cfg(windows)]
    fn detect() -> Result<Self, Unsupported> {
        let exe = std::env::current_exe().map_err(|_| Unsupported::NotAppImage)?;
        if heronite_platform::scoop::installed(&exe) {
            return Ok(Method::Package { kind: Package::Scoop, exe });
        }
        if let Some(installer) = Installer::detect(&exe) {
            return Ok(Method::Installer(installer));
        }
        let root = heronite_platform::dirs::portable_root().ok_or(Unsupported::NotAppImage)?;
        Portable::detect(root, exe).map(Method::Portable)
    }

    #[cfg(not(windows))]
    fn detect() -> Result<Self, Unsupported> {
        if heronite_platform::flatpak::active() {
            return Err(Unsupported::Flatpak);
        }
        // Not `$APPIMAGE` as is: it may be another AppImage's, inherited.
        match Target::detect(crate::system::own_exe::own_appimage().map(Into::into)) {
            Ok(t) => Ok(Method::AppImage(t)),
            Err(Unsupported::NotAppImage) => {
                let exe = std::env::current_exe().map_err(|_| Unsupported::NotAppImage)?;
                let kind = Package::detect(&exe).ok_or(Unsupported::NotAppImage)?;
                Ok(Method::Package { kind, exe })
            }
            Err(e) => Err(e),
        }
    }

    /// The release can be downloaded and installed this way (never the AUR's package, Scoop's, the COPR's, Nix's nor a distro's: they have no release file).
    fn can_install(&self, release: &Release) -> bool {
        match self {
            Method::AppImage(_) => release.installable(),
            Method::Package { kind, .. } => release.package_proof(*kind).is_some(),
            #[cfg(windows)]
            Method::Installer(_) => release.windows_proof(WindowsAsset::Setup).is_some(),
            #[cfg(windows)]
            Method::Portable(_) => release.windows_proof(WindowsAsset::Portable).is_some(),
        }
    }

    fn executable(&self) -> PathBuf {
        match self {
            Method::AppImage(t) => t.appimage.clone(),
            Method::Package { exe, .. } => exe.clone(),
            #[cfg(windows)]
            Method::Installer(i) => i.exe.clone(),
            #[cfg(windows)]
            Method::Portable(p) => p.exe.clone(),
        }
    }
}

enum Step {
    Progress(Progress),
    Installing,
}

pub struct Updater {
    app: AppPaths,
    prefs: Prefs,
    method: Result<Method, Unsupported>,
    current: Version,
    phase: Phase,
    /// The newest release when it is newer than this build.
    release: Option<Release>,
    /// Version whose banner was closed in this session.
    dismissed: Option<String>,
    /// Version already announced by a desktop notification.
    notified: Option<String>,
    /// The downloaded package, while it waits for or failed its install (on Windows the setup, until the app quits).
    downloaded: Option<PathBuf>,
    cancel: Option<Arc<AtomicBool>>,
    job: Option<Task<()>>,
    timer: Option<Task<()>>,
    api_url: String,
    /// The version that ran here before this one.
    from: Option<Version>,
    /// The notes of this version, on its first start.
    whats_new: Option<ReleaseNotes>,
    /// This is its first start and its notes were not seen yet.
    arriving: bool,
    /// How many times the switches were saved, and the last one written.
    saves: (u64, Arc<Mutex<u64>>),
    /// `HERONITE_DEBUG_UPDATE`: made-up states, no requests or writes.
    debug: bool,
    /// `HERONITE_DEBUG_UPDATE=simulate`: Update and Restart are faked.
    simulate: bool,
}

struct UpdaterGlobal(Entity<Updater>);
impl Global for UpdaterGlobal {}

/// Creates the service (once) and schedules the automatic checks.
pub fn init(cx: &mut App, app: AppPaths) -> Entity<Updater> {
    if let Some(g) = cx.try_global::<UpdaterGlobal>() {
        return g.0.clone();
    }
    let entity = cx.new(|cx| Updater::new(app, cx));
    cx.set_global(UpdaterGlobal(entity.clone()));
    entity
}

pub fn get(cx: &App) -> Option<Entity<Updater>> {
    cx.try_global::<UpdaterGlobal>().map(|g| g.0.clone())
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Opens `url` in the browser.
pub fn open_page(url: &str) {
    if let Err(e) = heronite_platform::shell::open(url) {
        log::warn!("opening {url}: {e}");
    }
}

/// `14.7 MiB`.
pub fn size_text(bytes: u64) -> String {
    crate::services::widgets::fmt_mib(bytes as f64 / 1_048_576.)
}

/// `6.1 MiB of 14.7 MiB · 2.3 MiB/s`.
pub fn progress_text(p: &Progress) -> String {
    let mut text = if p.total > 0 {
        tr!("{done} of {total}", done = size_text(p.downloaded), total = size_text(p.total))
    } else {
        size_text(p.downloaded)
    };
    if p.bytes_per_sec > 0. {
        text.push_str(&format!(" \u{b7} {}/s", size_text(p.bytes_per_sec as u64)));
    }
    text
}

/// "just now", "5 min ago", "3 h ago", "2 days ago".
pub fn ago_text(unix_secs: u64) -> String {
    let secs = now_secs().saturating_sub(unix_secs);
    match secs {
        0..=59 => tr!("just now").into(),
        60..=3599 => tr!("{n} min ago", n = secs / 60),
        3600..=86_399 => tr!("{n} h ago", n = secs / 3600),
        _ if secs < 2 * 86_400 => tr!("yesterday").into(),
        _ => tr!("{n} days ago", n = secs / 86_400),
    }
}

impl Updater {
    fn new(app: AppPaths, cx: &mut Context<Self>) -> Self {
        let prefs = Prefs::load(&app.update_state());
        let method = Method::detect();
        match &method {
            Ok(Method::AppImage(t)) => {
                log::info!("running from {}: updates can be installed", t.appimage.display());
                // A download cut short by a quit or a crash.
                let t = t.clone();
                cx.background_spawn(async move { t.sweep_staging() }).detach();
            }
            #[cfg(windows)]
            Ok(Method::Installer(i)) => {
                log::info!("installed by the setup in {}: updates run the new setup as the app quits", i.exe.display());
                // Setups of earlier updates.
                let dir = Self::downloads_dir(&app);
                cx.background_spawn(async move {
                    let _ = std::fs::remove_dir_all(dir);
                })
                .detach();
            }
            #[cfg(windows)]
            Ok(Method::Portable(p)) => {
                log::info!("portable copy in {}: updates are swapped in place", p.root.display());
                // An unfinished update and the files the last one replaced (the previous process may still be exiting: it waits a bit).
                let p = p.clone();
                let _ = std::thread::Builder::new().name("update-sweep".into()).spawn(move || p.sweep());
            }
            Ok(Method::Package { kind, .. }) if kind.managed() => {
                log::info!("installed with {}: updates are only announced, its package manager installs them", kind.label());
            }
            Ok(Method::Package { kind, .. }) => {
                log::info!("installed from a {} package: updates go through its package manager", kind.label());
                // Packages of earlier updates (installed or not).
                let dir = Self::downloads_dir(&app);
                cx.background_spawn(async move {
                    let _ = std::fs::remove_dir_all(dir);
                })
                .detach();
            }
            Err(Unsupported::NotAppImage) => {}
            Err(Unsupported::Flatpak) => log::info!("running as a Flatpak: updates go through Flatpak"),
            Err(why) => log::info!("updates cannot be installed in place: {why}"),
        }
        let mut this = Self {
            app,
            prefs,
            method,
            current: Version::current(),
            phase: Phase::Idle,
            release: None,
            dismissed: None,
            notified: None,
            downloaded: None,
            cancel: None,
            job: None,
            timer: None,
            api_url: crate::env::value("HERONITE_UPDATE_API").unwrap_or_else(|| heronite_update::LATEST_API.to_string()),
            from: None,
            whats_new: None,
            arriving: false,
            saves: Default::default(),
            debug: false,
            simulate: false,
        };
        if let Some(state) = crate::env::value("HERONITE_DEBUG_UPDATE") {
            this.debug_state(&state, cx);
            return this;
        }
        // Written by earlier starts only: not there yet when Heronite is new here.
        let used_before = [this.app.update_state(), this.app.onboarding()].iter().any(|p| p.exists());
        this.arrive(used_before, cx);
        this.schedule(cx);
        this
    }

    /// A "What's new" waits for the Collection.
    pub fn has_whats_new(&self) -> bool {
        self.whats_new.is_some()
    }

    /// The notes "What's new" opens with now (once).
    pub fn take_whats_new(&mut self, cx: &mut Context<Self>) -> Option<ReleaseNotes> {
        let notes = self.whats_new.take()?;
        self.settle(cx);
        Some(notes)
    }

    /// The notes of this version are on screen: they need not open by themselves any more.
    pub fn whats_new_seen(&mut self, cx: &mut Context<Self>) {
        if self.arriving {
            self.settle(cx);
        }
    }

    /// Heronite may look for versions and their notes without being asked to.
    pub fn may_ask(&self) -> bool {
        self.prefs.auto_check && !crate::env::flag("HERONITE_NO_UPDATE_CHECK")
    }

    /// Finds out whether this is the first start of a new version, whatever updated it: this app, a package manager or the user.
    fn arrive(&mut self, used_before: bool, cx: &mut Context<Self>) {
        match arrival(&self.prefs, &self.current, used_before) {
            Arrival::Same => self.from = self.prefs.updated_from.as_deref().and_then(Version::parse),
            Arrival::Quiet => self.settle(cx),
            Arrival::New(from) => {
                self.from = from;
                self.arriving = true;
                let running = self.current.to_string();
                self.whats_new = self.prefs.latest.as_ref().filter(|r| r.version == running).map(Into::into);
                if self.whats_new.is_some() {
                    return;
                }
                if !self.may_ask() {
                    self.settle(cx);
                    return;
                }
                let (asked, job) = (Instant::now(), self.history(true, cx));
                cx.spawn(async move |this, cx| {
                    let result = job.await;
                    let answered = result.is_ok();
                    let (Ok(history) | Err(history)) = result;
                    let notes = history.releases.into_iter().find(|r| r.version == running);
                    this.update(cx, |u, cx| match notes {
                        // Opened by hand in the meantime.
                        _ if !u.arriving => {}
                        // Later, it would get in the way of what is being done: the next start has them at once.
                        Some(_) if asked.elapsed() > ARRIVAL_WAIT => {}
                        Some(notes) => {
                            u.whats_new = Some(notes);
                            cx.notify();
                        }
                        // A build with a version of its own has no notes; without an answer, the next start asks again.
                        None if answered => u.settle(cx),
                        None => {}
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// This version's notes were seen, or there are none: they do not open by themselves again.
    fn settle(&mut self, cx: &mut Context<Self>) {
        self.arriving = false;
        self.whats_new = None;
        self.prefs.last_run = Some(self.current.to_string());
        self.prefs.updated_from = self.from.as_ref().map(Version::to_string);
        self.save_prefs(cx);
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    pub fn release(&self) -> Option<&Release> {
        self.release.as_ref()
    }

    pub fn current(&self) -> &Version {
        &self.current
    }

    /// The version that ran here before this one, when it is known.
    pub fn updated_from(&self) -> Option<Version> {
        self.from.clone().filter(|v| v < &self.current)
    }

    /// The notes of every release: the stored ones when they are recent, else GitHub's (`Err`: the stored ones, whatever their age). `ask`: GitHub may be asked.
    pub fn history(&self, ask: bool, cx: &App) -> Task<Result<History, History>> {
        if self.debug {
            return Task::ready(Ok(debug::history(&self.current)));
        }
        let (path, current) = (self.app.release_notes(), self.current.clone());
        let (latest, checked) = (self.prefs.latest.as_ref().map(ReleaseNotes::from), self.prefs.last_check.unwrap_or(0));
        cx.background_spawn(async move {
            let mut stored = History::load(&path);
            // What the update check read may be older than the list, whose notes were edited since.
            if let Some(r) = latest.filter(|r| checked > stored.fetched_at || !stored.releases.iter().any(|s| s.version == r.version)) {
                stored.merge([r]);
            }
            if stored.is_fresh(now_secs(), &current) {
                return Ok(stored);
            }
            if !ask {
                return Err(stored);
            }
            // `HERONITE_RELEASES_API=<url>`: another list (tests with a local server).
            let api = crate::env::value("HERONITE_RELEASES_API").unwrap_or_else(|| heronite_update::RELEASES_API.to_string());
            match heronite_update::history::fetch(&api) {
                Ok(releases) => {
                    let history = History { fetched_at: now_secs(), releases };
                    if let Err(e) = history.save(&path) {
                        log::warn!("could not keep the release notes: {e:#}");
                    }
                    Ok(history)
                }
                Err(e) => {
                    log::warn!("could not read the release notes: {e:#}");
                    Err(stored)
                }
            }
        })
    }

    pub fn prefs(&self) -> &Prefs {
        &self.prefs
    }

    /// Why this build cannot install updates by itself (`None` = it can).
    pub fn unsupported(&self) -> Option<&Unsupported> {
        self.method.as_ref().err()
    }

    /// The package format this copy was installed from.
    pub fn package(&self) -> Option<Package> {
        match &self.method {
            Ok(Method::Package { kind, .. }) => Some(*kind),
            _ => None,
        }
    }

    /// How to update a copy whose own package manager installs updates (the AUR, Scoop, the COPR, Nix, a distro), shown instead of the Update button; `None` when Heronite installs them or sends people to the release page.
    pub fn manager_update(&self) -> Option<&'static str> {
        match self.package()? {
            Package::Aur => Some(AUR_UPDATE),
            Package::Scoop => Some(SCOOP_UPDATE),
            Package::Copr if heronite_update::package::ostree_booted() => Some(COPR_OSTREE_UPDATE),
            Package::Copr => Some(COPR_UPDATE),
            Package::Nix => Some(NIX_UPDATE),
            Package::Distro => Some(DISTRO_UPDATE),
            _ => None,
        }
    }

    #[cfg(windows)]
    fn windows_asset(&self) -> Option<WindowsAsset> {
        match &self.method {
            Ok(Method::Installer(_)) => Some(WindowsAsset::Setup),
            Ok(Method::Portable(_)) => Some(WindowsAsset::Portable),
            _ => None,
        }
    }

    /// The file an update downloads (the AppImage, this format's package, the Windows setup or portable zip).
    pub fn download_asset(&self) -> Option<&Asset> {
        let release = self.release.as_ref()?;
        #[cfg(windows)]
        if let Some(kind) = self.windows_asset() {
            return release.windows_asset(kind);
        }
        match &self.method {
            Ok(Method::Package { kind, .. }) => release.package(*kind),
            _ => release.appimage.as_ref(),
        }
    }

    /// The release can be downloaded and installed from here.
    pub fn can_install(&self) -> bool {
        let Some(release) = &self.release else { return false };
        self.method.as_ref().is_ok_and(|m| m.can_install(release))
    }

    /// Updates may install without a click (not packages: they ask for a password).
    pub fn can_auto_install(&self) -> bool {
        match &self.method {
            Ok(Method::AppImage(_)) => true,
            #[cfg(windows)]
            Ok(Method::Installer(_) | Method::Portable(_)) => true,
            _ => false,
        }
    }

    /// A ready update installs when the app quits (the Windows setup) instead of being in place already.
    pub fn installs_on_quit(&self) -> bool {
        #[cfg(windows)]
        if let Ok(Method::Installer(_)) = &self.method {
            return true;
        }
        false
    }

    /// The terminal command for a downloaded package whose install failed.
    pub fn manual_command(&self) -> Option<String> {
        let file = self.downloaded.as_ref()?;
        Some(self.package()?.install_command(&file.display().to_string()))
    }

    fn downloads_dir(app: &AppPaths) -> PathBuf {
        app.cache.join("updates")
    }

    /// The release on offer was skipped with "Skip this version".
    pub fn skipped(&self) -> bool {
        self.release.as_ref().is_some_and(|r| self.prefs.skipped_version.as_deref() == Some(r.version.as_str()))
    }

    pub fn last_check(&self) -> Option<u64> {
        self.prefs.last_check
    }

    pub fn banner(&self) -> Option<Banner> {
        let version = self.release.as_ref().map(|r| r.version.as_str());
        let closed = version.is_some() && self.dismissed.as_deref() == version;
        match &self.phase {
            Phase::Available if !closed && !self.skipped() => Some(Banner::Available),
            Phase::Downloading(_) | Phase::Installing => Some(Banner::Downloading),
            Phase::Ready if !closed => Some(Banner::Ready),
            Phase::InstallFailed(_) if !closed => Some(Banner::Failed),
            _ => None,
        }
    }

    fn busy(&self) -> bool {
        matches!(self.phase, Phase::Checking | Phase::Downloading(_) | Phase::Installing)
    }

    fn auto_checks(&self) -> bool {
        self.prefs.auto_check && self.method.is_ok() && !crate::env::flag("HERONITE_NO_UPDATE_CHECK")
    }

    /// (Re)arms the automatic checks from the current switches.
    fn schedule(&mut self, cx: &mut Context<Self>) {
        self.timer = None;
        if !self.auto_checks() {
            return;
        }
        let since_last = self.prefs.last_check.map(|t| Duration::from_secs(now_secs().saturating_sub(t)));
        let first = match since_last {
            Some(age) if age < RECHECK_AFTER => CHECK_EVERY.saturating_sub(age).max(FIRST_CHECK),
            _ => FIRST_CHECK,
        };
        // What the last check found is offered at once, without a request.
        self.adopt_stored();
        self.timer = Some(cx.spawn(async move |this, cx| {
            let mut wait = first;
            loop {
                cx.background_executor().timer(wait).await;
                if this.update(cx, |u, cx| u.check(false, cx)).is_err() {
                    break;
                }
                wait = CHECK_EVERY;
            }
        }));
    }

    /// Shows the release stored by the last check when it is still newer.
    fn adopt_stored(&mut self) {
        if self.phase != Phase::Idle {
            return;
        }
        if let Some(r) = self.prefs.latest.clone().filter(|r| r.is_newer_than(&self.current)) {
            self.release = Some(r);
            self.phase = Phase::Available;
        }
    }

    pub fn check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.busy() || self.phase == Phase::Ready || self.debug {
            return;
        }
        let previous = std::mem::replace(&mut self.phase, Phase::Checking);
        cx.notify();
        let api = self.api_url.clone();
        let etag = if manual { None } else { self.prefs.etag.clone() };
        let job = cx.background_spawn(async move { heronite_update::release::fetch_latest(&api, etag.as_deref()) });
        self.job = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |u, cx| u.check_finished(result, previous, manual, cx)).ok();
        }));
    }

    fn check_finished(&mut self, result: anyhow::Result<Fetched>, previous: Phase, manual: bool, cx: &mut Context<Self>) {
        self.job = None;
        let latest = match result {
            Ok(Fetched::NotModified) => self.prefs.latest.clone(),
            Ok(Fetched::Latest { release, etag }) => {
                self.prefs.etag = etag;
                self.prefs.latest = Some((*release).clone());
                Some(*release)
            }
            Err(e) => {
                log::warn!("update check failed: {e:#}");
                self.phase = if manual { Phase::CheckFailed(format!("{e:#}")) } else { previous };
                cx.notify();
                return;
            }
        };
        self.prefs.last_check = Some(now_secs());
        self.save_prefs(cx);
        match latest.filter(|r| r.is_newer_than(&self.current)) {
            Some(release) => {
                log::info!("Heronite {} is available (this is {})", release.version, self.current);
                self.release = Some(release);
                self.phase = Phase::Available;
                if manual {
                    // Asked for: show it even if it was skipped or closed.
                    self.dismissed = None;
                }
                if self.prefs.auto_install && self.can_auto_install() && self.can_install() && !self.skipped() {
                    self.install(cx);
                    return;
                }
                self.notify_hidden(cx);
            }
            None => {
                self.release = None;
                self.phase = Phase::UpToDate;
            }
        }
        cx.notify();
    }

    /// With the window closed to the tray nobody sees the banner: tell the desktop once per version.
    fn notify_hidden(&mut self, cx: &App) {
        let Some(r) = &self.release else { return };
        if crate::system::has_window(cx) || self.skipped() || self.notified.as_deref() == Some(r.version.as_str()) {
            return;
        }
        self.notified = Some(r.version.clone());
        let how = match self.manager_update() {
            Some(how) => tr(how),
            None => tr!("Open Heronite to update."),
        };
        crate::system::notify::send(tr!("Heronite {version} is available", version = r.version), how);
    }

    /// Downloads the release and installs it ([`Method`]).
    pub fn install(&mut self, cx: &mut Context<Self>) {
        if self.busy() || !self.can_install() {
            return;
        }
        if self.debug {
            if self.simulate {
                self.debug_install(cx);
            }
            return;
        }
        let (Ok(method), Some(release)) = (self.method.clone(), self.release.clone()) else { return };
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        self.phase = Phase::Downloading(Progress::default());
        self.downloaded = None;
        cx.notify();
        let (tx, mut rx) = unbounded::<Step>();
        let dir = Self::downloads_dir(&self.app);
        // The result, and the downloaded package when its install failed (or the Windows setup, which runs as the app quits).
        let key = debug::public_key();
        let job = cx.background_spawn(async move {
            let key = key.as_str();
            let mut progress = |p| {
                let _ = tx.unbounded_send(Step::Progress(p));
            };
            match method {
                Method::AppImage(target) => {
                    log::info!("downloading Heronite {} into {}", release.version, target.appimage.display());
                    (heronite_update::install::install(&release, &target, key, &cancel, &mut progress), None)
                }
                #[cfg(windows)]
                Method::Installer(_) => {
                    log::info!("downloading the setup of Heronite {} into {}", release.version, dir.display());
                    match Installer::download(&release, &dir.join(&release.version), key, &cancel, &mut progress) {
                        // Kept: it runs as the app quits.
                        Ok(setup) => (Ok(()), Some(setup)),
                        Err(e) => (Err(e), None),
                    }
                }
                #[cfg(windows)]
                Method::Portable(copy) => {
                    log::info!("downloading Heronite {} into {}", release.version, copy.root.display());
                    (heronite_update::portable::install(&release, &copy, key, &cancel, &mut progress), None)
                }
                Method::Package { kind, .. } => {
                    let (Some(asset), Some(proof)) = (release.package(kind), release.package_proof(kind)) else {
                        return (Err(InstallError::Failed(tr!("This release has no signed package for this system").into())), None);
                    };
                    log::info!("downloading {} into {}", asset.name, dir.display());
                    let file =
                        match heronite_update::install::download_signed(asset, &proof, &release.version, &dir, key, &cancel, &mut progress)
                        {
                            Ok(file) => file,
                            Err(e) => return (Err(e), None),
                        };
                    let _ = tx.unbounded_send(Step::Installing);
                    log::info!("installing {} with the package manager", file.display());
                    match kind.install(&file) {
                        Ok(()) => {
                            let _ = std::fs::remove_file(&file);
                            (Ok(()), None)
                        }
                        Err(e) => (Err(e), Some(file)),
                    }
                }
            }
        });
        self.job = Some(cx.spawn(async move |this, cx| {
            // Ends when the job drops its sender.
            while let Some(mut step) = rx.next().await {
                while let Ok(newer) = rx.try_recv() {
                    step = newer;
                }
                let alive = this.update(cx, |u, cx| {
                    match step {
                        Step::Progress(p) if matches!(u.phase, Phase::Downloading(_)) => u.phase = Phase::Downloading(p),
                        Step::Installing => u.phase = Phase::Installing,
                        Step::Progress(_) => {}
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
            let (result, kept) = job.await;
            this.update(cx, |u, cx| {
                u.downloaded = kept;
                u.install_finished(result, cx)
            })
            .ok();
        }));
    }

    fn install_finished(&mut self, result: Result<(), InstallError>, cx: &mut Context<Self>) {
        self.job = None;
        self.cancel = None;
        let version = self.release.as_ref().map(|r| r.version.clone()).unwrap_or_default();
        self.phase = match result {
            Ok(()) if self.installs_on_quit() => {
                log::info!("the setup of Heronite {version} is downloaded; it runs when the app quits");
                self.setup_on_quit();
                if !crate::system::has_window(cx) {
                    crate::system::notify::send(
                        tr!("Heronite {version} is ready to install", version),
                        tr!("It installs when you quit Heronite."),
                    );
                }
                Phase::Ready
            }
            Ok(()) => {
                log::info!("Heronite {version} is installed; it runs from the next start");
                if !crate::system::has_window(cx) {
                    crate::system::notify::send(
                        tr!("Heronite {version} is installed", version),
                        tr!("It starts the next time you open Heronite."),
                    );
                }
                Phase::Ready
            }
            Err(InstallError::Cancelled) => {
                log::info!("update to {version} cancelled");
                Phase::Available
            }
            Err(InstallError::Failed(e)) => {
                log::error!("update to {version} failed: {e}");
                Phase::InstallFailed(e)
            }
        };
        self.dismissed = None;
        if self.phase == Phase::Ready && crate::env::flag("HERONITE_DEBUG_UPDATE_RESTART") {
            self.restart(cx);
        }
        cx.notify();
    }

    /// The downloaded Windows setup runs once the app has quit: it waits for this process to end, installs silently and, after a restart, starts the new version itself.
    fn setup_on_quit(&self) {
        #[cfg(windows)]
        if let Some(setup) = self.downloaded.clone() {
            let log = self.app.cache.join("update-setup.log");
            crate::system::run_on_quit(Some(Box::new(move |relaunch| match Installer::run_setup(&setup, relaunch, Some(&log)) {
                Ok(pid) => {
                    log::info!("started the setup {} (pid {pid}, log {})", setup.display(), log.display());
                    relaunch
                }
                Err(e) => {
                    log::error!("could not start the setup {}: {e}", setup.display());
                    false
                }
            })));
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::Relaxed);
        }
        if self.debug {
            self.job = None;
            self.phase = Phase::Available;
        }
        cx.notify();
    }

    /// "Ignore" or "Later": hides the banner of this version for this session.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.dismissed = self.release.as_ref().map(|r| r.version.clone());
        if matches!(self.phase, Phase::InstallFailed(_)) {
            self.phase = Phase::Available;
        }
        cx.notify();
    }

    /// "Skip this version" (or undo it): no banner nor notification for it.
    pub fn set_skipped(&mut self, skip: bool, cx: &mut Context<Self>) {
        self.prefs.skipped_version = if skip { self.release.as_ref().map(|r| r.version.clone()) } else { None };
        self.save_prefs(cx);
        cx.notify();
    }

    pub fn set_auto_check(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.auto_check = on;
        self.save_prefs(cx);
        self.schedule(cx);
        cx.notify();
    }

    pub fn set_auto_install(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.auto_install = on;
        self.save_prefs(cx);
        if on && self.phase == Phase::Available && self.can_auto_install() && self.can_install() && !self.skipped() {
            self.install(cx);
        }
        cx.notify();
    }

    /// Restarts into the new version (when no game or post-game work keeps the app; see [`crate::system::restart_blocker`]).
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if self.phase != Phase::Ready {
            return;
        }
        if self.debug {
            if self.simulate {
                self.debug_restart(cx);
            }
            return;
        }
        let Ok(method) = &self.method else { return };
        let exe = method.executable();
        cx.defer(move |cx| crate::system::restart_into(exe, cx));
    }

    fn save_prefs(&mut self, cx: &mut Context<Self>) {
        if self.debug {
            return;
        }
        self.saves.0 += 1;
        let (number, written) = (self.saves.0, self.saves.1.clone());
        let (prefs, path) = (self.prefs.clone(), self.app.update_state());
        cx.background_spawn(async move {
            if let Err(e) = write_in_order(&written, number, || prefs.save(&path)) {
                log::warn!("could not save the update settings: {e:#}");
            }
        })
        .detach();
    }
}

/// Runs `write`, the save `number`, unless a later one is written already: saves run on several threads, and an old one that ends last would bring back what it held.
fn write_in_order(written: &Mutex<u64>, number: u64, write: impl FnOnce() -> anyhow::Result<()>) -> anyhow::Result<()> {
    let mut last = written.lock().unwrap_or_else(|e| e.into_inner());
    if number < *last {
        return Ok(());
    }
    write()?;
    *last = number;
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Arrival {
    /// The version that ran last time.
    Same,
    /// Another one with nothing to say: Heronite is new here, or went back to an older version.
    Quiet,
    /// The first start of a newer version, after this one when that is known.
    New(Option<Version>),
}

/// What this start is. `used_before`: Heronite ran here already, maybe in a version that did not write [`Prefs::last_run`].
fn arrival(prefs: &Prefs, current: &Version, used_before: bool) -> Arrival {
    match prefs.last_run.as_deref().and_then(Version::parse) {
        Some(last) if last == *current => Arrival::Same,
        Some(last) if last > *current => Arrival::Quiet,
        Some(last) => Arrival::New(Some(last)),
        None if used_before => Arrival::New(None),
        None => Arrival::Quiet,
    }
}

#[cfg(test)]
mod tests {
    use super::{arrival, write_in_order, Arrival, Method};
    use heronite_update::{Asset, Checksums, Package, Prefs, Release, Version};

    fn release(version: &str) -> Release {
        Release {
            version: version.into(),
            name: String::new(),
            notes: "### Fixes\n- A fix".into(),
            page_url: String::new(),
            published_at: String::new(),
            appimage: None,
            signature: None,
            packages: Vec::new(),
            windows: Vec::new(),
            checksums: None,
        }
    }

    fn asset(name: &str) -> Asset {
        Asset { name: name.into(), url: format!("https://dl/{name}"), size: 1 }
    }

    fn signed_release() -> Release {
        Release {
            packages: ["heronite_1.2.0-1_amd64.deb", "heronite-1.2.0-1.x86_64.rpm", "heronite-1.2.0-1-x86_64.pkg.tar.zst"]
                .map(asset)
                .to_vec(),
            checksums: Some(Checksums { list: asset("SHA256SUMS"), signature: asset("SHA256SUMS.minisig") }),
            ..release("1.2.0")
        }
    }

    #[test]
    fn an_older_save_that_ends_last_is_left_out() {
        let (written, mut file) = (std::sync::Mutex::new(0), Vec::new());
        for number in [1, 3, 2, 4] {
            write_in_order(&written, number, || {
                file.push(number);
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(file, [1, 3, 4]);
    }

    fn package(kind: Package) -> Method {
        Method::Package { kind, exe: "/usr/bin/heronite-rs".into() }
    }

    #[test]
    fn the_aur_copy_is_told_of_updates_but_never_installs_them() {
        let r = signed_release();
        if heronite_update::release::ARCH == "x86_64" {
            assert!(package(Package::Deb).can_install(&r));
            assert!(package(Package::Rpm).can_install(&r));
            assert!(package(Package::Arch).can_install(&r), "our Arch package replaces itself");
        }
        assert!(!package(Package::Aur).can_install(&r), "heronite-bin conflicts with our Arch package");
        assert!(!package(Package::Aur).can_install(&Release { packages: Vec::new(), ..r.clone() }));
        assert!(!package(Package::Scoop).can_install(&r), "Scoop owns its copy's files");
        assert!(!package(Package::Copr).can_install(&r), "dnf updates it from the COPR, not from the release's .rpm");
        assert!(!package(Package::Nix).can_install(&r), "Nix builds it into its read-only store");
        assert!(!package(Package::Distro).can_install(&r), "the distro's package manager owns its files");
    }

    #[test]
    fn the_first_start_of_a_newer_version_shows_its_notes_whatever_installed_it() {
        let v = |s| Version::parse(s).unwrap();
        let of = |last: Option<&str>, current, used| {
            arrival(&Prefs { last_run: last.map(str::to_owned), ..Default::default() }, &v(current), used)
        };
        assert_eq!(of(Some("2.5.0"), "2.6.0", true), Arrival::New(Some(v("2.5.0"))));
        assert_eq!(of(Some("2.6.0"), "2.6.0", true), Arrival::Same, "only once");
        assert_eq!(of(Some("2.6.0"), "2.5.0", true), Arrival::Quiet, "back to an older version");
        assert_eq!(of(None, "2.6.0", true), Arrival::New(None), "from a version that did not say it");
        assert_eq!(of(None, "2.6.0", false), Arrival::Quiet, "Heronite is new here");
    }
}
