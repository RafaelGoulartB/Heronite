//! Settings → Integrations → Sunshine: keeps the picked games in the
//! application list of Sunshine or its fork Apollo (`heronite_sunshine`),
//! so Moonlight can start them. Which of the two answers is found out by
//! the sync and kept for the texts ([`Sunshine::host_name`]).
//!
//! A sync runs when the Collection loads a library whose picked games
//! differ from the last synced ones ([`library_loaded`], a few seconds after
//! the change settles), when an option changes and on "Sync now". Turning
//! the integration off removes Heronite's entries. A failure is shown on the
//! Settings card and logged once until it changes: no toasts, no repeats.
//! While Sunshine does not answer, a quiet retry runs every few minutes (it
//! often starts after Heronite at login).

mod secret;
pub mod wanted;

use std::time::{Duration, SystemTime};

use gpui_kit::*;
use heronite_data::{AppPaths, DataPaths, Library};
use heronite_i18n::tr;
use heronite_sunshine::prefs::Prefs;
use heronite_sunshine::{install, Client, Dialect, Error, Report};

/// Wait after a library change before syncing (installs come in bursts).
const SETTLE: Duration = Duration::from_secs(3);
/// Retry while Sunshine does not answer.
const RETRY: Duration = Duration::from_secs(5 * 60);

/// Why the last sync did not go through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    NoPassword,
    /// The password store failed (keyring locked or missing, DPAPI).
    Secret(String),
    BadAddress,
    /// The address is another computer's.
    NotThisComputer,
    NotInstalled,
    NotRunning,
    Unauthorized,
    NotSetUp,
    Forbidden,
    Other(String),
}

impl Problem {
    fn from_api(e: Error) -> Self {
        match e {
            Error::BadAddress => Problem::BadAddress,
            Error::NotThisComputer => Problem::NotThisComputer,
            Error::Unreachable(_) if install::installed() => Problem::NotRunning,
            Error::Unreachable(_) => Problem::NotInstalled,
            Error::Unauthorized => Problem::Unauthorized,
            Error::NotSetUp => Problem::NotSetUp,
            Error::Forbidden => Problem::Forbidden,
            Error::Api(e) => Problem::Other(e),
        }
    }

