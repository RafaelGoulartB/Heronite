mod console;
mod lists;
mod palette;
mod stage;
mod timing;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use chrono::{Local, TimeZone};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::{CollectionGame, Library};
use heronite_epic::disk::{self, DiskSpace};
use heronite_epic::manager::{DmState, Snapshot};
use heronite_epic::progress::Progress;
use heronite_epic::queue::{DmElement, ElementKind};
use heronite_i18n::{tr, trc};
use heronite_images::ImageRef;

use super::shelf::{Chains, GameArt};
use super::{icon_action, side_nav, PageCtx, PageEvent};
use crate::icons::Icon;
use crate::services::widgets::{fmt_mib, fmt_percent};
use crate::services::{self, Downloads};
use crate::ui::controls::{icon_button_sm, ButtonKind};
use crate::ui::tooltip;
use timing::{current_eta, size_bytes, starts_in};

/// How soon a drive without room for the queue is looked at again.
const SHORT_AGAIN: Duration = Duration::from_secs(5);

pub struct DownloadsPage {
    svc: Entity<Downloads>,
    art: Entity<GameArt>,
    confirm_stop: Option<String>,
    /// The game the open sheet of console mode asks about stopping.
    stop_sheet: Option<String>,
    /// The history shows only what did not finish.
    only_failed: bool,
    /// The history shows more than its first rows.
    whole_history: bool,
    disk: Option<Drive>,
    waiting: lists::Waiting,
    console_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
}

/// The drive the queue downloads to.
struct Drive {
    /// The folder, the queue's length and how far its first element was.
    of: (String, usize, u32),
    /// What it has, and the bytes the queue still needs on it.
    space: Option<(DiskSpace, u64)>,
    /// Reads it; another one, or none, ends it.
    read: Task<()>,
}

impl EventEmitter<PageEvent> for DownloadsPage {}

impl DownloadsPage {
    pub fn new(ctx: PageCtx, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let svc = services::downloads(cx);
        cx.observe(&svc, |_, _, cx| cx.notify()).detach();
        let art = GameArt::get(&ctx.data_paths, &ctx.app, cx);
        cx.observe(&art, |_, _, cx| cx.notify()).detach();
        Self {
            svc,
            art,
            // `HERONITE_DEBUG_DOWNLOADS_STOP=<appName>`: the "Stop?" question open for that game.
            confirm_stop: crate::env::value("HERONITE_DEBUG_DOWNLOADS_STOP"),
            stop_sheet: None,
            only_failed: false,
            whole_history: false,
            disk: None,
            waiting: Default::default(),
            console_list: Default::default(),
            layer: Default::default(),
        }
    }
}

/// What an element is, where it comes from and its size: "Install · GOG ·
/// 2.38 GiB". What is not known, or is as always (Windows), is left out.
fn meta_line(el: &DmElement) -> String {
    let kind = match el.kind {
        ElementKind::Install if el.params.is_dlc() => tr!("DLC"),
        ElementKind::Install => trc!("download kind", "Install"),
        ElementKind::Update => trc!("download kind", "Update"),
    };
    let platform = match el.params.platform_to_install.as_str() {
        p if p.is_empty() || p.eq_ignore_ascii_case("windows") => String::new(),
        "linux" => "Linux".to_owned(),
        other => other.to_owned(),
    };
    let size = el.params.size.as_deref().filter(|_| size_bytes(el).is_some()).map(heronite_epic::util::localize_size);
    let parts = [kind.to_owned(), store_of(el), platform, size.unwrap_or_default()];
    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" \u{b7} ")
}

/// The store of `el`, when its downloads start over after a pause or a stop.
fn starts_over(el: &DmElement) -> Option<String> {
    services::downloads::starts_over(el).then(|| store_of(el))
}

fn store_of(el: &DmElement) -> String {
    match el.params.runner.as_str() {
        services::extensions::STORE_RUNNER => services::extensions::store_of(el).unwrap_or_default(),
        runner => store_name(runner).to_owned(),
    }
}

/// Whether stopping `el` can delete what it brought: an update or a DLC has no
/// folder of its own, and a store that keeps nothing cleans up by itself.
fn can_delete(el: &DmElement) -> bool {
    el.partial_folder().is_some() && starts_over(el).is_none()
}

/// The store of a runner (a brand: not translated).
fn store_name(runner: &str) -> &'static str {
    services::downloads::Store::from_runner(runner).map_or("Epic Games", services::downloads::Store::name)
}

