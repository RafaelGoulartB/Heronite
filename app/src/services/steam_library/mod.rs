pub mod dlc;
mod remove;
mod source;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::*;
use heronite_achievements::accounts::{self, SteamWeb};
use heronite_data::models::LocalMetaFile;
use heronite_data::steam_owned::{self, SteamOwnedFile, SteamSource};
use heronite_data::{AppPaths, DataPaths};
use heronite_launch::settings::GlobalSettings;
use heronite_launch::steam::{find_steam_binary, SteamLocator};
use heronite_launch::SystemProbe;
use heronite_steam::account::http::Net;
use heronite_steam::library::ImportReport;
use heronite_steam::{ClientApiFlag, LibraryAccess, LibraryCheck, PortOwner, Steam};

pub use self::remove::Removal;
pub use self::source::{SourceChange, WebPreview};

const FIRST_DELAY: Duration = Duration::from_secs(6);
/// Until the library was read once: cheap local checks (a pid file, the process list, a request to localhost).
const FAST: Duration = Duration::from_secs(5);
const INTERVAL: Duration = Duration::from_secs(10 * 60);
/// How long "Opening" shows after Heronite started Steam while Steam does not run yet (its updater can take a while to show up).
const OPENING: Duration = Duration::from_secs(90);

/// After Heronite started Steam, how long an old Steam process may linger.
const SETTLE: Duration = Duration::from_secs(20);

/// How long Steam may run with its client not answering before the page stops saying it is starting and offers a restart (its updater and the sign-in take a while; past this, something keeps the client closed).
const NOT_ANSWERING: Duration = Duration::from_secs(120);

/// The id under which "Ignore" on the Collection's Steam pill is remembered (`heronite_data::ui_state::dismiss_note`).
const NOTICE_NOTE: &str = "steam-restart";

/// The `steam` command: `HERONITE_STEAM_BIN` (tests), else the one found.
pub fn steam_bin() -> String {
    crate::env::value("HERONITE_STEAM_BIN").or_else(|| find_steam_binary(&SystemProbe)).unwrap_or_else(|| "steam".into())
}

/// The Steam install, read fresh (the Steam folder setting may change, and so may the Steam that runs).
pub fn steam(paths: &DataPaths) -> Steam {
    steam_with_diag(paths).0
}

/// [`steam`], and what told the address of its client's debugger (for the log).
fn steam_with_diag(paths: &DataPaths) -> (Steam, String) {
    let locator = SteamLocator::detect(&GlobalSettings::load(paths), &SystemProbe);
    let (client, told_by) = crate::system::shortcuts::steam_client_for(&locator);
    (Steam::new(locator, client), told_by)
}

/// How this Heronite is packaged: a Flatpak's sandbox hides the host's processes and part of its files, which changes what is seen of Steam.
fn packaging() -> &'static str {
    if heronite_platform::flatpak::active() {
        "Flatpak"
    } else if crate::system::own_exe::own_appimage().is_some() {
        "AppImage"
    } else {
        "native"
    }
}

/// What a check found: the access, what holds the place of the flag file (after the check, which creates it when it can), and how Steam was looked for (one line for the log).
struct Checked {
    check: LibraryCheck,
    flag: ClientApiFlag,
    found: String,
}

/// Whether the client can be read, and why not. Blocking.
fn library_check(paths: &DataPaths) -> Checked {
    let (steam, told_by) = steam_with_diag(paths);
    let check = steam.library_check();
    let flag = steam.access_flag();
    let found = format!(
        "{} Heronite; {}; access flag: {flag:?}; debugger: {} ({told_by})",
        packaging(),
        steam.locator.diagnostic_summary(),
        steam.client.addr()
    );
    Checked { check, flag, found }
}

/// Reads the library from the client and joins it. Blocking.
fn sync_blocking(paths: &DataPaths, wanted: &AtomicBool) -> Result<Option<ImportReport>, String> {
    let steam = steam(paths);
    let read = steam.read_library()?;
    if !wanted.load(Ordering::SeqCst) {
        return Ok(None);
    }
    let report = heronite_steam::library::import(paths, read, find_steam_binary(&SystemProbe).as_deref()).map_err(|e| format!("{e:#}"))?;
    let hidden = heronite_launch::mangohud::steam::wanted(&GlobalSettings::load(paths));
    let _ = sync_mangohud(paths, &steam, hidden);
    Ok(Some(report))
}

