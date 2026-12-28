mod add_source;
mod console;
mod overview;
mod palette;
mod prefixes;
mod render;
mod source;
mod usage;

use heronite_i18n::tr;
use std::collections::{HashMap, HashSet};
use std::sync::Weak;
use std::time::Duration;

use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::Library;
use heronite_wine::{
    CheckMode, CheckOutcome, Job, JobEvent, JobKind, JobPhase, Repository, Source, WineConfig, WineManager, WineVersionInfo,
};

use super::{PageCtx, PageEvent};
use crate::ui::fields;

/// What the page shows beside its list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    /// Every installed build, whatever its source.
    Overview,
    Prefixes,
    /// The builds of `WineManagerPage::source` (what console mode shows
    /// instead of the overview).
    Source,
    AddSource,
}

/// "Check for updates": the sources that still have to answer.
#[derive(Default)]
struct Round {
    waiting: HashSet<String>,
    /// One could not be read: nothing is said to be up to date.
    failed: bool,
}

pub struct WineManagerPage {
    ctx: PageCtx,
    manager: WineManager,
    sources: Vec<Source>,
    source: Source,
    view: View,
    prefixes: prefixes::PrefixesState,
    usage: usage::Usage,
    usage_seq: u64,
    /// The library `usage` and the prefixes were read with.
    usage_lib: Weak<Library>,
    /// The menu of the default build is open.
    default_open: bool,
    round: Option<Round>,
    add_source: add_source::AddSourceState,
    releases: Vec<WineVersionInfo>,
    loaded: bool,
    search: Entity<InputState>,
    /// What was on screen last, on the desktop: the view and its source.
    drawn: Option<(View, Source)>,
    query: String,
    confirm_remove: Option<String>,
    /// Every version of the source is listed, not only the first ones.
    show_all: bool,
    download_to_steam: bool,
    /// Steam is a Flatpak: only new builds reach it.
    steam_flatpak: bool,
    auto_update_latest: bool,
    last_rev: u64,
    shown: bool,
    poll_task: Option<Task<()>>,
    offline: bool,
    limited: HashMap<String, u64>,
    /// Screenshot helper: fake jobs shown instead of real ones.
    fake: HashMap<String, Job>,
    console_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
    console_query: String,
    palette_pending: Option<String>,
}

fn release_date(release: &WineVersionInfo) -> String {
    heronite_data::text::format_timestamp(&release.date, heronite_data::text::DateLocale::current())
}

impl EventEmitter<PageEvent> for WineManagerPage {}

/// "21:04" for a Unix time in seconds.
fn local_time(unix: u64) -> String {
    chrono::DateTime::from_timestamp(unix as i64, 0)
        .map(|t| t.with_timezone(&chrono::Local).format(heronite_i18n::time_pattern()).to_string())
        .unwrap_or_default()
}

impl WineManagerPage {
    pub fn new(ctx: PageCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Shared with the automatic GE-Proton (`services::proton_setup`).
        let manager = crate::services::proton_setup::manager(cx);
        let search = fields::new_input(window, cx, "", tr!("Search versions..."));
        cx.subscribe_in(&search, window, |this, state, ev: &InputEvent, _window, cx| {
            if matches!(ev, InputEvent::Change) {
                this.query = state.read(cx).value().trim().to_lowercase();
                cx.notify();
            }
        })
        .detach();

        let debug = crate::env::value("HERONITE_DEBUG_WINE").unwrap_or_default();
        let debug_has = |k: &str| debug.split(',').any(|t| t == k);
        let debug_source = debug.split(',').find_map(|t| t.strip_prefix("source=")).map(str::to_owned);
        let sources: Vec<Source> = Repository::offered().iter().copied().map(Source::Builtin).collect();
        let initial_repo = debug_source
            .as_deref()
            .and_then(Repository::from_kind)
            .or(debug_has("ge").then_some(Repository::ProtonGe))
            .unwrap_or(Repository::offered()[0]);
        let add_source = add_source::AddSourceState::new(window, cx);
        let view = if debug_has("prefixes") {
            View::Prefixes
        } else if debug_has("add-source") {
            View::AddSource
        } else if debug_has("ge") || debug_source.is_some() {
            View::Source
        } else {
            View::Overview
        };
        let url_input = add_source.url.clone();
        cx.subscribe_in(&url_input, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                if this.add_source.probing || this.add_source.probe.is_some() || this.add_source.error.is_some() {
                    this.add_source.invalidate_probe();
                    this.add_source.name.update(cx, |s, cx| s.set_value("", window, cx));
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } => this.probe_custom_source(cx),
            _ => {}
        })
        .detach();