/// A failure as the history shows it: the tool's message without its log
/// prefixes, lines joined.
fn failure_reason(error: &str) -> String {
    let strip = |line: &str| {
        let line = line.strip_prefix('[').and_then(|l| l.split_once("] ")).map_or(line, |(_, rest)| rest);
        ["ERROR: ", "CRITICAL: "].iter().find_map(|p| line.strip_prefix(p)).unwrap_or(line).trim().to_string()
    };
    let lines: Vec<String> = error.lines().map(strip).filter(|l| !l.is_empty()).collect();
    lines.join(" \u{b7} ")
}

/// Whether `error` says the drive was full: legendary's words, or the ones
/// Heronite kept of another tool, in the language it had then.
fn disk_was_full(error: &str) -> bool {
    let ours = [tr!("Not enough disk space"), tr!("Not enough disk space to install this game")];
    let lower = error.to_lowercase();
    lower.contains("disk space") || lower.contains("free space") || ours.iter().any(|text| error.contains(text))
}

fn date_text(ms: u64) -> String {
    Local.timestamp_millis_opt(ms as i64).single().map(|d| heronite_data::text::DateLocale::current().date_time(d)).unwrap_or_default()
}

fn progress_text(p: &Progress) -> String {
    tr!(
        "{percent} - {downloaded} downloaded - {down} MiB/s download - {disk} MiB/s disk - ETA {eta}",
        percent = fmt_percent(p.percent),
        downloaded = fmt_mib(p.downloaded_mib),
        down = heronite_i18n::decimal(p.down_speed, 2),
        disk = heronite_i18n::decimal(p.disk_speed, 2),
        eta = if p.eta.is_empty() { "--:--:--" } else { p.eta.as_str() }
    )
}

struct Overview {
    snap: Snapshot,
    progress: Option<Progress>,
    /// Paused because the connection dropped.
    offline: bool,
    /// The extension that paused the queue.
    paused_by: Option<String>,
    speed: f64,
    current_eta: Option<u64>,
    starts: Vec<Option<u64>>,
    /// The keys of the games with an update to queue.
    updates: Vec<String>,
}

impl Overview {
    fn read(svc: &Downloads, lib: Option<&Library>) -> Self {
        let snap = svc.snapshot().clone();
        let cur = snap.queue.first();
        let progress = cur.and_then(|c| svc.progress_of(&c.params.app_name).cloned());
        let samples = cur.map(|c| svc.speed_samples(&c.params.app_name));
        let recent: Vec<f32> = samples.map(|s| s.iter().rev().take(10).copied().filter(|v| *v > 0.).collect()).unwrap_or_default();
        let speed = if recent.is_empty() {
            progress.as_ref().map_or(0., |p| p.down_speed)
        } else {
            recent.iter().map(|v| *v as f64).sum::<f64>() / recent.len() as f64
        };
        let running = snap.state == DmState::Running;
        let current_eta = cur.filter(|_| running).and_then(|c| current_eta(c, progress.as_ref(), speed));
        let starts = match current_eta {
            Some(eta) => starts_in(eta, &snap.queue[1..], speed),
            None => Vec::new(),
        };
        Self {
            offline: svc.paused_offline(),
            paused_by: svc.paused_by_extension().map(crate::ui::hui::ext_display_name),
            updates: shown_updates(svc, lib),
            snap,
            progress,
            speed,
            current_eta,
            starts,
        }
    }

    /// The history, last first, without the games hidden since.
    fn history<'a>(&'a self, games: &Games) -> Vec<&'a DmElement> {
        let mut finished: Vec<&DmElement> = self.snap.finished.iter().filter(|e| games.may_show(e)).collect();
        finished.sort_by_key(|e| std::cmp::Reverse(e.end_time));
        finished
    }

    /// The running element went on from an earlier start and did not say yet
    /// how far it is: what it still needs is not known.
    fn rest_unknown(&self) -> bool {
        self.progress.is_none() && self.snap.queue.first().is_some_and(|e| e.start_time > 0 && starts_over(e).is_none())
    }
}

/// The games of the page as the Collection has them now.
struct Games {
    /// `None` while it loads.
    lib: Option<Arc<Library>>,
    chains: Chains,
    /// The DLCs and the namespaces of the hidden games in the queue and the
    /// history: a store that was left does not tell whose a DLC is any more.
    hidden_kin: HashSet<String>,
}

fn namespace(el: &DmElement) -> Option<&str> {
    el.params.game_info.get("namespace")?.as_str().filter(|n| !n.is_empty())
}

impl Games {
    fn new(lib: Option<Arc<Library>>, chains: Chains, snap: &Snapshot) -> Self {
        let hidden = |e: &&DmElement| lib.as_ref().is_some_and(|lib| lib.leaves_out(&e.params.app_name));
        let mut hidden_kin = HashSet::new();
        for el in snap.queue.iter().chain(&snap.finished).filter(hidden) {
            hidden_kin.extend(el.params.install_dlcs.iter().cloned());
            hidden_kin.extend(namespace(el).map(str::to_owned));
        }
        Self { lib, chains, hidden_kin }
    }

