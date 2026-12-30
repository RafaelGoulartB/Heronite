mod source;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::steam_owned::SteamSource;
use heronite_i18n::{tr, trn};
use heronite_steam::ClientApiFlag;

use super::commands::{CommandCtx, PageCommand, PaletteCommands};
use super::methods::{self, Tone};
use super::shelf::{covers_width, Of, Shelf};
use super::store_reading::StoreReading;
use super::{stores, Page, PageCtx, PageEvent};
use crate::console::kit::{self, u};
use crate::console::layers::HasLayer;
use crate::console::list::{Outcome, Row};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::icons::Icon;
use crate::services::steam_library::{SourceChange, SteamLibrary, SteamLibraryEvent, SteamState};
use crate::theme;
use crate::ui::controls::{icon_button_sm, ButtonKind};

pub struct SteamPage {
    svc: Entity<SteamLibrary>,
    setup: Option<source::WebSetup>,
    web_button: FocusHandle,
    confirm_forget: bool,
    console_list: crate::console::list::ListNav,
    reading: StoreReading,
    layer: crate::console::Layer,
    shelf: Shelf,
    _subs: Vec<Subscription>,
}

impl EventEmitter<PageEvent> for SteamPage {}

const KEYWORDS: &str = "steam valve library import games biblioteca importar jogos";

/// "Read on 13 Oct, 14:02" for an RFC 3339 date.
fn read_at(updated_at: &str) -> Option<String> {
    let t = chrono::DateTime::parse_from_rfc3339(updated_at).ok()?.with_timezone(&chrono::Local);
    Some(tr!("Last read {when}", when = heronite_data::text::DateLocale::current().date_time(t)))
}

/// The confirmation of "Remove Steam games": `n` games, and whether
/// reading Steam is on (removing then turns it off too).
pub(super) fn remove_message(n: usize, reading: bool) -> String {
    let mut said = vec![
        trn!(n, "Remove {n} Steam game from the Collection?", "Remove {n} Steam games from the Collection?").to_string(),
        tr!("Nothing is uninstalled and Steam is not touched. Playtime, status and Collection images for them are deleted.").to_string(),
        tr!("Games you added yourself or got from other stores stay. If you own one on Steam too, it only loses its link to Steam's copy.")
            .to_string(),
    ];
    if reading {
        said.push(tr!("Reading your Steam library turns off, so they do not come back. You can turn it on again.").to_string());
    }
    said.join(" ")
}

pub(super) fn removal_result(s: &SteamLibrary) -> Option<(String, Tone)> {
    match &s.removal {
        Some(Ok(r)) => {
            let mut said = Vec::new();
            if r.removed > 0 {
                said.push(
                    trn!(r.removed, "Removed {n} Steam game from the Collection.", "Removed {n} Steam games from the Collection.")
                        .to_string(),
                );
            }
            if r.running > 0 {
                said.push(
                    trn!(
                        r.running,
                        "{n} Steam game is running and stays. Remove it once it closes.",
                        "{n} Steam games are running and stay. Remove them once they close."
                    )
                    .to_string(),
                );
            }
            if !said.is_empty() {
                return Some((said.join(" "), if r.running == 0 { Tone::Good } else { Tone::Warning }));
            }
        }
        Some(Err(e)) => return Some((tr!("Could not remove every Steam game: {err}", err = e.as_str()), Tone::Warning)),
        None => {}
    }
    None
}

impl HasLayer for SteamPage {
    fn layer_mut(&mut self) -> &mut crate::console::Layer {
        &mut self.layer
    }
}

