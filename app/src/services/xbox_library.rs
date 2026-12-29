#[cfg(not(target_os = "linux"))]
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::*;
use heronite_data::store_libraries::Source;
use heronite_data::xbox::{LastSync, XboxPrefs};
use heronite_data::DataPaths;
#[cfg(not(target_os = "linux"))]
use heronite_i18n::{tr, trn};
use heronite_xbox::collection::{self, Report};
#[cfg(not(target_os = "linux"))]
use heronite_xbox::live::{self, account, auth::SignIn, http::Net, SignedOut};
#[cfg(target_os = "linux")]
use heronite_xbox::pc;
use heronite_xbox::XboxGame;

use super::store_libraries::enabled;

const FIRST_DELAY: Duration = Duration::from_secs(8);
const INTERVAL: Duration = Duration::from_secs(10 * 60);
/// The account is read at most this often by itself.
#[cfg(not(target_os = "linux"))]
const ACCOUNT_EVERY: chrono::TimeDelta = chrono::TimeDelta::hours(1);

pub enum XboxLibraryEvent {
    Synced(Report),
}

#[derive(Clone, Debug, Default)]
pub struct Found {
    #[cfg(not(target_os = "linux"))]
    pub xbox_app: bool,
    pub games: Vec<XboxGame>,
    /// App names of its games the user took out of the Collection.
    #[cfg(not(target_os = "linux"))]
    pub removed: BTreeSet<String>,
    pub last: Option<LastSync>,
}

pub struct XboxLibrary {
    paths: DataPaths,
    pub syncing: bool,
    measuring: bool,
    /// Stop measuring game folders when reading is turned off or the service goes away.
    stop: Arc<AtomicBool>,
    /// `None` until the first read.
    pub found: Option<Found>,
    pub in_collection: usize,
    /// The last read the user asked for (automatic ones are quiet).
    pub last: Option<Result<Report, String>>,
    pub account: AccountState,
    #[cfg(target_os = "linux")]
    pub missing: Option<pc::Component>,
    #[cfg(target_os = "linux")]
    pub building: Option<Arc<heronite_data::proc::Cancel>>,
}

/// The Xbox account, as the page shows it.
#[derive(Default)]
pub struct AccountState {
    /// Heronite's app registration; `None`: no account is offered.
    #[cfg(not(target_os = "linux"))]
    pub client_id: Option<String>,
    /// The signed-in account's gamertag (`Some("")` when it has none).
    pub gamertag: Option<String>,
    /// A sign-in under way: its page and secret.
    #[cfg(not(target_os = "linux"))]
    pub sign_in: Option<SignIn>,
    pub signing_in: bool,
    pub syncing: bool,
    /// The last account read or sign-in, when the user is to see it.
    pub last: Option<Result<String, String>>,
    /// `HERONITE_DEBUG_XBOX_ACCOUNT`: nothing is read or signed in.
    debug: bool,
}

#[cfg(not(target_os = "linux"))]
impl AccountState {
    pub fn available(&self) -> bool {
        self.client_id.is_some()
    }
}

impl EventEmitter<XboxLibraryEvent> for XboxLibrary {}

/// Reads the packages and brings their games into the Collection. Blocking.
#[cfg(not(target_os = "linux"))]
fn sync_blocking(paths: &DataPaths, scan: impl FnOnce() -> heronite_xbox::Scan) -> Result<(Report, Found), String> {
    // The option can change while the job waits for a worker, or during the scan.
    if !Source::Xbox.enabled(paths) {
        return Ok(Default::default());
    }
    let scan = scan();
    if !Source::Xbox.enabled(paths) {
        return Ok(Default::default());
    }
    let report = collection::sync(paths, &scan.games).map_err(|e| format!("{e:#}"))?;
    let prefs = XboxPrefs::load(paths);
    let found = Found { xbox_app: scan.xbox_app, games: scan.games, removed: prefs.removed, last: prefs.last };
    Ok((report, found))
}