/// Game defaults' MangoHud in Steam games (Game defaults → MangoHud → Also in Steam games):
/// `hidden` as [`heronite_launch::mangohud::steam::wanted`] gives it. Blocking.
pub fn sync_mangohud(paths: &DataPaths, steam: &Steam, hidden: Option<bool>) -> Result<Option<heronite_steam::mangohud::Summary>, String> {
    if !cfg!(target_os = "linux") {
        return Ok(None);
    }
    let res = steam.sync_mangohud(paths, hidden);
    match &res {
        Ok(Some((access, summary))) => log::info!("MangoHud in Steam games ({access:?}): {summary:?}"),
        Ok(None) => {}
        Err(e) => log::warn!("MangoHud in Steam games: {e}"),
    }
    res.map(|r| r.map(|(_, summary)| summary))
}

/// Saves whether Steam is read: always the latest value asked for, and one save at a time, so quick toggles cannot land out of order.
fn save_wanted(paths: &DataPaths, wanted: &AtomicBool) -> anyhow::Result<()> {
    static SAVING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    heronite_data::settings::save_read_steam_library(paths, wanted.load(Ordering::SeqCst))
}

/// Ends on Steam and deletes a sign-in an earlier version saved, if there is one.
fn retire_steam_sign_in(paths: &DataPaths) {
    if !heronite_steam::account::saved(paths) {
        return;
    }
    match heronite_steam::account::sign_out_on_steam(paths, &Net::default()) {
        Ok(true) => log::info!("Steam: ended the sign-in an earlier version saved; Heronite no longer signs in to Steam"),
        Ok(false) => log::warn!(
            "Steam: deleted the sign-in an earlier version saved, but Steam did not end it: remove \"Heronite\" at store.steampowered.com/account/authorizeddevices"
        ),
        Err(e) => log::warn!("Steam: the sign-in an earlier version saved could not be deleted: {e:#}"),
    }
}

/// What the cached library holds: games, installed ones, when it was read.
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub games: usize,
    pub installed: usize,
    pub updated_at: Option<String>,
    pub source: SteamSource,
}

/// What the Collection's Steam pill shows ([`SteamLibrary::notice`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SteamNotice {
    /// The library was never read and Steam runs without the access: a restart brings in the whole library.
    Restart,
    /// Steam was restarted for it and the library is not read yet.
    Restarting,
}

pub enum SteamLibraryEvent {
    Imported(ImportReport),
    SourceChanged,
    /// [`SteamLibrary::remove_games`] took games out of the Collection.
    Removed,
    /// The DLC of some game changed.
    Dlc,
}

/// Where getting the library stands, for the welcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SteamState {
    Off,
    Checking,
    NotInstalled,
    Closed,
    Opening,
    Restarting,
    /// Steam runs with the access on, but its client has not answered for [`NOT_ANSWERING`]: still waiting for the sign-in, or something keeps it closed.
    NotAnswering,
    /// Steam was open before Heronite could turn the access on.
    NeedsRestart,
    /// Steam runs without the access and another tool (Millennium) holds the place of its flag file: a restart does not open it.
    Blocked,
    /// Another program holds the port of Steam's access ([`SteamLibrary::taken`]): it has to close (or move) first.
    PortTaken,
    /// Restarted from here and still without the access: not asked again.
    Failed,
    Reading,
    /// Read: the library had nothing new.
    Connected,
    Web,
    WebError,
}