impl SteamPage {
    pub fn new(ctx: PageCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let svc = crate::services::steam_library(cx);
        stores::watch(cx);
        let subs = vec![
            cx.observe(&svc, |_, _, cx| cx.notify()),
            cx.subscribe_in(&svc, window, |this, _, ev: &SteamLibraryEvent, window, cx| match ev {
                SteamLibraryEvent::SourceChanged => {
                    if this.setup.take().is_some() || this.confirm_forget {
                        window.focus(&this.web_button, cx);
                    }
                    this.confirm_forget = false;
                    cx.notify();
                }
                SteamLibraryEvent::Imported(report) if report.changed() => cx.emit(PageEvent::LibraryChanged),
                SteamLibraryEvent::Imported(_) | SteamLibraryEvent::Dlc => {}
                SteamLibraryEvent::Removed => cx.emit(PageEvent::LibraryChanged),
            }),
        ];
        svc.update(cx, |s, cx| {
            s.check(cx);
            s.reload(cx);
        });
        let shelf = Shelf::new(Of::Store("Steam"), &ctx.data_paths, &ctx.app, cx);
        let reading = StoreReading::steam(svc.clone(), cx);
        let this = Self {
            svc,
            setup: None,
            web_button: cx.focus_handle().tab_stop(true),
            confirm_forget: false,
            console_list: Default::default(),
            reading,
            layer: Default::default(),
            shelf,
            _subs: subs,
        };
        // `HERONITE_DEBUG_STEAM_REMOVE=busy` shows "Removing…" without removing anything (for screenshots).
        if crate::env::value("HERONITE_DEBUG_STEAM_REMOVE").as_deref() == Some("busy") {
            this.svc.update(cx, |s, _| s.removing = true);
        } else if crate::env::flag("HERONITE_DEBUG_STEAM_REMOVE") {
            // Any other value shows the confirmation of "Remove Steam games".
            if crate::console::active() {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                    this.update(cx, |this, cx| this.reading.console_confirm(&mut this.layer, cx)).ok();
                })
                .detach();
            }
        }
        this
    }

    /// Checks again whether Steam can be read (the page was shown again).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.svc.update(cx, |s, cx| {
            s.check(cx);
            s.reload(cx);
        });
    }

    fn read_now(&mut self, cx: &mut Context<Self>) {
        self.svc.update(cx, |s, cx| s.sync(cx));
    }

    /// The status of the client.
    fn status(&self, cx: &App) -> (String, Tone) {
        let (text, tone) = match self.svc.read(cx).state() {
            SteamState::Off => (tr!("Off"), Tone::Neutral),
            SteamState::Web => (tr!("Steam Web API"), Tone::Good),
            SteamState::WebError => (tr!("Could not connect"), Tone::Warning),
            SteamState::Checking => (tr!("Checking Steam\u{2026}"), Tone::Neutral),
            SteamState::Connected => (tr!("Steam is running"), Tone::Good),
            // A read asked for while Steam does not answer fails at once: not "running".
            SteamState::Reading => (tr!("Reading\u{2026}"), Tone::Accent),
            SteamState::Closed => (tr!("Steam is closed"), Tone::Neutral),
            SteamState::Opening => (tr!("Steam is starting"), Tone::Accent),
            SteamState::Restarting => (tr!("Restarting Steam\u{2026}"), Tone::Accent),
            SteamState::NotAnswering => (tr!("Steam is not answering"), Tone::Warning),
            SteamState::NeedsRestart => (tr!("Restart Steam once"), Tone::Warning),
            SteamState::Blocked => (tr!("Blocked by another tool"), Tone::Warning),
            SteamState::PortTaken => (tr!("Port in use"), Tone::Warning),
            SteamState::Failed => (tr!("Could not connect"), Tone::Warning),
            SteamState::NotInstalled => (tr!("Steam not found"), Tone::Neutral),
        };
        (text.to_string(), tone)
    }

    fn explanation(&self, cx: &App) -> Option<String> {
        let s = self.svc.read(cx);
        if s.state() == SteamState::PortTaken {
            return s.taken.as_ref().map(heronite_steam::port_taken_message);
        }
        let text = match s.state() {
            SteamState::Off => {
                let mut said = tr!("Reading is off: Heronite adds no Steam game by itself. Turn it on to bring your library in again.").to_string();
                if s.removable > 0 {
                    said.push(' ');
                    said.push_str(&trn!(
                        s.removable,
                        "{n} Steam game added before is still in your Collection.",
                        "{n} Steam games added before are still in your Collection."
                    ));
                }
                return Some(said);
            }
            // Said only when the flag file is there: another tool may hold its place.
            SteamState::Closed => Some(match s.flag {
                Some(ClientApiFlag::On) => {
                    tr!("Open Steam and Heronite reads your library by itself. The access it needs is turned on already: no restart.")
                }
                Some(ClientApiFlag::Blocked) => tr!(
                    "Open Steam and Heronite reads your library by itself, if Steam lets it: another tool on this PC (Millennium, for example) decides whether Steam opens the access Heronite needs."
                ),
                _ => tr!("Open Steam and Heronite reads your library by itself."),
            }),
            SteamState::Blocked => Some(heronite_steam::blocked_message()),
            SteamState::Opening => Some(tr!("Steam is starting. If it asks, sign in: your library is read as soon as Steam is ready.")),
            SteamState::NotAnswering => Some(tr!(
                "Steam is open but does not let Heronite read its library yet. If it is updating or asking you to sign in, finish that: the library is read by itself. Otherwise restart Steam once. Read library now shows what went wrong."
            )),
            SteamState::NeedsRestart => Some(tr!(
                "Steam was open before Heronite could turn on the access it needs. Restart it once (games running from Steam close), or wait: your library comes in the next time Steam opens."
            )),
            SteamState::Failed => Some(tr!(
                "Steam restarted but did not turn on the access Heronite needs, so it is not asked again. Your installed Steam games still show in the Collection."
            )),
            SteamState::NotInstalled => {
                Some(tr!("Steam was not found on this PC. Install Steam and sign in, then open it: Heronite reads your library by itself."))
            }
            _ => None,
        };
        text.map(str::to_string)
    }

    /// The button the status calls for: open Steam, restart it, or read.
    fn main_action(&self, cx: &App) -> (&'static str, &'static str, bool) {
        let s = self.svc.read(cx);
        match s.state() {
            SteamState::Closed => ("open", tr!("Open Steam"), true),
            // Blocked: once the other tool lets the access open, a restart brings it.
            // PortTaken: once the other program let the port go, a restart opens it.
            SteamState::NeedsRestart | SteamState::NotAnswering | SteamState::Blocked | SteamState::PortTaken => {
                ("restart", tr!("Restart Steam"), heronite_steam::can_restart())
            }
            SteamState::Restarting => ("restart", tr!("Restarting\u{2026}"), false),
            SteamState::Reading => ("read", tr!("Reading\u{2026}"), false),
            state => ("read", tr!("Read library now"), matches!(state, SteamState::Connected | SteamState::Opening)),
        }
    }

    fn run_action(&mut self, id: &str, cx: &mut Context<Self>) {
        match id {
            "open" => self.svc.update(cx, |s, cx| s.open(cx)),
            "restart" => self.svc.update(cx, |s, cx| s.restart(cx)),
            "read" => self.read_now(cx),
            "use-pc" => self.svc.update(cx, |s, cx| s.change_source(SourceChange::UseClient, cx)),
            "use-web" => self.svc.update(cx, |s, cx| s.change_source(SourceChange::UseSaved, cx)),
            _ => {}
        }
    }

    fn summary_line(&self, cx: &App) -> String {
        let steam = self.svc.read(cx);
        let s = &steam.summary;
        if !steam.enabled() && s.updated_at.is_none() {
            if steam.removable > 0 {
                return trn!(steam.removable, "{n} game in your Collection", "{n} games in your Collection");
            }
            return tr!("Reading is off: only the games you add yourself, and what other stores bring, are in the Collection.").to_string();
        }
        if s.updated_at.is_none() {
            if steam.web_active() || steam.state() == SteamState::NotInstalled {
                return tr!("Choose a source to bring your Steam games into the Collection.").into();
            }
            return tr!("Not read yet: only your installed Steam games are in the Collection.").to_string();
        }
        let mut parts =
            vec![trn!(s.games, "{n} game in your library", "{n} games in your library"), super::store::installed_count(s.installed)];
        let missing = s.games.saturating_sub(s.installed);
        if missing > 0 {
            parts.push(super::store::not_installed_count(missing));
        }
        if let Some(at) = s.updated_at.as_deref().and_then(read_at) {
            parts.push(at);
        }
        if s.source == SteamSource::Account {
            parts.push(tr!("From your Steam account").to_string());
        }
        parts.join("  \u{b7}  ")
    }

    /// The outcome of the last read asked for here.
    fn result_line(&self, cx: &App) -> Option<(String, bool)> {
        let s = self.svc.read(cx);
        if let Some(e) = &s.error {
            return Some((e.clone(), true));
        }
        if s.removal.is_some() || s.removing {
            return None;
        }
        if !s.syncing && s.last.is_none() && s.web_needs_unlock() {
            return Some((tr!("Choose “{action}” to unlock your Steam key for this session.", action = tr!("Read library now")), false));
        }
        match s.last.as_ref()? {
            Ok(r) => {
                let mut said: Vec<String> = Vec::new();
                if r.added > 0 {
                    said.push(trn!(r.added, "Added {n} game to the Collection.", "Added {n} games to the Collection.").to_string());
                }
                if r.hidden_added > 0 {
                    said.push(
                        trn!(
                            r.hidden_added,
                            "Added {n} game you hid in Steam, hidden here too",
                            "Added {n} games you hid in Steam, hidden here too"
                        )
                        .to_string(),
                    );
                }
                if said.is_empty() {
                    said.push(tr!("The Collection already has every game of your library.").to_string());
                }
                Some((said.join("  \u{b7}  "), false))
            }
            Err(e) => Some((e.clone(), true)),
        }
    }

    fn console_rows(&self, cx: &App) -> Vec<Row> {
        let (status, _) = self.status(cx);
        let (action, label, enabled) = self.main_action(cx);
        let s = self.svc.read(cx);
        let mut rows = self.reading.console_rows(cx);
        rows.push(
            Row::action("read", if s.syncing { tr!("Reading…") } else { tr!("Read library now") })
                .desc(self.summary_line(cx))
                .icon(Icon::Refresh)
                .enabled(!s.syncing && !s.changing_source && s.enabled()),
        );
        rows.push(Row::header(tr!("Library source")));
        if s.web_active() {
            rows.push(Row::info("status", tr!("Steam Web API"), status).icon(Icon::CloudSync));
        } else {
            rows.push(Row::info("status", tr!("From Steam on this PC"), status).icon(Icon::Computer));
            if action != "read" {
                rows.push(Row::action(action, label).icon(Icon::Refresh).enabled(enabled));
            }
            if let Some(text) = self.explanation(cx) {
                rows.push(Row::info("why", "Steam", text));
            }
        }
        if let Some((text, _)) = self.result_line(cx) {
            rows.push(Row::info("result", text, ""));
        }
        if !s.web_active() {
            rows.push(Row::header(tr!("Other methods")));
            if s.web_id().is_some() {
                rows.push(
                    Row::action("use-web", tr!("Use Web API"))
                        .desc(tr!("Optional"))
                        .icon(Icon::CloudSync)
                        .enabled(s.can_change_source() && s.enabled()),
                );
            }
        }
        if s.web_id().is_none() {
            rows.push(
                Row::info("web-setup", tr!("Steam Web API"), tr!("Optional"))
                    .desc(tr!("Set up your Steam ID and API key in desktop mode."))
                    .icon(Icon::CloudSync),
            );
        } else if s.source_error.is_some() || s.state() == SteamState::WebError {
            rows.push(
                Row::info("web-setup", tr!("Steam Web API"), tr!("Set up your Steam ID and API key in desktop mode."))
                    .icon(Icon::CloudSync),
            );
        }
        if let Some(error) = &s.source_error {
            rows.push(Row::info("source-error", error.clone(), ""));
        }
        if s.web_active() {
            rows.push(Row::header(tr!("Other methods")));
            rows.push(Row::action("use-pc", tr!("Use this PC")).icon(Icon::Computer).enabled(s.can_change_source()));
        }
        rows
    }

    fn render_console(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.console_rows(cx);
        let list = self.console_list.render_cards("steam-console", &rows, !self.layer.is_open());
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(u(76.))
                    .px(u(46.))
                    .gap(u(36.))
                    .child(kit::wordmark(&stores::title().to_uppercase()))
                    .child(stores::console_tabs(Page::Steam))
                    .child(div().flex_1())
                    .child(kit::clock()),
            )
            .child(div().flex().flex_col().flex_1().min_h_0().px(u(46.)).pb(u(16.)).child(list))
            .children(self.layer.view())
            .into_any_element()
    }
}

