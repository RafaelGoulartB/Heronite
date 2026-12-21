//! Emulator installs started from the Emulators page: this computer's facts (what it can install
//! with), where downloads go, and one job per catalog emulator. Jobs run on the background
//! executor and outlive the dialog, the page and the window going to the tray.

mod debug;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::*;
use heronite_data::{AppPaths, DataPaths};
use heronite_emulation::install::{self, prefs, InstallError, InstallOption, Installed, Method, Progress, System};

/// How often a running install's progress is looked at.
const POLL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug)]
pub enum JobState {
    Running {
        /// `None` until the install says something.
        progress: Option<Progress>,
        cancel: Arc<AtomicBool>,
    },
    Done(Box<Installed>),
    /// What went wrong (translated).
    Failed(String),
}

/// One emulator's install.
#[derive(Clone, Debug)]
pub struct Job {
    /// The emulator's name in the catalog.
    pub name: String,
    pub method: Method,
    /// The option's label ("AppImage", "pacman").
    pub label: String,
    pub state: JobState,
}

impl Job {
    pub fn running(&self) -> bool {
        matches!(self.state, JobState::Running { .. })
    }
}

/// An install ended (not when it was cancelled).
pub struct Finished {
    pub name: String,
    /// The emulator added, or what went wrong.
    pub result: Result<Installed, String>,
}

/// Where the next download goes.
#[derive(Clone, Debug)]
pub struct Downloads {
    pub folder: PathBuf,
    /// The user picked it (else it is the default one, in the data folder).
    pub picked: bool,
}

impl Downloads {
    fn read(paths: &DataPaths, app: &AppPaths) -> Self {
        match prefs::chosen_downloads_dir(app) {
            Some(folder) => Self { folder, picked: true },
            None => Self { folder: prefs::default_downloads_dir(paths), picked: false },
        }
    }
}

pub struct EmulatorInstalls {
    paths: DataPaths,
    app: AppPaths,
    downloads: Downloads,
    system: Option<Arc<System>>,
    detecting: bool,
    /// By catalog id.
    jobs: BTreeMap<String, Job>,
}

impl EventEmitter<Finished> for EmulatorInstalls {}

struct InstallsGlobal(Entity<EmulatorInstalls>);
impl Global for InstallsGlobal {}

/// The service (created on first use).
pub fn get(cx: &mut App) -> Entity<EmulatorInstalls> {
    if let Some(g) = cx.try_global::<InstallsGlobal>() {
        return g.0.clone();
    }
    let paths = DataPaths::detect();
    // Its own config folder for a throwaway data folder, never the user's.
    let app = AppPaths::for_data(&paths);
    // One small file: read once, then kept up to date by `set_downloads`.
    let downloads = Downloads::read(&paths, &app);
    let entity = cx.new(|_| EmulatorInstalls { paths, app, downloads, system: None, detecting: false, jobs: debug::jobs() });
    cx.set_global(InstallsGlobal(entity.clone()));
    entity
}

impl EmulatorInstalls {
    /// This computer's facts; `None` until the first look ends.
    pub fn system(&self) -> Option<&Arc<System>> {
        self.system.as_ref()
    }

