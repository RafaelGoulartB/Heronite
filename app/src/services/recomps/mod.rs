//! Recomps: the catalogues' list while their page shows it, the downloads, and the look for new
//! versions of the ones installed. Downloads run on the background executor and outlive the page
//! and the window going to the tray.

mod debug;
mod import;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::*;
use heronite_data::{game_config, store_folders, AppPaths, DataPaths};
use heronite_i18n::{tr, trn};
use heronite_launch::net::SystemNet;
use heronite_recomp::import::{Found, Places};
use heronite_recomp::{catalog, installed, updates, Build, Catalog, InstallError, Installed, Outcome, Progress, Recomp, Source};

/// After the start, before the first look for new versions.
const FIRST_CHECK: Duration = Duration::from_secs(2 * 60);
/// Between two looks; a list younger than this is not read again either.
const CHECK_EVERY: Duration = catalog::FRESH;
/// How often a running download's progress is looked at.
const POLL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug)]
pub enum JobState {
    Running {
        /// `None` until the download says something.
        progress: Option<Progress>,
        cancel: Arc<AtomicBool>,
    },
    /// What went wrong (translated).
    Failed(String),
}

/// The download of a recomp, or of its next version.
#[derive(Clone, Debug)]
pub struct Job {
    pub recomp: Recomp,
    pub build: Build,
    pub updates: bool,
    pub state: JobState,
}

impl Job {
    pub fn running(&self) -> bool {
        matches!(self.state, JobState::Running { .. })
    }

    /// How far the download is, from 0 to 1; `None` while that is not known.
    pub fn fraction(&self) -> Option<f32> {
        match &self.state {
            JobState::Running { progress: Some(Progress::Downloading { received, total: Some(total) }), .. } if *total > 0 => {
                Some((*received as f32 / *total as f32).clamp(0., 1.))
            }
            _ => None,
        }
    }
}

pub enum RecompsEvent {
    /// A recomp is there, or its new version (`updated`).
    Installed {
        name: String,
        updated: bool,
    },
    Failed {
        name: String,
    },
    /// The recomps of other launchers brought in, and the last that could not be, with why.
    Imported {
        names: Vec<String>,
        failed: Option<(String, String)>,
    },
    /// Another launcher updated a recomp that is a game of the library.
    Followed,
    /// New versions the user was not told of yet, by the recomps' names.
    NewVersions(Vec<String>),
}

pub struct Recomps {
    paths: DataPaths,
    app: AppPaths,
    /// Only while the page shows it: it is thousands of recomps.
    catalog: Option<Arc<Catalog>>,
    problems: Vec<(Source, String)>,
    shown: bool,
    loading: bool,
    installed: Vec<Installed>,
    /// The next version of the installed ones, by their game's `app_name`.
    updates: BTreeMap<String, (Recomp, Build)>,
    /// By the recomp's key.
    jobs: BTreeMap<String, Job>,
    /// Like the catalogue, only while the page is shown.
    found: Vec<Found>,
    importing: bool,
}

impl EventEmitter<RecompsEvent> for Recomps {}

struct RecompsGlobal(Entity<Recomps>);
impl Global for RecompsGlobal {}

/// The service (created on first use).
pub fn get(cx: &mut App) -> Entity<Recomps> {
    if let Some(service) = started(cx) {
        return service;
    }
    let paths = DataPaths::detect();
    let app = AppPaths::for_data(&paths);
    let entity = cx.new(|cx| {
        let this = Recomps {
            paths,
            app,
            catalog: None,
            problems: vec![],
            shown: false,
            loading: false,
            installed: vec![],
            updates: BTreeMap::new(),
            jobs: BTreeMap::new(),
            found: vec![],
            importing: false,
        };
        this.reload_installed(cx);
        this
    });
    cx.set_global(RecompsGlobal(entity.clone()));
    entity
}

/// The service when something uses it already.
pub fn started(cx: &App) -> Option<Entity<Recomps>> {
    cx.try_global::<RecompsGlobal>().map(|g| g.0.clone())
}

/// Starts looking for new versions now and then. Nothing is asked of the catalogues while no recomp
/// is installed.
pub fn init(cx: &mut App) {
    if !crate::pages::Page::Recomps.available() || crate::env::flag("HERONITE_NO_UPDATE_CHECK") {
        return;
    }
    let service = get(cx);
    cx.spawn(async move |cx| {
        let mut wait = FIRST_CHECK;
        loop {
            cx.background_executor().timer(wait).await;
            wait = CHECK_EVERY;
            cx.update(|cx| {
                service.update(cx, |s, cx| {
                    if !s.installed.is_empty() {
                        s.read_catalog(CHECK_EVERY, cx);
                    }
                })
            });
        }
    })
    .detach();
}

/// "Ship of Harkinian has a new version."
pub fn new_versions_line(names: &[String]) -> String {
    match names {
        [name] => tr!("{name} has a new version.", name),
        _ => trn!(names.len(), "{n} recomp has a new version.", "{n} recomps have a new version."),
    }
}