pub struct SteamLibrary {
    paths: DataPaths,
    pub syncing: bool,
    web: Option<SteamWeb>,
    pub changing_source: bool,
    pub source_error: Option<String>,
    last_web_attempt: Option<Instant>,
    /// The last read asked for by the user (automatic ones are quiet).
    pub last: Option<Result<ImportReport, String>>,
    /// `None` until checked.
    pub access: Option<LibraryAccess>,
    /// What holds the place of the flag file that opens the access, as of the last check (`None` until checked).
    pub flag: Option<ClientApiFlag>,
    pub summary: Summary,
    /// The cached library was looked at: until then nothing tells whether it was ever read.
    summary_loaded: bool,
    /// "Ignore" on the Collection's Steam pill, remembered for good.
    notice_ignored: bool,
    opened_at: Option<Instant>,
    restarting: bool,
    /// Steam was restarted from here: if the access still does not come, asking again would not help.
    restarted: bool,
    pub error: Option<String>,
    /// Since when Steam runs with its client not answering ([`LibraryAccess::Starting`]).
    starting_since: Option<Instant>,
    /// The last access written to the log, with why the client did not answer: logged again only when it changes.
    logged: Option<(LibraryAccess, Option<String>)>,
    /// How Steam was looked for, as last written to the log ([`Checked::found`]).
    logged_found: Option<String>,
    /// The program holding the port of Steam's access, as of the last check.
    pub taken: Option<PortOwner>,
    /// A read was asked for while another ran: it runs next.
    pending: bool,
    /// Reading Steam is on (`read_steam_library`).
    enabled: bool,
    /// What the switch last asked for: what [`save_wanted`] writes.
    wanted: Arc<AtomicBool>,
    /// Removing the games waits for the read that is running.
    remove_after_read: bool,
    /// How many Steam games Heronite added are in the Collection ([`steam_owned::added_entries`]), as of the last look.
    pub removable: usize,
    pub removing: bool,
    /// How the last removal ended: how many games left, or what went wrong.
    pub removal: Option<Result<Removal, String>>,
    /// When this session last read Steam successfully (kept in memory so a
    /// no-op check updates the Steam page's timestamp without rewriting
    /// `steam-owned.json` on disk).
    last_read_at: Option<String>,
    /// The DLC of the whole library were read in this session.
    dlc_read: bool,
    dlc_reading: bool,
}

impl EventEmitter<SteamLibraryEvent> for SteamLibrary {}