    /// For the Settings card. `host`: what to call the host ([`Sunshine::host_name`]).
    pub fn text(&self, host: &str) -> String {
        match self {
            Problem::NoPassword => tr!("Type the user name and password of {host}, then Connect.", host),
            Problem::Secret(e) => tr!("The password could not be kept safely: {error}", error = e.as_str()),
            Problem::BadAddress => tr!("That is not a web address. It looks like https://localhost:47990.").into(),
            Problem::NotThisComputer => {
                tr!("{host} has to run on this computer, where your games and their covers are. Use https://localhost:47990.", host)
            }
            Problem::NotInstalled => tr!("{host} is not installed on this computer, or it is not at this address.", host),
            Problem::NotRunning => tr!("{host} is not running, or it is not at this address. Start it and try again.", host),
            Problem::Unauthorized => tr!("{host} refused the user name or password.", host),
            Problem::NotSetUp => tr!("{host} has no account yet: open its web page once to create one.", host),
            Problem::Forbidden => tr!("{host} does not accept this computer at this address.", host),
            Problem::Other(e) => tr!("{host} answered with an error: {error}", host, error = e.as_str()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Nothing happened yet (or the integration is off).
    Idle,
    Syncing,
    /// `entries`: Heronite's applications in Sunshine now.
    Synced {
        report: Report,
        entries: usize,
        at: SystemTime,
    },
    Failed(Problem),
}

/// What the background job does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
    Sync,
    /// Remove every entry of Heronite's (turned off).
    Clear,
}

pub struct Sunshine {
    data_paths: DataPaths,
    app_paths: AppPaths,
    prefs: Prefs,
    /// The password once read or typed this session.
    password: Option<String>,
    status: Status,
    /// [`wanted::fingerprint`] of the last library a sync was started for.
    synced: Option<u64>,
    running: bool,
    /// Asked again while a job ran.
    again: Option<Job>,
    /// The settle delay or the retry timer.
    pending: Option<Task<()>>,
    /// The last problem written to the log.
    logged: Option<Problem>,
    /// Which host answers at the address (Sunshine or its fork Apollo), as
    /// the last sync that got that far found out; `None` until then.
    host: Option<Dialect>,
}

struct SunshineGlobal(Entity<Sunshine>);
impl Global for SunshineGlobal {}

/// The service (created on first use).
pub fn get(cx: &mut App) -> Entity<Sunshine> {
    if let Some(g) = cx.try_global::<SunshineGlobal>() {
        return g.0.clone();
    }
    let data_paths = DataPaths::detect();
    let app_paths = AppPaths::for_data(&data_paths);
    let prefs = Prefs::load(&app_paths);
    let entity = cx.new(|_| Sunshine {
        data_paths,
        app_paths,
        prefs,
        password: None,
        status: Status::Idle,
        synced: None,
        running: false,
        again: None,
        pending: None,
        logged: None,
        host: None,
    });
    cx.set_global(SunshineGlobal(entity.clone()));
    entity
}

/// The Collection loaded `lib`: sync when the picked games changed.
pub fn library_loaded(lib: &Library, cx: &mut App) {
    get(cx).update(cx, |s, cx| s.on_library(lib, cx));
}

impl Sunshine {
    pub fn prefs(&self) -> &Prefs {
        &self.prefs
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    /// What the texts call the host: the one found at the address, or
    /// "Sunshine or Apollo" while none has answered yet.
    pub fn host_name(&self) -> String {
        self.host.map_or_else(|| tr!("Sunshine or Apollo").to_string(), |d| d.name().to_string())
    }

    /// A password is kept (on Windows; elsewhere the keyring is only read
    /// when a sync needs it, so this says whether one was typed or read).
    pub fn has_password(&self) -> bool {
        self.password.is_some() || !self.prefs.sealed_password.is_empty()
    }

    fn on_library(&mut self, lib: &Library, cx: &mut Context<Self>) {
        if !self.prefs.enabled {
            return;
        }
        let fp = wanted::fingerprint(lib, &self.prefs);
        if self.synced == Some(fp) {
            return;
        }
        self.synced = Some(fp);
        self.later(SETTLE, cx);
    }

    /// Runs a sync after `delay` (replacing a pending one).
    fn later(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |s, cx| s.start(Job::Sync, cx)).ok();
        }));
    }

    pub fn sync_now(&mut self, cx: &mut Context<Self>) {
        if self.prefs.enabled {
            self.start(Job::Sync, cx);
        }
    }

    /// Changes options that shape the entries and syncs again. Turning
    /// the integration off removes Heronite's entries.
    pub fn set_prefs(&mut self, change: impl FnOnce(&mut Prefs), cx: &mut Context<Self>) {
        let was_on = self.prefs.enabled;
        change(&mut self.prefs);
        self.save(cx);
        self.synced = None;
        match (was_on, self.prefs.enabled) {
            (_, true) => self.start(Job::Sync, cx),
            (true, false) => {
                self.pending = None;
                self.start(Job::Clear, cx);
            }
            (false, false) => {}
        }
        cx.notify();
    }

    /// Keeps the address, user name and password, turns the integration on
    /// and syncs.
    pub fn connect(&mut self, address: String, username: String, password: String, cx: &mut Context<Self>) {
        let address = heronite_sunshine::api::normalize_address(&address).unwrap_or(address);
        if address != self.prefs.address {
            // Another address may be another host.
            self.host = None;
        }
        self.prefs.address = address;
        self.prefs.username = username;
        self.prefs.enabled = true;
        self.synced = None;
        if password.is_empty() {
            self.save(cx);
            self.start(Job::Sync, cx);
            return;
        }
        let stored = secret::store(&mut self.prefs, &password, cx);
        self.save(cx);
        self.password = Some(password);
        self.status = Status::Syncing;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = stored.await;
            this.update(cx, |s, cx| match result {
                Ok(()) => {
                    s.save(cx);
                    s.start(Job::Sync, cx);
                }
                Err(e) => {
                    // Not kept: it is not used either, so nothing works half-saved.
                    s.password = None;
                    s.fail(Problem::Secret(e), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.prefs.save(&self.app_paths) {
            log::error!("saving the Sunshine settings: {e:#}");
        }
        cx.notify();
    }

    fn fail(&mut self, problem: Problem, cx: &mut Context<Self>) {
        if self.logged.as_ref() != Some(&problem) {
            log::warn!("Sunshine: {}", problem.text(&self.host_name()));
            self.logged = Some(problem.clone());
        }
        // "Not installed" is a guess from the usual install places (a build
        // elsewhere is missed): nothing answering is retried either way.
        if matches!(problem, Problem::NotRunning | Problem::NotInstalled) && self.prefs.enabled {
            self.later(RETRY, cx);
        }
        self.status = Status::Failed(problem);
        cx.notify();
    }

    fn start(&mut self, job: Job, cx: &mut Context<Self>) {
        if self.running {
            // A clear asked for after a sync wins, and the other way round.
            self.again = Some(job);
            return;
        }
        self.pending = None;
        self.running = true;
        self.status = Status::Syncing;
        cx.notify();
        let password = match self.password.clone() {
            Some(p) => Task::ready(Ok(Some(p))),
            None => secret::load(&self.prefs, cx),
        };
        let (data_paths, prefs) = (self.data_paths.clone(), self.prefs.clone());
        cx.spawn(async move |this, cx| {
            let result = match password.await {
                Ok(Some(password)) => {
                    let pw = password.clone();
                    let done = cx.background_spawn(async move { run(&data_paths, &prefs, &pw, job) }).await;
                    Ok((password, done))
                }
                Ok(None) => Err(Problem::NoPassword),
                Err(e) => Err(Problem::Secret(e)),
            };
            this.update(cx, |s, cx| {
                s.running = false;
                match result {
                    Ok((password, done)) => {
                        s.password = Some(password);
                        let (done, host) = done;
                        s.finish(job, done, host, cx);
                    }
                    Err(problem) => s.fail(problem, cx),
                }
                if let Some(next) = s.again.take() {
                    s.start(next, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// `host`: who answered, when the job got far enough to find out.
    fn finish(&mut self, job: Job, done: Result<(Report, usize), Problem>, host: Option<Dialect>, cx: &mut Context<Self>) {
        if host.is_some() {
            self.host = host;
        }
        match done {
            Ok((report, entries)) => {
                if report.changed() {
                    log::info!(
                        "{}: {} added, {} updated, {} removed ({entries} entries)",
                        self.host_name(),
                        report.added,
                        report.updated,
                        report.removed
                    );
                }
                self.logged = None;
                self.status = if job == Job::Clear { Status::Idle } else { Status::Synced { report, entries, at: SystemTime::now() } };
                cx.notify();
            }
            Err(problem) => {
                // The next library load tries again.
                self.synced = None;
                self.fail(problem, cx);
            }
        }
    }
}

/// The blocking part of a job: read the library, build the entries and
/// bring Sunshine (or Apollo) in line. Returns what changed and how many
/// entries Heronite has there now, and which host answered when the job
/// got far enough to find out (even if it failed later).
fn run(data_paths: &DataPaths, prefs: &Prefs, password: &str, job: Job) -> (Result<(Report, usize), Problem>, Option<Dialect>) {
    match Client::new(&prefs.address, &prefs.username, password) {
        Ok(client) => (work(&client, data_paths, prefs, job), client.dialect()),
        Err(e) => (Err(Problem::from_api(e)), None),
    }
}

fn work(client: &Client, data_paths: &DataPaths, prefs: &Prefs, job: Job) -> Result<(Report, usize), Problem> {
    if job == Job::Clear {
        let removed = heronite_sunshine::sync::remove_all(client).map_err(Problem::from_api)?;
        return Ok((Report { removed, ..Default::default() }, 0));
    }
    // Reach the host before the covers are rendered: a wrong password or a
    // stopped host is told at once.
    client.apps().map_err(Problem::from_api)?;
    let lib = Library::load(data_paths).map_err(|e| Problem::Other(format!("{e:#}")))?;
    let entries = wanted::entries(data_paths, &lib, prefs);
    let report = heronite_sunshine::sync(client, &entries).map_err(Problem::from_api)?;
    wanted::remove_stale_covers(data_paths, &entries);
    Ok((report, entries.len()))
}