impl Render for SteamPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console(cx);
        }
        let (syncing, reading) = {
            let s = self.svc.read(cx);
            (s.syncing || s.changing_source, s.enabled())
        };
        let read = icon_button_sm(
            "steam-read",
            ButtonKind::Glass,
            Icon::Refresh,
            if syncing { tr!("Reading\u{2026}") } else { tr!("Read library now") },
            !syncing && reading,
            cx.listener(|this, _, _, cx| this.run_action("read", cx)),
        );
        let width = stores::content_width(window);
        let covers = self.shelf.render(covers_width(width), window, cx);
        let result = self.result_line(cx).map(|(text, error)| {
            let color: Hsla = if error { theme::danger_text().into() } else { theme::text_primary().into() };
            div().py(px(12.)).text_size(px(13.)).line_height(px(19.)).text_color(color).child(text).into_any_element()
        });
        let mut line = self.summary_line(cx);
        // Zero until the library was read once: nothing to compare with.
        let owned = self.svc.read(cx).summary.games;
        if let Some(shown) = stores::shown_line(owned, self.shelf.count(cx)) {
            line = format!("{line}  \u{b7}  {shown}");
        }
        let games = self.reading.card(line, read, covers, result, cx);
        let body = div().flex().flex_col().child(games).child(self.render_sources(cx));
        let lead = tr!("Choose how Heronite syncs your Steam library and playtime.");
        div()
            .size_full()
            .relative()
            .child(stores::sheet("steam-page", Page::Steam, lead, window, cx, body))
            .children(self.reading.dialog(cx))
            .children(self.web_dialog(cx))
            .into_any_element()
    }
}