impl XboxLibrary {
    pub fn new(paths: DataPaths, cx: &mut Context<Self>) -> Self {
        #[cfg(target_os = "linux")]
        let mut account = AccountState { gamertag: pc::gamertag(&paths), ..Default::default() };
        #[cfg(not(target_os = "linux"))]
        let mut account = {
            // Windows only: the sign-in is sealed with DPAPI.
            let client_id = live::client_id().filter(|_| cfg!(windows));
            let gamertag = client_id.as_ref().and_then(|_| account::load(&paths)).map(|a| a.gamertag().to_string());
            AccountState { client_id, gamertag, ..Default::default() }
        };
        // `HERONITE_DEBUG_XBOX_ACCOUNT=signed|out` shows the account card in that state on any system, without Microsoft (for screenshots).
        if let Some(debug) = crate::env::value("HERONITE_DEBUG_XBOX_ACCOUNT") {
            #[cfg(not(target_os = "linux"))]
            {
                account.client_id = Some("debug".into());
            }
            account.gamertag = (debug == "signed").then(|| "Heronite Player".into());
            account.debug = true;
        }
        let this = Self {
            paths,
            in_collection: 0,
            syncing: false,
            measuring: false,
            stop: Arc::new(AtomicBool::new(false)),
            found: None,
            last: None,
            account,
            #[cfg(target_os = "linux")]
            missing: None,
            #[cfg(target_os = "linux")]
            building: None,
        };
        this.count_games(cx);
        if !crate::env::flag("HERONITE_DISABLE_IDLE_JOBS") && heronite_platform::supported(heronite_platform::Feature::XboxStore) {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FIRST_DELAY).await;
                loop {
                    if this.update(cx, |this, cx| this.run(false, cx)).is_err() {
                        return;
                    }
                    cx.background_executor().timer(INTERVAL).await;
                }
            })
            .detach();
        }
        this
    }

    // Include games from the account, and previously imported games while reading is off.
    fn count_games(&self, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let count = cx.background_spawn(async move { collection::count(&paths) }).await;
            this.update(cx, |this, cx| {
                this.in_collection = count;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn reading_changed(&mut self, on: bool, cx: &mut Context<Self>) {
        self.found = None;
        self.last = None;
        self.account.last = None;
        if on {
            self.sync(cx);
        } else {
            self.stop.store(true, Ordering::Relaxed);
            self.count_games(cx);
        }
        cx.notify();
    }

    pub fn busy(&self) -> bool {
        self.syncing || self.account.signing_in
    }

    /// Reads the games now; the outcome is kept for the Xbox page.
    pub fn sync(&mut self, cx: &mut Context<Self>) {
        self.run(true, cx);
    }

    /// A quiet read (the timer, the Collection's refresh button).
    pub fn sync_quietly(&mut self, cx: &mut Context<Self>) {
        self.run(false, cx);
    }

    fn run(&mut self, asked: bool, cx: &mut Context<Self>) {
        #[cfg(target_os = "linux")]
        self.read_pc(asked, move |paths| pc::sync(paths, asked), cx);
        #[cfg(not(target_os = "linux"))]
        self.read(asked, |paths| sync_blocking(paths, heronite_xbox::scan), cx);
    }

    fn read(
        &mut self,
        asked: bool,
        job: impl FnOnce(&DataPaths) -> Result<(Report, Found), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        // Quiet local scans must work after reconnecting a drive with reading off.
        let quiet_local = cfg!(target_os = "linux") && !asked;
        if self.busy() || !quiet_local && !enabled(Source::Xbox, cx) {
            return;
        }
        #[cfg(target_os = "linux")]
        if asked {
            self.account.last = None;
        }
        self.syncing = true;
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { job(&paths) }).await;
            this.update(cx, |this, cx| {
                this.syncing = false;
                if !quiet_local && !enabled(Source::Xbox, cx) {
                    cx.notify();
                    return;
                }
                let outcome = match res {
                    Ok((report, found)) => {
                        this.count_games(cx);
                        this.measure(found.games.clone(), cx);
                        this.found = Some(found);
                        #[cfg(not(target_os = "linux"))]
                        this.sync_account(asked, cx);
                        cx.emit(XboxLibraryEvent::Synced(report));
                        Ok(report)
                    }
                    Err(e) => {
                        log::warn!("Xbox games: {e}");
                        Err(e)
                    }
                };
                if asked {
                    this.last = Some(outcome);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Measures the games with no size yet, or updated since, and has the Collection reload when one got a size.
    fn measure(&mut self, games: Vec<XboxGame>, cx: &mut Context<Self>) {
        if self.measuring || games.is_empty() {
            return;
        }
        self.measuring = true;
        self.stop.store(false, Ordering::Relaxed);
        let (paths, stop) = (self.paths.clone(), self.stop.clone());
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let format = |bytes: u64| heronite_epic::util::file_size(bytes as f64);
                    heronite_xbox::size::measure(&paths, &games, &format, &|| stop.load(Ordering::Relaxed))
                })
                .await;
            this.update(cx, |this, cx| {
                this.measuring = false;
                match res {
                    Ok(0) => {}
                    Ok(n) => cx.emit(XboxLibraryEvent::Synced(Report { added: 0, updated: n })),
                    Err(e) => log::warn!("Xbox games: measuring their size: {e:#}"),
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(target_os = "linux")]
impl XboxLibrary {
    fn read_pc(
        &mut self,
        asked: bool,
        job: impl FnOnce(&DataPaths) -> anyhow::Result<(Report, Vec<XboxGame>)> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.read(
            asked,
            move |paths| {
                let (report, games) = job(paths).map_err(|e| e.to_string())?;
                Ok((report, Found { games, last: XboxPrefs::load(paths).last }))
            },
            cx,
        );
    }

    pub fn add(&mut self, game: pc::Product, cx: &mut Context<Self>) {
        self.read_pc(true, move |paths| pc::add(paths, game), cx);
    }

    /// Only scan the Wine Manager when the Xbox page is opened.
    pub fn check_setup(&mut self, cx: &mut Context<Self>) {
        if self.account.debug || self.building.is_some() {
            return;
        }
        self.missing = pc::client_setup(&self.paths);
        cx.notify();
        if self.missing.is_some() {
            return;
        }
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let missing = cx.background_spawn(async move { heronite_wine::list_xodus_installations(&paths).is_empty() }).await;
            this.update(cx, |this, cx| {
                if this.missing.is_none() && missing {
                    this.missing = Some(pc::Component::Wine);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn build_or_cancel(&mut self, cx: &mut Context<Self>) {
        let Some(what) = self.missing else { return };
        if let Some(cancel) = &self.building {
            cancel.request();
            return;
        }
        if what == pc::Component::Update && (self.account.signing_in || self.account.gamertag.is_some()) {
            return;
        }
        let paths = self.paths.clone();
        let cancel = heronite_data::proc::Cancel::new();
        self.building = Some(cancel.clone());
        self.account.last = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    what.build(&paths, &cancel)?;
                    if what == pc::Component::Wine {
                        heronite_wine::store::register_xodus(&paths)?;
                    }
                    anyhow::Ok(())
                })
                .await;
            this.update(cx, |this, cx| {
                let cancelled = this.building.take().is_some_and(|c| c.is_requested());
                if let Err(e) = result {
                    if !cancelled {
                        this.account.last = Some(Err(e.to_string()));
                    }
                }
                this.check_setup(cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn can_change_account(&self) -> bool {
        !self.busy() && !self.account.debug && !(self.building.is_some() && self.missing == Some(pc::Component::Update))
    }

    pub fn change_account(&mut self, cx: &mut Context<Self>) {
        if !self.can_change_account() {
            return;
        }
        if super::session::xbox_running(cx) {
            self.account.last = Some(Err(heronite_i18n::tr!("The game is running: close it first").into()));
            cx.notify();
            return;
        }
        let paths = self.paths.clone();
        let out = self.account.gamertag.is_some();
        self.account.signing_in = true;
        self.account.last = None;
        self.last = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if out {
                        pc::sign_out(&paths).map(|_| None)
                    } else {
                        pc::sign_in(&paths).map(Some)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.account.signing_in = false;
                match result {
                    Ok(tag) => {
                        this.account.gamertag = tag;
                        this.check_setup(cx);
                    }
                    Err(e) => this.account.last = Some(Err(e.to_string())),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn restored(&mut self, cx: &mut Context<Self>) {
        self.count_games(cx);
        self.sync_quietly(cx);
    }
}

#[cfg(not(target_os = "linux"))]
impl XboxLibrary {
    /// Starts a sign-in: its page, to open in the login window or a browser.
    pub fn begin_sign_in(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let client = self.account.client_id.clone().filter(|_| !self.account.debug)?;
        match SignIn::new(&client) {
            Ok(s) => {
                let url = s.url.clone();
                self.account.sign_in = Some(s);
                self.account.last = None;
                cx.notify();
                Some(url)
            }
            Err(e) => {
                self.account.last = Some(Err(format!("{e:#}")));
                cx.notify();
                None
            }
        }
    }

    /// Ends the sign-in with the address it ended on (the login window prints it; the user may paste it), then reads the account.
    pub fn finish_sign_in(&mut self, address: String, cx: &mut Context<Self>) {
        let (Some(client), Some(sign_in)) = (self.account.client_id.clone(), self.account.sign_in.clone()) else {
            self.account.last = Some(Err(tr!("Open the sign-in page first").to_string()));
            cx.notify();
            return;
        };
        if self.account.signing_in {
            return;
        }
        self.account.signing_in = true;
        self.account.last = None;
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let code = sign_in.code_from(&address)?;
                    account::finish(&paths, &Net::default(), &client, &sign_in, &code)
                })
                .await;
            this.update(cx, |this, cx| {
                this.account.signing_in = false;
                match res {
                    Ok(a) => {
                        log::info!("Signed in to Xbox");
                        this.account.gamertag = Some(a.gamertag().to_string());
                        this.account.sign_in = None;
                        this.sync_account(true, cx);
                    }
                    Err(e) => this.account.last = Some(Err(format!("{e:#}"))),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Reads the account (`asked`: now, else at most once an hour).
    pub fn sync_account(&mut self, asked: bool, cx: &mut Context<Self>) {
        let Some(client) = self.account.client_id.clone() else { return };
        if !enabled(Source::Xbox, cx) || self.account.gamertag.is_none() || self.account.syncing || self.account.debug {
            return;
        }
        let paths = self.paths.clone();
        let due = XboxPrefs::load(&paths)
            .account_synced
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok())
            .is_none_or(|t| chrono::Utc::now() - t.with_timezone(&chrono::Utc) >= ACCOUNT_EVERY);
        if !asked && !due {
            return;
        }
        let installed: Vec<String> = self.found.as_ref().map(|f| f.games.iter().map(|g| g.family.clone()).collect()).unwrap_or_default();
        self.account.syncing = true;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let synced = live::sync(&paths, &Net::default(), &client, &installed)?;
                    heronite_data::json_store::update_if_changed::<XboxPrefs, _>(&paths.xbox(), |p| {
                        p.account_synced = Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
                        Ok(())
                    })?;
                    Ok::<_, anyhow::Error>(synced)
                })
                .await;
            this.update(cx, |this, cx| {
                this.account.syncing = false;
                if !enabled(Source::Xbox, cx) {
                    cx.notify();
                    return;
                }
                let outcome = match res {
                    Ok(s) => {
                        let a = s.applied;
                        if a.added > 0 {
                            this.count_games(cx);
                        }
                        if a.any() {
                            cx.emit(XboxLibraryEvent::Synced(Report { added: a.added, updated: a.updated + a.promoted }));
                        }
                        Ok(trn!(s.titles, "Read {n} title from the account.", "Read {n} titles from the account."))
                    }
                    Err(e) if e.is::<SignedOut>() => {
                        this.account.gamertag = None;
                        Err(tr!("Xbox signed you out. Sign in again to keep the play time up to date.").to_string())
                    }
                    Err(e) => {
                        log::warn!("Xbox account: {e:#}");
                        Err(format!("{e:#}"))
                    }
                };
                if asked || outcome.is_err() {
                    this.account.last = Some(outcome);
                } else if matches!(this.account.last, Some(Err(_))) {
                    // A quiet read that worked: an earlier failure is over.
                    this.account.last = None;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Forgets the account. What it brought stays in the Collection.
    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        // A read under way may renew the tokens and save them again.
        if self.account.syncing || self.account.signing_in {
            return;
        }
        match account::sign_out(&self.paths) {
            Ok(()) => {
                self.account.gamertag = None;
                // Microsoft still lets Heronite in until the user says no there.
                self.account.last = Some(Ok(tr!(
                    "Signed out. To also take away Heronite's access to your account, go to account.live.com/consent/Manage."
                )
                .to_string()));
            }
            Err(e) => self.account.last = Some(Err(format!("{e:#}"))),
        }
        cx.notify();
    }

    /// Settings → Library brought back one of the Xbox app's games (`removed_games::release` already let it in): the installed games and the account are read now.
    pub fn restored(&mut self, cx: &mut Context<Self>) {
        self.sync_quietly(cx);
        self.sync_account(true, cx);
    }
}

impl XboxLibrary {
    /// The user took one of the Xbox app's games out of the Collection.
    pub fn note_removed(&mut self, app_name: &str, cx: &mut Context<Self>) {
        self.in_collection = self.in_collection.saturating_sub(1);
        cx.notify();
        let (paths, app_name) = (self.paths.clone(), app_name.to_string());
        cx.background_spawn(async move {
            if let Err(e) = collection::mark_removed(&paths, &app_name) {
                log::warn!("Xbox games: could not remember that {app_name} was removed: {e:#}");
            }
        })
        .detach();
    }
}

impl Drop for XboxLibrary {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(cancel) = &self.building {
            cancel.request();
        }
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Opens the Xbox app, or its page in the Microsoft Store when it is not installed.
#[cfg(not(target_os = "linux"))]
pub fn open_xbox_app(installed: bool) -> std::io::Result<()> {
    if installed {
        heronite_platform::shell::open(format!(r"shell:AppsFolder\{}", heronite_xbox::XBOX_APP))
    } else {
        heronite_platform::shell::open(format!("ms-windows-store://pdp/?productid={}", heronite_xbox::XBOX_APP_STORE_ID))
    }
}

/// Opens a game's page in the Microsoft Store (where an Xbox game not installed here is installed): by its product id, else the Xbox app.
#[cfg(not(target_os = "linux"))]
pub fn open_store_page(product_id: Option<&str>) -> std::io::Result<()> {
    let valid = product_id.filter(|p| !p.is_empty() && p.len() <= 16 && p.chars().all(|c| c.is_ascii_alphanumeric()));
    match valid {
        Some(id) => heronite_platform::shell::open(format!("ms-windows-store://pdp/?productid={id}")),
        None => open_xbox_app(true),
    }
}

#[cfg(all(test, not(target_os = "linux")))]
mod tests {
    use super::{sync_blocking, DataPaths, Source, XboxPrefs};

    #[test]
    fn disabling_xbox_skips_queued_scans_and_discards_in_flight_results() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        Source::Xbox.set_enabled(&paths, false).unwrap();
        sync_blocking(&paths, || panic!("a queued job must not enumerate packages")).unwrap();
        Source::Xbox.set_enabled(&paths, true).unwrap();
        let (_, found) = sync_blocking(&paths, || {
            Source::Xbox.set_enabled(&paths, false).unwrap();
            heronite_xbox::Scan { xbox_app: true, ..Default::default() }
        })
        .unwrap();
        assert!(!found.xbox_app);
        assert!(XboxPrefs::load(&paths).last.is_none());
    }
}