        let prefixes = prefixes::PrefixesState::new(window, cx);
        cx.subscribe_in(&prefixes.new_name, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.submit_new_prefix(window, cx);
            }
        })
        .detach();

        let mut this = Self {
            ctx,
            manager,
            sources,
            source: Source::Builtin(initial_repo),
            view,
            prefixes,
            usage: Default::default(),
            usage_seq: 0,
            usage_lib: Weak::new(),
            default_open: debug_has("default"),
            round: None,
            add_source,
            releases: Vec::new(),
            loaded: false,
            search,
            drawn: None,
            query: String::new(),
            confirm_remove: None,
            // `HERONITE_DEBUG_WINE=...,other`: every version is listed.
            show_all: debug_has("other"),
            download_to_steam: false,
            steam_flatpak: false,
            auto_update_latest: true,
            last_rev: 0,
            shown: false,
            poll_task: None,
            offline: crate::env::flag("HERONITE_WINE_OFFLINE"),
            limited: HashMap::new(),
            fake: HashMap::new(),
            console_list: Default::default(),
            layer: Default::default(),
            console_query: String::new(),
            palette_pending: None,
        };
        let auto_install = debug.split(',').find_map(|t| t.strip_prefix("install=")).map(str::to_owned);
        this.init(debug_has("progress"), debug_has("confirm"), debug_source, auto_install, cx);
        this.start_poll(cx);
        this
    }

    /// The Collection shows or hides the page.
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        if shown {
            // Games were installed, set up and hidden between visits, and
            // Settings → Storage removes builds too.
            self.shown_library(cx);
            if self.loaded {
                self.reload(cx);
            }
            self.check_console_source();
            self.poll(cx);
            self.start_poll(cx);
        }
    }

    /// Polls the manager (progress, finished jobs).
    fn start_poll(&mut self, cx: &mut Context<Self>) {
        self.poll_task = Some(cx.spawn(async move |this, cx| loop {
            let Ok((busy, shown)) = this.update(cx, |this, cx| {
                this.poll(cx);
                (this.manager.has_active_jobs(), this.shown)
            }) else {
                break;
            };
            let wait = match (shown, busy) {
                (true, true) => 150,
                (true, false) | (false, true) => 1000,
                (false, false) => 5000,
            };
            cx.background_executor().timer(Duration::from_millis(wait)).await;
        }));
    }

    /// Reads the cache and saved custom sources off the UI thread, then checks the source on screen.
    fn init(
        &mut self,
        fake_progress: bool,
        fake_confirm: bool,
        debug_source: Option<String>,
        auto_install: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let data_paths = self.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let (sources, releases, cfg, steam_flatpak) = cx
                .background_spawn(async move {
                    #[cfg(target_os = "linux")]
                    if let Err(e) = heronite_wine::store::register_xodus(&data_paths) {
                        log::warn!("registering Xodus Wine: {e}");
                    }
                    (
                        Source::offered(&data_paths),
                        heronite_wine::store::read_releases(&data_paths),
                        WineConfig::load(&data_paths),
                        heronite_wine::steam_link::steam_is_flatpak(&data_paths),
                    )
                })
                .await;
            this.update(cx, |this, cx| {
                this.sources = sources;
                if let Some(wanted) = &debug_source {
                    if let Some(found) = this.sources.iter().find(|s| s.kind() == wanted).cloned() {
                        this.source = found;
                    }
                }
                this.releases = releases;
                this.loaded = true;
                this.download_to_steam = cfg.download_proton_to_steam;
                this.steam_flatpak = steam_flatpak;
                this.auto_update_latest = cfg.auto_update_latest;
                if fake_progress {
                    this.install_fakes(fake_confirm);
                }
                if let Some(v) = &auto_install {
                    if let Some(r) = this.releases.iter().find(|r| &r.version == v) {
                        this.manager.start_install(r.clone());
                    }
                }
                match this.view {
                    View::Source => {
                        let active = this.source.clone();
                        this.check(&active, CheckMode::Auto);
                    }
                    _ => this.check_installed(CheckMode::Auto, cx),
                }
                this.check_console_source();
                this.load_usage(cx);
                this.run_palette_pending(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Shows `source` and checks it for new releases.
    fn select_source(&mut self, source: Source) {
        self.source = source.clone();
        self.show(View::Source);
        self.check(&source, CheckMode::Auto);
    }

    /// Shows the prefixes, read again from disk.
    fn select_prefixes(&mut self, cx: &mut Context<Self>) {
        self.show(View::Prefixes);
        self.load_usage(cx);
    }

    /// Console mode has no overview: it shows the builds of `source` from the
    /// start.
    fn check_console_source(&mut self) {
        if crate::console::active() {
            let source = self.source.clone();
            self.check(&source, CheckMode::Auto);
        }
    }

    /// Changes the view, dropping what was asked on the one before.
    fn show(&mut self, view: View) {
        self.view = view;
        self.confirm_remove = None;
        self.default_open = false;
        self.add_source.confirm_remove = None;
        self.prefixes.close_questions();
    }

    /// The Collection read its library again: games may be hidden now.
    pub fn library_changed(&mut self, cx: &mut Context<Self>) {
        if self.loaded {
            self.load_usage(cx);
        }
    }

    /// Checks the sources of the installed builds; the one to start from
    /// when nothing is installed.
    fn check_installed(&mut self, mode: CheckMode, cx: &mut Context<Self>) {
        let used = |s: &&Source| self.releases.iter().any(|r| r.installed() && r.kind == s.kind());
        let mut sources: Vec<Source> = self.sources.iter().filter(used).cloned().collect();
        if self.installed().is_empty() {
            sources.push(self.first_source());
        }
        if mode == CheckMode::Manual && !self.offline {
            self.round = Some(Round { waiting: sources.iter().map(|s| s.kind().to_owned()).collect(), failed: false });
        }
        for source in &sources {
            self.check(source, mode);
        }
        self.end_round(cx);
    }

    /// Asks the manager to check `source` (never when offline).
    fn check(&mut self, source: &Source, mode: CheckMode) {
        if !self.offline {
            self.manager.start_check(source.clone(), mode);
        }
    }

    fn checking(&self) -> bool {
        self.manager.checking(&self.source)
    }

    /// Why the list of the source on screen may stay empty.
    fn limited_until(&self) -> Option<u64> {
        self.limited.get(self.source.kind()).copied()
    }

    fn install_fakes(&mut self, confirm: bool) {
        let kind = self.source.kind();
        let mut candidates = self.releases.iter().filter(|r| r.kind == kind && r.downloadable() && !r.installed());
        if let Some(r) = candidates.next() {
            let total = r.downsize.unwrap_or(500_000_000);
            self.fake.insert(
                r.version.clone(),
                Job {
                    kind: JobKind::Install,
                    phase: JobPhase::Downloading {
                        percentage: 42.3,
                        downloaded: (total as f64 * 0.423) as u64,
                        total,
                        speed: 18_400_000.,
                        eta_secs: Some(21),
                    },
                },
            );
        }
        if let Some(r) = candidates.next() {
            self.fake.insert(r.version.clone(), Job { kind: JobKind::Install, phase: JobPhase::Unzipping });
        }
        if confirm {
            let here = |r: &&WineVersionInfo| r.installed() && (r.kind == kind || self.view != View::Source);
            if let Some(r) = self.releases.iter().find(here) {
                self.confirm_remove = Some(r.version.clone());
            }
        }
    }

    fn toast(&self, text: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        cx.emit(PageEvent::Toast(text.into(), error));
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        let rev = self.manager.revision();
        if rev == self.last_rev {
            return;
        }
        self.last_rev = rev;
        if log::log_enabled!(log::Level::Trace) {
            if let Some(r) = self.releases.iter().find_map(|r| self.manager.job(&r.version).map(|j| (r.version.clone(), j))) {
                log::trace!("wine manager poll: {} {:?}", r.0, r.1.phase);
            }
        }
        let mut reload = false;
        for ev in self.manager.take_events() {
            match ev {
                JobEvent::Installed { version, update } => {
                    let text = if update { tr!("{version} updated", version) } else { tr!("{version} installed", version) };
                    self.toast(text, false, cx);
                    reload = true;
                }
                JobEvent::Cancelled { version } => {
                    self.toast(tr!("Installation of {version} canceled", version), false, cx);
                }
                JobEvent::Removed { version } => {
                    self.toast(tr!("{version} uninstalled", version), false, cx);
                    reload = true;
                }
                JobEvent::Failed { version, message } => {
                    let first = message.lines().find(|l| !l.trim().is_empty()).unwrap_or(tr!("error")).trim().to_owned();
                    self.toast(format!("{version}: {first}"), true, cx);
                    reload = true;
                }
                JobEvent::Checked { source, mode, outcome } => {
                    let kind = source.kind();
                    let in_round = self.round.as_mut().is_some_and(|r| r.waiting.remove(kind));
                    // The first source to fail speaks for the round.
                    let first_failure = self.round.as_ref().is_none_or(|r| !r.failed);
                    let manual = mode == CheckMode::Manual;
                    if !matches!(outcome, CheckOutcome::RateLimited { .. }) {
                        self.limited.remove(kind);
                    }
                    match outcome {
                        CheckOutcome::Updated => reload = true,
                        CheckOutcome::UpToDate if manual && !in_round => self.toast(tr!("{kind} is up to date", kind), false, cx),
                        CheckOutcome::UpToDate => {}
                        CheckOutcome::RateLimited { until } => {
                            self.limited.insert(kind.to_owned(), until);
                            self.fail_round(in_round);
                            if manual && (!in_round || first_failure) {
                                let time = local_time(until);
                                self.toast(
                                    tr!("GitHub's limit for checking releases was reached. Try again after {time}.", time),
                                    true,
                                    cx,
                                );
                            }
                        }
                        CheckOutcome::Failed(message) => {
                            let first = message.lines().next().unwrap_or(tr!("error")).to_owned();
                            self.fail_round(in_round);
                            if !in_round || first_failure {
                                self.toast(tr!("Could not fetch {kind} releases: {error}", kind, error = first), true, cx);
                            }
                        }
                    }
                }
            }
        }
        if reload {
            self.reload(cx);
        } else {
            self.end_round(cx);
            self.run_palette_pending(cx);
        }
        cx.notify();
    }

    fn fail_round(&mut self, in_round: bool) {
        if let Some(round) = self.round.as_mut().filter(|_| in_round) {
            round.failed = true;
        }
    }

    /// Every source of "Check for updates" answered, and the releases are
    /// read: says so when there is nothing to update (the rows say the rest).
    fn end_round(&mut self, cx: &mut Context<Self>) {
        let Some(round) = self.round.take_if(|r| r.waiting.is_empty()) else { return };
        let installed = self.installed();
        if round.failed || installed.is_empty() || installed.iter().any(|r| r.has_update()) {
            return;
        }
        // A custom source removed since leaves its builds without one to ask.
        let unasked = |r: &&&WineVersionInfo| self.sources.iter().all(|s| s.kind() != r.kind);
        let unasked: Vec<&str> = installed.iter().filter(unasked).map(|r| r.version.as_str()).collect();
        let text = match unasked.is_empty() {
            true => tr!("Your builds are up to date").to_string(),
            false => tr!("No updates found. Not checked, as their source was removed: {builds}", builds = unasked.join(", ")),
        };
        self.toast(text, false, cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.usage.loaded = false;
        let data_paths = self.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let releases = cx.background_spawn(async move { heronite_wine::store::read_releases(&data_paths) }).await;
            this.update(cx, |this, cx| {
                this.releases = releases;
                this.load_usage(cx);
                this.end_round(cx);
                this.run_palette_pending(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn job(&self, version: &str) -> Option<Job> {
        self.manager.job(version).or_else(|| self.fake.get(version).cloned())
    }

    /// The build of `kind` to pick when unsure: its `-latest` entry, else its
    /// newest release.
    fn recommended(&self, kind: &str) -> Option<&WineVersionInfo> {
        let mut rows = self.releases.iter().filter(|r| r.kind == kind && r.downloadable());
        rows.clone().find(|r| r.version.ends_with("-latest")).or_else(|| rows.next())
    }

    fn set_download_to_steam(&mut self, value: bool, cx: &mut Context<Self>) {
        self.download_to_steam = value;
        let data_paths = self.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    WineConfig::set_download_proton_to_steam(&data_paths, value)?;
                    heronite_wine::steam_link::sync(&data_paths);
                    anyhow::Ok(())
                })
                .await;
            if let Err(e) = res {
                this.update(cx, |this, cx| {
                    this.download_to_steam = !value;
                    this.toast(tr!("Could not save the setting: {error}", error = format!("{e:#}")), true, cx);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    fn set_auto_update_latest(&mut self, value: bool, cx: &mut Context<Self>) {
        self.auto_update_latest = value;
        let data_paths = self.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { WineConfig::set_auto_update_latest(&data_paths, value) }).await;
            if let Err(e) = res {
                this.update(cx, |this, cx| {
                    this.auto_update_latest = !value;
                    this.toast(tr!("Could not save the setting: {error}", error = format!("{e:#}")), true, cx);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }
}

impl Render for WineManagerPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console(window, cx);
        }
        self.render_desktop(window, cx).into_any_element()
    }
}
