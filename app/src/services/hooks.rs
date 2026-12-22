//! When the user's hooks run (Settings → Hooks; `heronite_data::hooks` has
//! them, `heronite_launch::hooks` starts them).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::*;
use heronite_data::hooks::{create_script, Hook, Hooks};
use heronite_data::{AppPaths, DataPaths};
use heronite_i18n::tr;
use heronite_launch::hooks::{self, HookGame};
use heronite_launch::log_writer::LogPaths;

/// How long the window stays in front, or away from it, before its hook runs:
/// the focus passes through other windows on its way from one to the next.
const SETTLE: Duration = Duration::from_millis(800);

/// How long closing Heronite waits for the hooks asked for just before.
const LAST_ONES: Duration = Duration::from_secs(3);

/// Hooks asked for and not started yet: closing Heronite waits for them (the
/// game's end closes a start that only launched it).
static STARTING: AtomicUsize = AtomicUsize::new(0);

/// What to run: the hook, its program or script, and its game.
type Job = (Hook, String, Option<HookGame>);

pub struct HooksService {
    app: AppPaths,
    log: PathBuf,
    hooks: Hooks,
    /// Why a hook could not run, or could not now.
    problems: BTreeMap<Hook, String>,
    /// [`Hook::HeroniteStart`] had its turn.
    started: bool,
    stopping: bool,
    /// The main window has the focus now.
    active: bool,
    /// Where the last of [`Hook::Foreground`] and [`Hook::Background`] left it.
    in_front: bool,
    settling: Option<Task<()>>,
}

struct HooksGlobal(Entity<HooksService>);
impl Global for HooksGlobal {}

/// Creates the service (once), before the first window opens.
pub fn init(cx: &mut App, data_paths: &DataPaths) {
    let app = AppPaths::for_data(data_paths);
    let service = HooksService {
        hooks: Hooks::load(&app),
        app,
        log: LogPaths::for_data(data_paths).launcher_dir.join("hooks.log"),
        problems: BTreeMap::new(),
        started: false,
        stopping: false,
        active: false,
        in_front: false,
        settling: None,
    };
    let entity = cx.new(|_| service);
    cx.set_global(HooksGlobal(entity));
}

pub fn get(cx: &App) -> Option<Entity<HooksService>> {
    cx.try_global::<HooksGlobal>().map(|g| g.0.clone())
}

/// Heronite is open. Not for a start that only launches a game and leaves:
/// that one counts once its window opens.
pub fn heronite_started(cx: &mut App) {
    let Some(service) = get(cx) else { return };
    service.update(cx, |s, cx| {
        let jobs = s.start_jobs();
        s.run(jobs, cx);
    });
}

/// The main window got the focus, or lost it (closed too).
pub fn window_active(active: bool, cx: &mut App) {
    let Some(service) = get(cx) else { return };
    service.update(cx, |s, cx| s.window_active(active, cx));
}

pub fn game(hook: Hook, game: HookGame, cx: &mut App) {
    let Some(service) = get(cx) else { return };
    service.update(cx, |s, cx| {
        let jobs = s.job(hook, Some(game));
        s.run(jobs, cx);
    });
}

/// Heronite is closing: what starts [`Hook::HeroniteStop`], after the hooks
/// asked for before it, to call off the UI thread before the app ends. Nothing
/// else runs from here on.
pub fn heronite_stopping(cx: &mut App) -> Option<impl FnOnce() + Send + 'static> {
    let service = get(cx)?;
    service.update(cx, |s, _| {
        let opened = std::mem::replace(&mut s.started, true);
        let first = !std::mem::replace(&mut s.stopping, true);
        let job = s.job(Hook::HeroniteStop, None).pop().filter(|_| opened && first);
        let log = s.log.clone();
        Some(move || {
            let deadline = Instant::now() + LAST_ONES;
            while STARTING.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if let Some(job) = job {
                start(&job, &log).ok();
            }
        })
    })
}

fn start((hook, path, game): &Job, log: &std::path::Path) -> std::io::Result<()> {
    log::info!("hook {}: {path}", hook.name());
    hooks::run(*hook, path, game.as_ref(), log).inspect_err(|e| log::warn!("hook {} did not start ({path}): {e}", hook.name()))
}

fn problem_text(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => tr!("This file does not exist.").into(),
        _ => error.to_string(),
    }
}

/// Another window of Heronite (the quick launcher, the overlay, a file
/// chooser) has the focus.
fn own_window_in_front(cx: &App) -> bool {
    #[cfg(windows)]
    if heronite_platform::window_focus::foreground_pid() == Some(std::process::id()) {
        return true;
    }
    cx.active_window().is_some()
}

impl HooksService {
    pub fn path(&self, hook: Hook) -> Option<&str> {
        self.hooks.get(hook)
    }

    pub fn problem(&self, hook: Hook) -> Option<&str> {
        self.problems.get(&hook).map(String::as_str)
    }

    pub fn app_paths(&self) -> &AppPaths {
        &self.app
    }

    /// Sets the program or script of `hook` (empty: none).
    pub fn set(&mut self, hook: Hook, path: &str, cx: &mut Context<Self>) {
        self.problems.remove(&hook);
        if let Err(e) = self.hooks.set(&self.app, hook, path) {
            log::warn!("saving the hooks: {e:#}");
            self.problems.insert(hook, format!("{e:#}"));
        }
        self.check(cx);
        cx.notify();
    }