    fn get(&self, key: &str) -> Option<&Arc<CollectionGame>> {
        self.lib.as_ref()?.get(key)
    }

    /// The name its game has in the Collection, else the store's.
    fn title(&self, el: &DmElement) -> String {
        self.get(&play_key(el)).map_or_else(|| el.params.title(), |g| g.title.clone())
    }

    /// Whether the history may name `el`: not while its game is hidden, nor
    /// before the library says which ones are.
    fn may_show(&self, el: &DmElement) -> bool {
        let kin = |name: &str| self.hidden_kin.contains(name);
        let of_hidden = el.params.is_dlc() && (kin(&el.params.app_name) || namespace(el).is_some_and(kin));
        !of_hidden && self.lib.as_ref().is_some_and(|lib| !lib.leaves_out(&el.params.app_name))
    }

    /// Where the cover of `el` is looked for: its game's in the Collection,
    /// else the store's. `None` while the first is being looked up.
    fn chain(&self, el: &DmElement) -> Option<Vec<ImageRef>> {
        let own = self.chains.get(&play_key(el))?;
        Some(if own.is_empty() { el.params.cover().map(ImageRef::Url).into_iter().collect() } else { own.clone() })
    }
}

/// The updates the Collection shows a game for: a hidden one's stays unsaid
/// here, and is left to the game itself.
fn shown_updates(svc: &Downloads, lib: Option<&Library>) -> Vec<String> {
    let mut keys = svc.updates_to_queue();
    keys.retain(|key| lib.is_some_and(|lib| lib.get(key).is_some()));
    keys
}

/// The app name in a Collection's key.
fn app_of(key: &str) -> String {
    key.split_once('_').map_or(key, |(_, app)| app).to_owned()
}

/// The Collection's key of an element's game (`runner_appName`).
fn play_key(el: &DmElement) -> String {
    let runner = if el.params.runner.is_empty() { "legendary" } else { el.params.runner.as_str() };
    format!("{runner}_{}", el.params.app_name)
}

/// The folder an element installs into, when it is a real one on this PC.
fn folder_of(el: &DmElement) -> Option<String> {
    let base = el.params.path.trim_matches('\'');
    if !std::path::Path::new(base).is_absolute() {
        return None;
    }
    match el.params.folder_name() {
        Some(folder) if el.kind == ElementKind::Install && !el.params.is_dlc() => {
            Some(std::path::Path::new(base).join(folder).to_string_lossy().into_owned())
        }
        _ => Some(base.to_string()),
    }
}

impl DownloadsPage {
    fn header_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let (can_refresh, refreshing) = {
            let s = self.svc.read(cx);
            (s.can_refresh_any(cx), s.is_refreshing_any())
        };
        let check = can_refresh.then(|| {
            let label = if refreshing { tr!("Checking\u{2026}") } else { tr!("Check for updates") };
            let svc = self.svc.downgrade();
            icon_button_sm("dm-check-updates", ButtonKind::Glass, Icon::Refresh, label, !refreshing, move |_, _, cx| {
                svc.update(cx, |s, cx| s.refresh_all_stores(cx)).ok();
            })
        });
        let settings = icon_action("dm-settings", Icon::Tune, true)
            .tooltip(tooltip(tr!("Download settings")))
            .on_click(cx.listener(|_, _, _, cx| open_settings(super::settings::Section::Downloads, cx)));
        div().flex().flex_none().items_center().gap(px(8.)).children(check).child(settings).into_any_element()
    }

    /// What downloads, and the games it is about.
    fn read(&self, cx: &mut Context<Self>) -> (Overview, Games) {
        let lib = GameArt::library(cx);
        let o = Overview::read(self.svc.read(cx), lib.as_deref());
        let keys = o.snap.queue.iter().chain(&o.snap.finished).map(play_key).chain(o.updates.iter().cloned()).collect();
        let chains = self.art.update(cx, |a, cx| a.chains(keys, cx));
        let games = Games::new(lib, chains, &o.snap);
        (o, games)
    }

    /// The cover of `el`, `w` wide; `None` while it loads.
    fn cover(&self, el: &DmElement, games: &Games, w: f32, window: &Window, cx: &mut Context<Self>) -> Option<ImageSource> {
        let chain = games.chain(el)?;
        self.art.update(cx, |a, cx| a.cover(&play_key(el), &chain, w, window.scale_factor(), cx))
    }

    /// The page went out of sight: the drive is looked at again when it is
    /// back, as room may have been made meanwhile.
    pub fn hidden(&mut self) {
        if let Some(drive) = &mut self.disk {
            (drive.of.1, drive.read) = (0, Task::ready(()));
        }
    }

    /// Reads what the drive of the running element has free, and what the
    /// queue still takes of it, again (off the UI thread) when the queue
    /// changes, every two hundredths of the way, and every few seconds while
    /// it is not enough: the user makes room.
    fn watch_disk(&mut self, o: &Overview, cx: &mut Context<Self>) {
        let Some(first) = o.snap.queue.first() else {
            self.disk = None;
            return;
        };
        let path = first.params.path.trim_matches('\'').to_string();
        let step = o.progress.as_ref().map_or(0, |p| (p.percent / 2.) as u32);
        let of = (path.clone(), o.snap.queue.len(), step);
        if self.disk.as_ref().is_some_and(|d| d.of == of) {
            return;
        }
        let needs = Arc::new(self.svc.read(cx).queued_needs(""));
        // The numbers of a moment ago stay until the new ones are here.
        let space = self.disk.take().filter(|d| d.of.0 == path).and_then(|d| d.space);
        let read = cx.spawn(async move |this, cx| loop {
            let (path, needs) = (path.clone(), needs.clone());
            let space = cx.background_spawn(async move { disk::check(&path).map(|space| (space, disk::reserved_on(&path, &needs))) }).await;
            let short = space.as_ref().is_some_and(|(space, needs)| *needs > space.free);
            let shown = this.update(cx, |this, cx| {
                if let Some(drive) = &mut this.disk {
                    drive.space = space;
                }
                cx.notify();
            });
            if shown.is_err() || !short {
                return;
            }
            cx.background_executor().timer(SHORT_AGAIN).await;
        });
        self.disk = Some(Drive { of, space, read });
    }
}