impl SteamLibrary {
    pub fn new(paths: DataPaths, cx: &mut Context<Self>) -> Self {
        let enabled = heronite_data::settings::read_steam_library(&paths);
        let mut this = Self {
            enabled,
            wanted: Arc::new(AtomicBool::new(enabled)),
            web: accounts::read(&paths).steam_web,
            changing_source: false,
            source_error: None,
            last_web_attempt: None,
            remove_after_read: false,
            paths,
            syncing: false,
            last: None,
            access: None,
            flag: None,
            summary: Summary::default(),
            summary_loaded: false,
            notice_ignored: false,
            opened_at: None,
            restarting: false,
            restarted: false,
            error: None,
            starting_since: None,
            logged: None,
            logged_found: None,
            taken: None,
            pending: false,
            removable: 0,
            removing: false,
            removal: None,
            last_read_at: None,
            dlc_read: false,
            dlc_reading: false,
        };
        this.load_summary(cx);
        let retire = this.paths.clone();
        cx.background_spawn(async move { retire_steam_sign_in(&retire) }).detach();
        // Off for tests against real data, like the other idle jobs.
        if !crate::env::flag("HERONITE_DISABLE_IDLE_JOBS") {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FIRST_DELAY).await;
                // Ticks fast so a Steam opened from here is followed at once even after the library was read; reads only when something is awaited or the interval passed.
                let mut last: Option<Instant> = None;
                loop {
                    let alive = this.update(cx, |this, cx| {
                        if this.web_active() || this.awaiting() || last.is_none_or(|t| t.elapsed() >= INTERVAL) {
                            last = Some(Instant::now());
                            this.sync_if_ready(cx);
                        }
                    });
                    if alive.is_err() {
                        return;
                    }
                    cx.background_executor().timer(FAST).await;
                }
            })
            .detach();
        }
        this
    }

    /// Whether the checks should follow Steam closely: the library was never read, or Steam is opening, restarting or not read yet.
    fn awaiting(&self) -> bool {
        if !self.client_enabled() {
            return false;
        }
        self.summary.updated_at.is_none()
            || matches!(
                self.state(),
                SteamState::Checking
                    | SteamState::Opening
                    | SteamState::Restarting
                    | SteamState::NotAnswering
                    | SteamState::NeedsRestart
                    | SteamState::Blocked
                    | SteamState::PortTaken
            )
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn state(&self) -> SteamState {
        if !self.enabled {
            return SteamState::Off;
        }
        if self.restarting {
            return SteamState::Restarting;
        }
        if self.syncing {
            return SteamState::Reading;
        }
        if self.web_active() {
            return if matches!(self.last, Some(Err(_))) { SteamState::WebError } else { SteamState::Web };
        }
        let opening = self.opened_at.is_some_and(|t| t.elapsed() < OPENING);
        match self.access {
            None => SteamState::Checking,
            Some(LibraryAccess::Ready) => SteamState::Connected,
            Some(LibraryAccess::Starting) if self.starting_since.is_some_and(|t| t.elapsed() >= NOT_ANSWERING) => SteamState::NotAnswering,
            Some(LibraryAccess::Starting) => SteamState::Opening,
            Some(LibraryAccess::Closed) if opening => SteamState::Opening,
            Some(LibraryAccess::Closed) => SteamState::Closed,
            // Right after the restart, what is left of the old Steam may still show.
            Some(LibraryAccess::NeedsRestart) if self.opened_at.is_some_and(|t| t.elapsed() < SETTLE) => SteamState::Opening,
            Some(LibraryAccess::NeedsRestart) if self.flag == Some(ClientApiFlag::Blocked) => SteamState::Blocked,
            Some(LibraryAccess::NeedsRestart) if self.restarted => SteamState::Failed,
            Some(LibraryAccess::NeedsRestart) => SteamState::NeedsRestart,
            Some(LibraryAccess::PortTaken) => SteamState::PortTaken,
            Some(LibraryAccess::NotInstalled) => SteamState::NotInstalled,
        }
    }

    /// Whether the client cannot be read for a reason the user has to deal with (not while Steam is closed, starting or loading).
    pub fn client_stuck(&self) -> bool {
        matches!(
            self.state(),
            SteamState::NotAnswering | SteamState::NeedsRestart | SteamState::Blocked | SteamState::PortTaken | SteamState::Failed
        )
    }

    pub fn notice(&self) -> Option<SteamNotice> {
        if !self.client_enabled() {
            return None;
        }
        if let Some(debug) = crate::env::value("HERONITE_DEBUG_STEAM_NOTICE") {
            return Some(if debug == "restarting" { SteamNotice::Restarting } else { SteamNotice::Restart });
        }
        if !self.summary_loaded || self.summary.updated_at.is_some() || self.notice_ignored {
            return None;
        }
        match self.state() {
            SteamState::NeedsRestart if heronite_steam::can_restart() => Some(SteamNotice::Restart),
            SteamState::Restarting => Some(SteamNotice::Restarting),
            SteamState::Opening | SteamState::Reading if self.restarted => Some(SteamNotice::Restarting),
            _ => None,
        }
    }

    /// "Ignore" on the Collection's Steam pill: it does not show again.
    pub fn ignore_notice(&mut self, cx: &mut Context<Self>) {
        self.notice_ignored = true;
        let app = AppPaths::for_data(&self.paths);
        cx.background_spawn(async move {
            if let Err(e) = heronite_data::ui_state::dismiss_note(&app, NOTICE_NOTE) {
                log::warn!("Remembering the ignored Steam notice: {e:#}");
            }
        })
        .detach();
        cx.notify();
    }

    /// Starts Steam (with the access on); the checks read it once it answers.
    pub fn open(&mut self, cx: &mut Context<Self>) {
        if !self.client_enabled() {
            return;
        }
        self.opened_at = Some(Instant::now());
        self.error = None;
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { steam(&paths).open(&steam_bin()) }).await;
            this.update(cx, |this, cx| {
                if let Err(e) = res {
                    if !this.client_enabled() {
                        return;
                    }
                    this.opened_at = None;
                    this.error = Some(e);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Closes Steam and starts it again with the access on.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if self.restarting || !self.client_enabled() {
            return;
        }
        self.restarting = true;
        self.error = None;
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { steam(&paths).restart(&steam_bin()) }).await;
            this.update(cx, |this, cx| {
                this.restarting = false;
                match res {
                    Ok(()) => {
                        this.restarted = true;
                        this.opened_at = Some(Instant::now());
                        // Not the old "needs a restart" until the new Steam is checked.
                        this.set_access(LibraryAccess::Closed, None);
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Looks at the cache and at the Collection again (the Steam page was shown).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.load_summary(cx);
    }

    fn load_summary(&mut self, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let (summary, ignored, removable) = cx
                .background_spawn(async move {
                    let f = SteamOwnedFile::read(&paths);
                    let removable = heronite_data::json_store::read::<LocalMetaFile>(&paths.local_meta())
                        .map_or(0, |metas| steam_owned::added_entries(&metas).len());
                    let summary = Summary {
                        games: f.games.len(),
                        installed: f.games.iter().filter(|g| g.installed).count(),
                        updated_at: f.updated_at,
                        source: f.source.unwrap_or_default(),
                    };
                    (summary, heronite_data::ui_state::note_dismissed(&AppPaths::for_data(&paths), NOTICE_NOTE), removable)
                })
                .await;
            this.update(cx, |this, cx| {
                let mut summary = summary;
                if summary.updated_at.is_some() {
                    if let Some(at) = this.last_read_at.as_ref() {
                        if summary.updated_at.as_ref().is_none_or(|disk| at > disk) {
                            summary.updated_at = Some(at.clone());
                        }
                    }
                }
                this.summary = summary;
                this.removable = removable;
                this.summary_loaded = true;
                this.notice_ignored |= ignored;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Keeps what a check found: when the client stopped answering, and the log line when it changed (a check runs every few seconds).
    fn set_access(&mut self, access: LibraryAccess, detail: Option<String>) -> bool {
        if access != LibraryAccess::Starting {
            self.starting_since = None;
        } else if self.starting_since.is_none() {
            self.starting_since = Some(Instant::now());
        }
        self.access = Some(access);
        let entry = (access, detail);
        if self.logged.as_ref() != Some(&entry) {
            match &entry.1 {
                Some(why) => log::info!("Steam library access: {access:?} ({why})"),
                None => log::info!("Steam library access: {access:?}"),
            }
            self.logged = Some(entry);
            return true;
        }
        false
    }

    fn take_check(&mut self, checked: Checked) {
        let Checked { mut check, flag, found } = checked;
        if let Some(port) = crate::env::parse::<u16>("HERONITE_DEBUG_STEAM_PORT") {
            let owner = PortOwner { port, pid: Some(4242), name: Some("qbittorrent.exe".into()) };
            check = LibraryCheck { access: LibraryAccess::PortTaken, why: Some("debug".into()), taken: Some(owner) };
        }
        self.flag = Some(flag);
        self.taken = check.taken;
        let changed = self.access != Some(check.access);
        self.set_access(check.access, check.why);
        self.log_found(found, changed);
    }

    /// Writes how Steam was looked for to the log: with the first check, when the access changed (`access_changed`), and when what was found did.
    fn log_found(&mut self, found: String, access_changed: bool) -> bool {
        if !access_changed && self.logged_found.as_deref() == Some(found.as_str()) {
            return false;
        }
        log::info!("Steam detection: {found}");
        self.logged_found = Some(found);
        true
    }

    /// Checks whether the client can be read now (for the Steam page).
    pub fn check(&mut self, cx: &mut Context<Self>) {
        if !self.client_enabled() {
            return;
        }
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let checked = cx.background_spawn(async move { library_check(&paths) }).await;
            this.update(cx, |this, cx| {
                if !this.client_enabled() {
                    return;
                }
                this.take_check(checked);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn web_needs_unlock(&self) -> bool {
        self.enabled && self.web_active() && heronite_platform::secret::unattended::needs_portal_unlock()
    }

    fn web_due(&self, now: Instant) -> bool {
        self.last_web_attempt.is_none_or(|at| now.duration_since(at) >= INTERVAL)
    }

    /// The welcome screen also calls this every few seconds. Only poll the local client that often.
    pub fn sync_if_ready(&mut self, cx: &mut Context<Self>) {
        if self.syncing || !self.enabled || self.changing_source {
            return;
        }
        if self.web_active() {
            if self.web_due(Instant::now()) && !self.web_needs_unlock() {
                self.run(false, cx);
            }
            return;
        }
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let checked = cx.background_spawn(async move { library_check(&paths) }).await;
            this.update(cx, |this, cx| {
                let ready = checked.check.access == LibraryAccess::Ready;
                if !this.client_enabled() {
                    return;
                }
                this.take_check(checked);
                if ready {
                    this.run(false, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn set_enabled(&mut self, on: bool, cx: &mut Context<Self>) {
        if on == self.enabled || self.removing || self.changing_source {
            return;
        }
        self.enabled = on;
        self.last_web_attempt = None;
        self.source_error = None;
        self.last = None;
        self.wanted.store(on, Ordering::SeqCst);
        self.error = None;
        let (paths, wanted) = (self.paths.clone(), self.wanted.clone());
        cx.spawn(async move |this, cx| {
            let saved = cx.background_spawn(async move { save_wanted(&paths, &wanted) }).await;
            this.update(cx, |this, cx| {
                if let Err(e) = saved {
                    log::warn!("Saving whether Steam is read: {e:#}");
                    this.error = Some(format!("{e:#}"));
                }
                if this.enabled {
                    this.sync_if_ready(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn sync(&mut self, cx: &mut Context<Self>) {
        self.run(true, cx);
    }

    fn run(&mut self, asked: bool, cx: &mut Context<Self>) {
        if !self.enabled || self.removing || self.changing_source {
            return;
        }
        if self.syncing {
            // The user asked while a quiet read ran: next.
            self.pending |= asked;
            return;
        }
        self.syncing = true;
        self.removal = None;
        let web = self.web.clone().filter(|w| w.library);
        if web.is_some() {
            self.last_web_attempt = Some(Instant::now());
        }
        let (paths, wanted) = (self.paths.clone(), self.wanted.clone());
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    match web {
                        Some(web) => source::sync_web(&paths, &web, &wanted, asked, &Net::default()),
                        None => sync_blocking(&paths, &wanted),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.syncing = false;
                // Switching reading off while the request was in flight did not import anything.
                if let Some(result) = res.transpose() {
                    this.finish_read(result, asked, cx);
                }
                if std::mem::take(&mut this.pending) {
                    this.run(true, cx);
                }
                if std::mem::take(&mut this.remove_after_read) {
                    this.start_removal(cx);
                }
                crate::trim_heap_later();
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn finish_read(&mut self, result: Result<ImportReport, String>, asked: bool, cx: &mut Context<Self>) {
        if let Ok(report) = &result {
            self.last_read_at = Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
            if self.client_enabled() {
                self.set_access(LibraryAccess::Ready, None);
                if asked || !self.dlc_read || report.added + report.family_added + report.hidden_added > 0 {
                    self.read_all_dlc(cx);
                }
            }
            cx.emit(SteamLibraryEvent::Imported(*report));
        } else if let Err(e) = &result {
            log::warn!("Steam library: {e}");
        }
        if self.enabled && (asked || result.is_ok() || self.web_active()) {
            self.last = Some(result);
        }
        self.load_summary(cx);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Instant;

    use heronite_data::DataPaths;
    use heronite_steam::{ClientApiFlag, LibraryAccess};

    use super::{SteamLibrary, SteamNotice, SteamState, Summary, NOT_ANSWERING};

    fn library() -> SteamLibrary {
        SteamLibrary {
            paths: DataPaths::at("/nonexistent"),
            web: None,
            changing_source: false,
            source_error: None,
            last_web_attempt: None,
            syncing: false,
            last: None,
            access: None,
            flag: None,
            summary: Summary::default(),
            summary_loaded: true,
            notice_ignored: false,
            opened_at: None,
            restarting: false,
            restarted: false,
            error: None,
            starting_since: None,
            logged: None,
            logged_found: None,
            taken: None,
            pending: false,
            enabled: true,
            wanted: Arc::new(AtomicBool::new(true)),
            remove_after_read: false,
            removable: 0,
            removing: false,
            removal: None,
            last_read_at: None,
            dlc_read: false,
            dlc_reading: false,
        }
    }

    #[test]
    fn the_web_source_has_no_client_checks_restart_prompts_or_fast_polling() {
        let mut s = library();
        s.access = Some(LibraryAccess::NeedsRestart);
        s.web = Some(
            serde_json::from_value(serde_json::json!({
                "steamId": "76561197960287930", "slot": 1, "library": false
            }))
            .unwrap(),
        );
        assert!(s.client_enabled());
        assert!(s.awaiting());
        assert_eq!(s.state(), SteamState::NeedsRestart);

        s.web.as_mut().unwrap().library = true;
        assert_eq!(s.state(), SteamState::Web);
        assert!(!s.client_enabled());
        assert!(!s.awaiting());
        assert!(!s.client_stuck());
        assert_eq!(s.notice(), None);
        let start = Instant::now();
        assert!(s.web_due(start));
        s.last_web_attempt = Some(start);
        s.last = Some(Err("Offline".into()));
        assert!(!s.web_due(start + super::INTERVAL - std::time::Duration::from_millis(1)));
        assert_eq!(s.state(), SteamState::WebError);
        assert!(s.web_due(start + super::INTERVAL));
        s.enabled = false;
        assert_eq!(s.state(), SteamState::Off);
        assert!(!s.client_enabled());
        assert_eq!(s.notice(), None);
    }

    #[test]
    fn switching_sources_never_overlaps_a_read_removal_or_restart() {
        let mut s = library();
        assert!(s.can_change_source());
        s.syncing = true;
        assert!(!s.can_change_source());
        s.syncing = false;
        s.restarting = true;
        assert!(!s.can_change_source());
        s.restarting = false;
        s.removing = true;
        assert!(!s.can_change_source());
        s.removing = false;
        s.changing_source = true;
        assert!(!s.can_change_source());
        assert!(!s.client_enabled());
    }

    #[test]
    fn the_pill_shows_only_while_a_restart_helps() {
        let mut s = library();
        for access in [LibraryAccess::Closed, LibraryAccess::Starting, LibraryAccess::NotInstalled, LibraryAccess::Ready] {
            s.set_access(access, None);
            assert_eq!(s.notice(), None, "{access:?}");
        }
        s.set_access(LibraryAccess::NeedsRestart, None);
        s.flag = Some(ClientApiFlag::Blocked);
        assert_eq!(s.notice(), None);
        s.flag = Some(ClientApiFlag::On);
        s.restarted = true;
        assert_eq!(s.state(), SteamState::Failed);
        assert_eq!(s.notice(), None);
    }

    #[test]
    fn the_pill_follows_the_restart_and_ignore_is_for_good() {
        let mut s = library();
        s.restarting = true;
        assert_eq!(s.notice(), Some(SteamNotice::Restarting));
        s.restarting = false;
        s.restarted = true;
        s.opened_at = Some(Instant::now());
        s.set_access(LibraryAccess::Closed, None);
        assert_eq!(s.state(), SteamState::Opening);
        assert_eq!(s.notice(), Some(SteamNotice::Restarting));
        s.notice_ignored = true;
        assert_eq!(s.notice(), None);
    }

    #[test]
    fn a_client_that_never_answers_stops_showing_as_starting() {
        let mut s = library();
        s.set_access(LibraryAccess::Starting, Some("steamwebhelper not running".into()));
        assert_eq!(s.state(), SteamState::Opening);
        let Some(since) = Instant::now().checked_sub(NOT_ANSWERING) else { return };
        s.starting_since = Some(since);
        s.set_access(LibraryAccess::Starting, Some("client: refused".into()));
        assert_eq!(s.starting_since, Some(since));
        assert_eq!(s.state(), SteamState::NotAnswering);
        s.set_access(LibraryAccess::Ready, None);
        assert_eq!(s.state(), SteamState::Connected);
        assert_eq!(s.starting_since, None);
        s.set_access(LibraryAccess::Starting, None);
        assert_eq!(s.state(), SteamState::Opening);
    }

    #[test]
    fn another_tool_s_stand_in_for_the_flag_is_not_a_restart_away() {
        let mut s = library();
        s.set_access(LibraryAccess::NeedsRestart, None);
        s.flag = Some(ClientApiFlag::On);
        assert_eq!(s.state(), SteamState::NeedsRestart);
        s.restarted = true;
        assert_eq!(s.state(), SteamState::Failed);
        s.flag = Some(ClientApiFlag::Blocked);
        assert_eq!(s.state(), SteamState::Blocked);
        s.restarted = false;
        assert_eq!(s.state(), SteamState::Blocked);
        s.summary.updated_at = Some("2026-11-07T10:00:00Z".into());
        assert!(s.awaiting());
        s.set_access(LibraryAccess::Ready, None);
        assert_eq!(s.state(), SteamState::Connected);
    }

    #[test]
    fn a_late_save_writes_the_latest_value_not_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let wanted = AtomicBool::new(true);
        wanted.store(false, std::sync::atomic::Ordering::SeqCst);
        super::save_wanted(&paths, &wanted).unwrap();
        assert!(!heronite_data::settings::read_steam_library(&paths));
        super::save_wanted(&paths, &wanted).unwrap();
        assert!(!heronite_data::settings::read_steam_library(&paths), "the late save must not bring back the older value");
        wanted.store(true, std::sync::atomic::Ordering::SeqCst);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| super::save_wanted(&paths, &wanted).unwrap());
            }
        });
        assert!(heronite_data::settings::read_steam_library(&paths));
    }
}