impl PadTarget for SteamPage {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        if let Some(next) = stores::switch(Page::Steam, pad) {
            cx.emit(PageEvent::Navigate(next));
            return true;
        }
        let rows = self.console_rows(cx);
        let used = match self.console_list.on_pad(pad, &rows) {
            Outcome::Activate(id) => {
                if !self.reading.console_activate(&id, &mut self.layer, cx) {
                    self.run_action(id.as_ref(), cx);
                }
                true
            }
            Outcome::Ignored => false,
            _ => true,
        };
        cx.notify();
        used
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        if let Some(h) = self.layer.hints(cx) {
            return h;
        }
        vec![hint(Btn::A, tr!("Select"))]
    }
}

impl PaletteCommands for SteamPage {
    fn palette_commands(_page: Option<&Self>, _ctx: &CommandCtx, cx: &App) -> Vec<PageCommand> {
        let svc = crate::services::steam_library_started(cx);
        let syncing = svc.as_ref().is_some_and(|s| s.read(cx).syncing || s.read(cx).changing_source);
        let off = svc.as_ref().is_some_and(|s| !s.read(cx).enabled());
        let why = if off { Some(tr!("Reading Steam is off")) } else { syncing.then(|| tr!("Reading\u{2026}")) };
        vec![
            PageCommand::new("read", tr!("Read the Steam library"), tr!("Add the games of your Steam library"), Icon::Refresh)
                .keywords(KEYWORDS)
                .disabled(why)
                .stay(),
            PageCommand::new(
                "web",
                tr!("Set up Steam Web API"),
                tr!("Sync your own games and playtime, even without Steam installed."),
                Icon::CloudSync,
            )
            .keywords(KEYWORDS)
            .disabled(why),
        ]
    }

    fn run_palette_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            "read" => self.read_now(cx),
            "web" => self.open_web_setup(window, cx),
            _ => {}
        }
        cx.notify();
    }

    fn page_modal(&self) -> bool {
        self.reading.is_open() || self.setup.is_some() || self.confirm_forget
    }

    fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.setup.is_some() {
            self.close_web_setup(window, cx);
            return true;
        }
        if self.confirm_forget && !self.reading.is_open() {
            if !self.svc.read(cx).changing_source {
                self.confirm_forget = false;
                window.focus(&self.web_button, cx);
                cx.notify();
            }
            return true;
        }
        let closed = self.reading.back(window, cx);
        cx.notify();
        closed
    }
}