/// Goes to a section of the Settings.
fn open_settings(section: super::settings::Section, cx: &mut Context<DownloadsPage>) {
    super::settings::request_section(section, cx);
    cx.emit(PageEvent::Navigate(super::Page::Settings));
}

impl Render for DownloadsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console(window, cx);
        }
        let (o, games) = self.read(cx);
        self.watch_disk(&o, cx);
        // The question was about a game that ended meanwhile.
        let other = |app: &String| match o.snap.queue.first() {
            Some(cur) => cur.params.app_name != *app,
            None => o.snap.finished.iter().any(|e| e.params.app_name == *app),
        };
        self.confirm_stop = self.confirm_stop.take().filter(|app| !other(app));
        let body = if o.snap.queue.is_empty() && o.snap.finished.is_empty() && o.updates.is_empty() {
            stage::empty_page(cx)
        } else {
            let updates = self.render_updates(&o, &games, window, cx);
            let stage = self.render_stage(&o, &games, updates.is_some(), window, cx);
            let queue = self.render_queue(&o, &games, window, cx);
            let history = self.render_history(&o, &games, window, cx);
            div().flex().flex_col().w_full().children(stage).children(queue).children(updates).children(history)
        };
        self.art.update(cx, |a, _| a.trim(window));
        let lead = tr!("Installs and updates from your stores, one at a time.");
        let header = side_nav::header(Icon::Download, tr!("Downloads"), [], lead, Some(self.header_actions(cx)));
        side_nav::sheet("page-downloads", None, header, window, cx, body).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use heronite_epic::queue::{DmElement, ElementKind, InstallParams};
    use serde_json::json;

    #[test]
    fn failure_reasons_lose_the_log_prefixes() {
        let why = "[DLManager] ERROR: Not enough available disk space!\n\n[cli] ERROR: Installation failed";
        assert_eq!(super::failure_reason(why), "Not enough available disk space! \u{b7} Installation failed");
        assert_eq!(super::failure_reason("nile exited with Some(1)"), "nile exited with Some(1)");
        assert!(super::disk_was_full(why) && !super::disk_was_full("nile exited with Some(1)"));
    }

    #[test]
    fn a_line_leaves_out_what_is_not_known() {
        let line = |kind, runner: &str, platform: &str, size: Option<&str>, info| {
            let params = InstallParams {
                runner: runner.into(),
                platform_to_install: platform.into(),
                size: size.map(Into::into),
                game_info: info,
                ..Default::default()
            };
            super::meta_line(&DmElement::new(kind, params))
        };
        assert_eq!(line(ElementKind::Install, "legendary", "Windows", Some("2 GiB"), json!({})), "Install \u{b7} Epic Games \u{b7} 2 GiB");
        assert_eq!(line(ElementKind::Update, "gog", "linux", None, json!({})), "Update \u{b7} GOG \u{b7} Linux");
        assert_eq!(line(ElementKind::Install, "", "", Some("?"), json!({"install": {"is_dlc": true}})), "DLC \u{b7} Epic Games");
    }
}