    /// Reads this computer's facts again in the background (a few seconds at most); the ones
    /// known so far stay until then.
    pub fn refresh_system(&mut self, cx: &mut Context<Self>) {
        if self.detecting {
            return;
        }
        if let Some(system) = debug::system() {
            self.system = Some(Arc::new(system));
            cx.notify();
            return;
        }
        self.detecting = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let system = cx.background_spawn(async move { System::detect() }).await;
            this.update(cx, |this, cx| {
                this.detecting = false;
                if this.system.as_deref() != Some(&system) {
                    this.system = Some(Arc::new(system));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn downloads(&self) -> &Downloads {
        &self.downloads
    }

    /// Makes `folder` the downloads folder (`None`: back to the default) once it is checked
    /// (made, written to, able to run programs) and saved, in the background. The error is
    /// translated; the folder stays as it was then. Installs running keep the folder they
    /// started with, and the builds downloaded before stay where they are.
    pub fn set_downloads(&mut self, folder: Option<PathBuf>, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let default = prefs::default_downloads_dir(&self.paths);
        // Picking the default folder is the same as going back to it.
        let folder = folder.filter(|f| *f != default);
        let next = match &folder {
            Some(folder) => Downloads { folder: folder.clone(), picked: true },
            None => Downloads { folder: default, picked: false },
        };
        let (app, to) = (self.app.clone(), next.folder.clone());
        let save = move || {
            if let Some(f) = &folder {
                prefs::check_downloads_dir(f)?;
            }
            prefs::set_downloads_dir(&app, folder.as_deref()).map_err(|e| format!("{e:#}"))?;
            log::info!("emulator install: downloads go to {}", to.display());
            Ok(())
        };
        // Screenshots: the hidden window does not repaint late results.
        if crate::env::flag("HERONITE_DEBUG_SYNC") {
            let res = save();
            if res.is_ok() {
                self.downloads = next;
                cx.notify();
            }
            return Task::ready(res);
        }
        cx.spawn(async move |this, cx| {
            cx.background_spawn(async move { save() }).await?;
            this.update(cx, |this, cx| {
                this.downloads = next;
                cx.notify();
            })
            .ok();
            Ok(())
        })
    }

    /// The folder `HERONITE_DEBUG_EMU_INSTALL_DIR` picks (`Some(None)`: the default).
    pub fn debug_downloads_pick() -> Option<Option<PathBuf>> {
        debug::downloads_pick()
    }

    pub fn job(&self, definition_id: &str) -> Option<&Job> {
        self.jobs.get(definition_id)
    }

    /// The installs running now, by catalog id.
    pub fn running(&self) -> impl Iterator<Item = (&String, &Job)> {
        self.jobs.iter().filter(|(_, j)| j.running())
    }

    /// Installs `definition_id` with `option` (one of `install::options`), unless it is already
    /// being installed.
    pub fn start(&mut self, definition_id: &str, name: &str, option: InstallOption, cx: &mut Context<Self>) {
        if self.jobs.get(definition_id).is_some_and(Job::running) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let slot: Arc<Mutex<Option<Progress>>> = Arc::default();
        self.jobs.insert(
            definition_id.to_string(),
            Job {
                name: name.to_string(),
                method: option.method,
                label: option.label.clone(),
                state: JobState::Running { progress: None, cancel: cancel.clone() },
            },
        );
        cx.notify();
        let fake = debug::fake();
        log::info!("emulator install: {definition_id} with {}", option.label);
        let task = cx.background_spawn({
            let (paths, id, cancel, slot) = (self.paths.clone(), definition_id.to_string(), cancel.clone(), slot.clone());
            let downloads = self.downloads.folder.clone();
            async move {
                let progress = move |p: Progress| *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
                match fake.as_deref() {
                    Some(outcome) => debug::pretend(outcome, &id, &option, &cancel, &progress),
                    None => install::install(&paths, &id, &option, &downloads, &cancel, &progress),
                }
            }
        });
        let id = definition_id.to_string();
        cx.spawn(async move |this, cx| {
            // Progress, until the job is no longer running.
            loop {
                cx.background_executor().timer(POLL).await;
                let now = slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let running = this.update(cx, |this, cx| {
                    let Some(Job { state: JobState::Running { progress, .. }, .. }) = this.jobs.get_mut(&id) else { return false };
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
        let id = definition_id.to_string();
        cx.spawn(async move |this, cx| {
            let res = task.await;
            this.update(cx, |this, cx| this.finish(&id, res, cx)).ok();
        })
        .detach();
    }

    fn finish(&mut self, id: &str, res: Result<Installed, InstallError>, cx: &mut Context<Self>) {
        let Some(job) = self.jobs.get_mut(id) else { return };
        let result = match res {
            Err(InstallError::Cancelled) => {
                log::info!("emulator install: {id} cancelled");
                self.jobs.remove(id);
                cx.notify();
                return;
            }
            Err(InstallError::Failed(why)) => {
                log::warn!("emulator install: {id} failed: {why}");
                job.state = JobState::Failed(why.clone());
                Err(why)
            }
            Ok(installed) => {
                log::info!("emulator install: {id} done (added: {})", installed.emulator.is_some() && !installed.already_added);
                job.state = JobState::Done(Box::new(installed.clone()));
                Ok(installed)
            }
        };
        let name = job.name.clone();
        cx.emit(Finished { name, result });
        cx.notify();
    }

    /// Asks the install of `definition_id` to stop; it ends as soon as it can (a download between
    /// two reads; `pkexec`, not the package manager it started).
    pub fn cancel(&mut self, definition_id: &str, cx: &mut Context<Self>) {
        let Some(Job { state: JobState::Running { cancel, .. }, .. }) = self.jobs.get(definition_id) else { return };
        cancel.store(true, Ordering::Relaxed);
        // A debug job runs nothing that would end it.
        if debug::is_shown_only(definition_id) {
            self.jobs.remove(definition_id);
        }
        cx.notify();
    }

    /// Forgets every install that ended.
    pub fn dismiss_ended(&mut self, cx: &mut Context<Self>) {
        let before = self.jobs.len();
        self.jobs.retain(|_, j| j.running());
        if self.jobs.len() != before {
            cx.notify();
        }
    }
}
