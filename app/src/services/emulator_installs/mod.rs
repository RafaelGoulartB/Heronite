//! Emulator installs started from the Emulators page: this computer's facts (what it can install
//! with) and one job per catalog emulator. Jobs run on the background executor and outlive the
//! dialog, the page and the window going to the tray.

mod debug;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_emulation::install::{self, InstallError, InstallOption, Installed, Method, Progress, System};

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

pub struct EmulatorInstalls {
    paths: DataPaths,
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
    let entity = cx.new(|_| EmulatorInstalls { paths, system: None, detecting: false, jobs: debug::jobs() });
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
            async move {
                let progress = move |p: Progress| *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
                match fake.as_deref() {
                    Some(outcome) => debug::pretend(outcome, &id, &option, &cancel, &progress),
                    None => install::install(&paths, &id, &option, &cancel, &progress),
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