/// Windows builds run here through Wine.
pub fn wine() -> bool {
    !cfg!(windows) && heronite_platform::supported(heronite_platform::Feature::Wine)
}

/// Where the next recomp is installed.
fn install_dir(paths: &DataPaths) -> PathBuf {
    let home = crate::env::home().unwrap_or_default();
    PathBuf::from(store_folders::install_dir(&game_config::load_global(paths, &home), store_folders::RECOMPS, &home))
}

/// Downloads `build` and makes it ready to play. Blocking.
fn run(
    paths: &DataPaths,
    recomp: &Recomp,
    build: &Build,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Outcome, InstallError> {
    let into = install_dir(paths);
    if build.os == heronite_recomp::Os::THIS {
        heronite_emulation::install::prefs::check_downloads_dir(&into).map_err(InstallError::Failed)?;
    }
    let out = heronite_recomp::install(&SystemNet, paths, recomp, build, &into, cancel, progress)?;
    if out.new_to_wine {
        if let Err(e) = crate::dialogs::add_game::init_wine(paths, &[(&out.app_name, &recomp.name)], true) {
            log::warn!("recomps: the Wine settings of {}: {e:#}", recomp.name);
        }
    }
    if out.added {
        for m in crate::system::shortcuts::on_game_added(paths, "sideload", &out.app_name).messages {
            log::info!("shortcuts for {}: {}", recomp.name, m.text);
        }
    }
    Ok(out)
}

impl Recomps {
    pub fn catalog(&self) -> Option<&Arc<Catalog>> {
        self.catalog.as_ref()
    }

    /// The catalogues that could not be read the last time, and why (translated).
    pub fn problems(&self) -> &[(Source, String)] {
        &self.problems
    }

    pub fn loading(&self) -> bool {
        self.loading
    }

    pub fn installed(&self) -> &[Installed] {
        &self.installed
    }

    /// The installed recomp that is `recomp`.
    pub fn installed_of(&self, recomp: &Recomp) -> Option<&Installed> {
        self.installed.iter().find(|i| recomp.is(&i.from))
    }

    /// The next version of the installed recomp whose game is `app_name`.
    pub fn update_of(&self, app_name: &str) -> Option<&(Recomp, Build)> {
        self.updates.get(app_name)
    }

    /// How many installed recomps have a new version.
    pub fn update_count(&self) -> usize {
        self.updates.len()
    }

    /// The download of `recomp`, running or failed.
    pub fn job_of(&self, recomp: &Recomp) -> Option<&Job> {
        recomp.refs.iter().find_map(|r| self.jobs.get(&r.key()))
    }

    /// The game `app_name` is a recomp whose next version is being downloaded.
    pub fn downloading(&self, app_name: &str) -> bool {
        self.running().any(|j| self.installed_of(&j.recomp).is_some_and(|i| i.app_name == app_name))
    }

    pub fn running(&self) -> impl Iterator<Item = &Job> {
        self.jobs.values().filter(|j| j.running())
    }

    /// The page comes into view, or leaves it: the list is in memory only meanwhile.
    pub fn show(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.shown = shown;
        if shown {
            self.reload_installed(cx);
            self.read_catalog(CHECK_EVERY, cx);
        } else {
            self.catalog = None;
            self.found = vec![];
        }
    }

    /// Reads the catalogues again now.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.read_catalog(Duration::ZERO, cx);
    }

    /// Reads the list, from the catalogues when the one kept is older than `max_age`, then looks
    /// for new versions in it.
    fn read_catalog(&mut self, max_age: Duration, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();
        let (paths, app, shown) = (self.paths.clone(), self.app.clone(), self.shown);
        cx.spawn(async move |this, cx| {
            let read = cx.background_spawn(async move {
                let loaded = catalog::load(&SystemNet, &app, max_age);
                let followed = heronite_recomp::import::follow(&paths, &loaded.catalog);
                let found = if shown { heronite_recomp::import::found(&paths, &Places::here(), &loaded.catalog) } else { vec![] };
                (loaded, installed::list(&paths), found, followed)
            });
            let (loaded, installed, found, followed) = read.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                if followed {
                    cx.emit(RecompsEvent::Followed);
                }
                this.found = if this.shown { found } else { vec![] };
                this.problems = loaded.problems;
                this.installed = installed;
                let catalog = Arc::new(loaded.catalog);
                this.updates = (this.installed.iter())
                    .filter_map(|i| updates::of(i, &catalog).map(|(r, b)| (i.app_name.clone(), (r.clone(), b.clone()))))
                    .collect();
                this.catalog = this.shown.then_some(catalog);
                if this.shown {
                    debug::jobs(this);
                }
                this.tell_new_versions(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Tells the user of the versions found, once for each one. On its page they are in sight.
    fn tell_new_versions(&mut self, cx: &mut Context<Self>) {
        let new: Vec<(String, String, String)> = (self.installed.iter())
            .filter_map(|i| self.updates.get(&i.app_name).map(|(_, b)| (i, &b.version)))
            .filter(|(i, version)| i.offered != **version)
            .map(|(i, version)| (i.app_name.clone(), version.clone(), i.name.clone()))
            .collect();
        if new.is_empty() {
            return;
        }
        let names: Vec<String> = new.iter().map(|(_, _, name)| name.clone()).collect();
        if !crate::system::has_window(cx) {
            crate::system::notify::send(new_versions_line(&names), tr!("Open Heronite to update."));
        } else if !self.shown {
            cx.emit(RecompsEvent::NewVersions(names));
        }
        let paths = self.paths.clone();
        cx.background_spawn(async move {
            for (app_name, version, _) in new {
                if let Err(e) = installed::mark_offered(&paths, &app_name, &version) {
                    log::warn!("recomps: {app_name}: {e:#}");
                }
            }
        })
        .detach();
    }

    /// Reads which recomps are installed (the library may have changed).
    pub fn reload_installed(&self, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let installed = cx.background_spawn(async move { installed::list(&paths) }).await;
            this.update(cx, |this, cx| {
                if this.installed != installed {
                    this.updates.retain(|app, _| installed.iter().any(|i| i.app_name == *app));
                    this.found.retain(|f| !installed.iter().any(|i| f.is(i)));
                    this.installed = installed;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Downloads `build` of `recomp`: a new one, the next version of one installed, or another
    /// build in its place. The error is translated.
    pub fn install(&mut self, recomp: &Recomp, build: &Build, cx: &mut Context<Self>) -> Result<(), String> {
        if self.job_of(recomp).is_some_and(Job::running) {
            return Ok(());
        }
        if self.importing {
            return Err(tr!("{name} is being installed or uninstalled. Try again in a moment.", name = recomp.name));
        }
        let replaces = self.installed_of(recomp);
        if let Some(i) = replaces.filter(|i| crate::services::session::is_running(cx, &i.app_name)) {
            return Err(tr!("{name} is running. Close it to update it.", name = i.name));
        }
        let updates = replaces.is_some();
        let key = recomp.key();
        for r in &recomp.refs {
            self.jobs.remove(&r.key());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let slot: Arc<Mutex<Option<Progress>>> = Arc::default();
        let state = JobState::Running { progress: None, cancel: cancel.clone() };
        self.jobs.insert(key.clone(), Job { recomp: recomp.clone(), build: build.clone(), updates, state });
        cx.notify();
        let task = cx.background_spawn({
            let (paths, recomp, build, slot) = (self.paths.clone(), recomp.clone(), build.clone(), slot.clone());
            async move {
                let progress = move |p: Progress| *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
                run(&paths, &recomp, &build, &cancel, &progress)
            }
        });
        cx.spawn({
            let key = key.clone();
            async move |this, cx| loop {
                cx.background_executor().timer(POLL).await;
                let now = slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let running = this.update(cx, |this, cx| {
                    let Some(Job { state: JobState::Running { progress, .. }, .. }) = this.jobs.get_mut(&key) else { return false };
                    if now.is_some() && *progress != now {
                        *progress = now;
                        cx.notify();
                    }
                    true
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| this.finish(&key, result, cx)).ok();
        })
        .detach();
        Ok(())
    }

    fn finish(&mut self, key: &str, result: Result<Outcome, InstallError>, cx: &mut Context<Self>) {
        let Some(job) = self.jobs.get_mut(key) else { return };
        let (name, updated) = (job.recomp.name.clone(), job.updates);
        match result {
            Ok(out) => {
                self.jobs.remove(key);
                self.updates.remove(&out.app_name);
                self.reload_installed(cx);
                cx.emit(RecompsEvent::Installed { name, updated });
            }
            Err(InstallError::Cancelled) => {
                self.jobs.remove(key);
            }
            Err(InstallError::Failed(why)) => {
                log::warn!("recomps: {name}: {why}");
                job.state = JobState::Failed(why);
                cx.emit(RecompsEvent::Failed { name });
            }
        }
        cx.notify();
    }

    /// Downloads the next version of the installed recomp whose game is `app_name`.
    pub fn update(&mut self, app_name: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let Some((recomp, build)) = self.updates.get(app_name).cloned() else { return Ok(()) };
        self.install(&recomp, &build, cx)
    }

    /// Downloads every new version; the ones of games that run wait for the next time. The last
    /// error is the one given.
    pub fn update_all(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let apps: Vec<String> = self.updates.keys().cloned().collect();
        let mut result = Ok(());
        for app in apps {
            if let Err(why) = self.update(&app, cx) {
                result = Err(why);
            }
        }
        result
    }

    /// Asks the download of `recomp` to stop; what was there before stays.
    pub fn cancel(&mut self, recomp: &Recomp) {
        if let Some(Job { state: JobState::Running { cancel, .. }, .. }) = self.job_of(recomp) {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Forgets the failed download of `recomp`.
    pub fn dismiss(&mut self, recomp: &Recomp, cx: &mut Context<Self>) {
        for r in &recomp.refs {
            if self.jobs.get(&r.key()).is_some_and(|j| !j.running()) {
                self.jobs.remove(&r.key());
            }
        }
        cx.notify();
    }
}