    /// Makes the script of `hook` for the user to edit, and uses it.
    pub fn create(&mut self, hook: Hook, cx: &mut Context<Self>) {
        match create_script(&self.app, hook) {
            Ok(script) => {
                self.set(hook, &script.to_string_lossy(), cx);
                self.edit(hook, cx);
            }
            Err(e) => {
                self.problems.insert(hook, format!("{e:#}"));
                cx.notify();
            }
        }
    }

    /// Opens the script of `hook` in the desktop's text editor.
    pub fn edit(&mut self, hook: Hook, cx: &mut Context<Self>) {
        let Some(path) = self.path(hook).map(str::to_owned) else { return };
        cx.spawn(async move |this, cx| {
            let opened = cx.background_spawn(async move { heronite_platform::shell::open(path) }).await;
            if let Err(e) = opened {
                this.update(cx, |this, cx| {
                    this.problems.insert(hook, problem_text(&e));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Looks for files that are gone.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<(Hook, String)> = Hook::ALL.into_iter().filter_map(|h| Some((h, self.path(h)?.to_string()))).collect();
        cx.spawn(async move |this, cx| {
            let gone = cx
                .background_spawn(async move {
                    paths.into_iter().filter(|(_, path)| !std::path::Path::new(path).is_file()).map(|(h, _)| h).collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                for hook in gone {
                    this.problems.insert(hook, tr!("This file does not exist.").to_string());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `hook` with its program or script; nothing when it has none.
    fn job(&self, hook: Hook, game: Option<HookGame>) -> Vec<Job> {
        self.path(hook).map(|path| (hook, path.to_string(), game)).into_iter().collect()
    }

    fn start_jobs(&mut self) -> Vec<Job> {
        match std::mem::replace(&mut self.started, true) {
            true => Vec::new(),
            false => self.job(Hook::HeroniteStart, None),
        }
    }

    fn window_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        self.settling = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(SETTLE).await;
            let settled = this.update(cx, |this, cx| {
                let own = !this.active && own_window_in_front(cx);
                let Some(jobs) = this.settle(own) else { return false };
                this.run(jobs, cx);
                true
            });
            if settled.unwrap_or(true) {
                break;
            }
        }));
    }

    /// The hooks to run now that the focus rests; `None` to look again later,
    /// while another window of Heronite (`own`) has it.
    fn settle(&mut self, own: bool) -> Option<Vec<Job>> {
        if self.in_front && !self.active && own {
            return None;
        }
        if self.active == self.in_front {
            return Some(Vec::new());
        }
        self.in_front = self.active;
        let mut jobs = Vec::new();
        if self.in_front {
            jobs = self.start_jobs();
        }
        jobs.extend(self.job(if self.in_front { Hook::Foreground } else { Hook::Background }, None));
        Some(jobs)
    }

    /// Starts `jobs` one after the other, without waiting for any to end.
    fn run(&mut self, jobs: Vec<Job>, cx: &mut Context<Self>) {
        if jobs.is_empty() || self.stopping {
            return;
        }
        let log = self.log.clone();
        STARTING.fetch_add(jobs.len(), Ordering::SeqCst);
        let ran = cx.background_spawn(async move {
            let run = |job: Job| {
                let error = start(&job, &log).err();
                STARTING.fetch_sub(1, Ordering::SeqCst);
                (job.0, error)
            };
            jobs.into_iter().map(run).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let ran = ran.await;
            this.update(cx, |this, cx| {
                for (hook, error) in ran {
                    match error {
                        Some(e) => this.problems.insert(hook, problem_text(&e)),
                        None => this.problems.remove(&hook),
                    };
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{AppPaths, Hook, Hooks, HooksService, Job};

    fn service(dir: &std::path::Path) -> HooksService {
        let app = AppPaths { config: dir.join("cfg"), cache: dir.join("cache") };
        let mut hooks = Hooks::default();
        for hook in Hook::ALL {
            hooks.set(&app, hook, hook.name()).unwrap();
        }
        HooksService {
            app,
            log: dir.join("hooks.log"),
            hooks,
            problems: BTreeMap::new(),
            started: false,
            stopping: false,
            active: false,
            in_front: false,
            settling: None,
        }
    }

    fn names(jobs: Option<Vec<Job>>) -> Vec<Hook> {
        jobs.expect("settled").into_iter().map(|(hook, ..)| hook).collect()
    }

    #[test]
    fn the_window_runs_a_hook_only_when_it_changes_sides() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = service(dir.path());
        s.start_jobs();
        assert!(names(s.settle(false)).is_empty(), "started in the tray: never was in front");
        s.active = true;
        assert_eq!(names(s.settle(false)), [Hook::Foreground]);
        assert!(names(s.settle(false)).is_empty(), "back before it settled");
        s.active = false;
        assert!(s.settle(true).is_none(), "the quick launcher over it");
        assert_eq!(names(s.settle(false)), [Hook::Background]);
        assert!(names(s.settle(true)).is_empty(), "the overlay over a game");
    }

    #[test]
    fn a_start_for_a_game_alone_counts_once_its_window_opens() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = service(dir.path());
        s.active = true;
        assert_eq!(names(s.settle(false)), [Hook::HeroniteStart, Hook::Foreground]);
        assert!(s.start_jobs().is_empty());
    }
}
