mod backup;
mod galaxy;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::playtime_label;
use heronite_data::launchers::Launcher;
use heronite_i18n::{tr, trn};
use heronite_import::duplicates::{Duplicate, Why};

use super::SettingsPage;
use crate::console::list::{Outcome, Row, Value};
use crate::icons::Icon;
use crate::services::launcher_imports::{LauncherImports, Resolve};
use crate::theme;
use crate::ui::controls::{button_sm, card_box, toggle, ButtonKind};
use crate::ui::icon;

pub struct State {
    svc: Entity<LauncherImports>,
    confirm: Option<Launcher>,
    backup: backup::State,
}

impl State {
    pub fn new(cx: &mut Context<SettingsPage>) -> Self {
        let svc = crate::services::launcher_imports(cx);
        cx.observe(&svc, |_, _, cx| cx.notify()).detach();
        Self { svc, confirm: None, backup: backup::State::default() }
    }

    /// Closing a preview also releases the open ZIP.
    pub(super) fn dismiss(&mut self) -> bool {
        let confirming = self.confirm.take().is_some();
        self.backup.dismiss() || confirming
    }

    /// `ask:<launcher id>` of `HERONITE_DEBUG_SETTINGS_ACTION`: its "Remove
    /// them" question opens, nothing is removed.
    pub(super) fn debug_ask(&mut self, id: &str) {
        self.confirm = Launcher::ALL.into_iter().find(|l| l.id() == id);
    }

    /// `bring-in:<launcher id>` of `HERONITE_DEBUG_SETTINGS_ACTION`: its
    /// "Bring in now", with the choices saved for it.
    pub(super) fn debug_bring_in(&self, id: &str, cx: &mut Context<SettingsPage>) {
        if let Some(l) = Launcher::from_source(id) {
            self.svc.update(cx, |s, cx| s.import(l, cx));
        }
    }
}

/// `HERONITE_DEBUG_SETTINGS_ACTION=playnite-zip:<path>` opens the preview.
pub(super) fn debug_zip(d: &mut SettingsPage, path: &str, cx: &mut Context<SettingsPage>) {
    backup::open(d, path.into(), cx);
}

/// Looks for the launchers again when the section shows.
pub fn shown(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    d.launchers.svc.update(cx, |s, cx| s.look(cx));
}

/// What importing a launcher brings, in a line.
pub fn what(launcher: Launcher, start_here: bool) -> &'static str {
    match launcher {
        Launcher::Lutris if start_here => tr!(
            "Its installed games, with their covers and play time. They start here, without Lutris, with the program, arguments, Wine prefix, Wine and environment variables you gave them there. A game of another runner (DOSBox, an emulator) keeps starting through Lutris."
        ),
        Launcher::Bottles if start_here => tr!(
            "The programs you added to its bottles, with the covers of its Library. They start here, without Bottles, in their bottle, with its runner and environment variables."
        ),
        Launcher::Faugus if start_here => tr!(
            "Its games, with their covers and play time. They start here, without Faugus, in their prefix, with their Proton, arguments and environment variables."
        ),
        Launcher::Heroic => tr!(
            "The games you added by hand there start here, with their settings. The Epic, GOG and Amazon games it installed show in your Collection right away; log in to a store here for the rest of its library, updates and cloud saves."
        ),
        Launcher::Lutris => tr!("Its installed games, with their covers and play time. Lutris keeps starting them, with the settings you gave them there."),
        Launcher::Bottles => tr!(
            "The programs you added to its bottles, with the covers of its Library. Bottles keeps starting them, in their bottle and with its settings."
        ),
        Launcher::Faugus => tr!("Its games, with their covers and play time. Faugus keeps starting them, with the settings you gave them there."),
        Launcher::Playnite => tr!(
            "Import installed games directly from Playnite with their details, play time, ratings, status and categories. Only games that require Playnite launch through it."
        ),
        Launcher::Galaxy => tr!(
            "Import installed games from this PC with their covers, play time, ratings and tags. GOG Galaxy starts them. No need to sign in to GOG here."
        ),
    }
}

/// "23 games · Flatpak", or that it is not on this PC.
fn found_line(s: &LauncherImports, launcher: Launcher) -> (String, bool) {
    if launcher == Launcher::Galaxy {
        return galaxy::status(s);
    }
    match (s.found.as_ref(), s.summary(launcher)) {
        (None, _) => (tr!("Looking\u{2026}").into(), true),
        (Some(_), None) => (tr!("Not found on this PC").into(), false),
        (Some(_), Some(f)) if f.in_use => (tr!("Open right now: close it to read its games").into(), true),
        (Some(_), Some(f)) => {
            let mut parts = vec![trn!(f.games, "{n} game", "{n} games")];
            if f.flatpak {
                parts.push("Flatpak".into());
            }
            (parts.join("  \u{b7}  "), true)
        }
    }
}

/// When it was last brought in: "In your Collection: 23 · last 19 Oct, 14:02".
fn sync_line(s: &LauncherImports, launcher: Launcher) -> Option<String> {
    let n = s.in_collection.get(&launcher).copied().unwrap_or(0);
    let mut line = trn!(n, "{n} game in your Collection", "{n} games in your Collection");
    if let Some(at) = s.prefs.last.get(&launcher).and_then(|l| chrono::DateTime::parse_from_rfc3339(&l.at).ok()) {
        let at = heronite_data::text::DateLocale::current().date_time(at.with_timezone(&chrono::Local));
        line = format!("{line}  \u{b7}  {}", tr!("brought in {when}", when = at));
    }
    Some(line)
}

fn launcher_card(d: &SettingsPage, launcher: Launcher, cx: &mut Context<SettingsPage>) -> Div {
    let s = d.launchers.svc.read(cx);
    let playnite = launcher == Launcher::Playnite;
    let preview = playnite && d.launchers.backup.previewing();
    let on = !preview && launcher.can_sync() && s.prefs.enabled.contains(&launcher);
    let busy = s.busy.contains(&launcher);
    let (found, here) = found_line(s, launcher);
    let live = !playnite || (!preview && launcher.can_sync() && (here || on));
    let title = if live { launcher.name() } else { backup::title() };
    // Only the entries that came in can be taken out: never a store game.
    let removable = s.removable.get(&launcher).copied().unwrap_or(0);
    let galaxy = launcher == Launcher::Galaxy;
    let error = s.errors.get(&launcher).or(if galaxy { s.galaxy_error.as_ref() } else { None }).cloned();
    let choices = if galaxy { galaxy::choices(s, on) } else { &[] };
    let pick = !choices.is_empty() || (galaxy && s.galaxy_error.is_some());
    let id = launcher.id();
    let svc = d.launchers.svc.clone();
    let switch = toggle(SharedString::from(format!("launchers-{id}-sw")), on, !here && !on).when(here || on, |t| {
        let svc = svc.clone();
        t.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
            this.launchers.confirm = None;
            svc.update(cx, |s, cx| s.set_enabled(launcher, !on, cx))
        }))
    });
    let mut details = div().flex().flex_col().gap(px(6.)).flex_1().min_w_0().child(
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .relative()
                    .children(crate::ui::find::flash(title, 6.))
                    .font_family(theme::font_heading())
                    .font_weight(theme::W_BOLD)
                    .text_size(px(16.))
                    .child(title),
            )
            .when(live, |d| {
                d.child(div().text_size(px(12.5)).text_color(if here { theme::text_muted() } else { theme::text_dim() }).child(found))
            }),
    );
    let start_here = s.prefs.start_here.contains(&launcher);
    if live {
        details =
            details.child(div().text_size(px(12.5)).line_height(px(18.)).text_color(theme::text_dim()).child(what(launcher, start_here)));
    }
    if pick {
        details = details.child(galaxy::buttons(&svc, choices, cx));
    }
    if on && launcher.can_start_here() {
        let svc = svc.clone();
        let click = move |cx: &mut App| svc.update(cx, |s, cx| s.set_start_here(launcher, !start_here, cx));
        details = details.child(option_row(
            format!("launchers-{id}-here"),
            start_here,
            start_here_label(launcher),
            start_here_desc(launcher),
            click,
        ));
    }
    if on && launcher.brings_more() {
        let (not_installed, store_games) = (s.prefs.not_installed.contains(&launcher), s.prefs.store_games.contains(&launcher));
        let svc2 = svc.clone();
        let click = move |cx: &mut App| svc2.update(cx, |s, cx| s.set_not_installed(launcher, !not_installed, cx));
        details = details.child(option_row(
            format!("launchers-{id}-not-installed"),
            not_installed,
            not_installed_label().into(),
            not_installed_desc().into(),
            click,
        ));
        let svc2 = svc.clone();
        let click = move |cx: &mut App| svc2.update(cx, |s, cx| s.set_store_games(launcher, !store_games, cx));
        details = details.child(option_row(
            format!("launchers-{id}-store-games"),
            store_games,
            store_games_label(launcher).into(),
            store_games_desc(launcher),
            click,
        ));
    }
    if on {
        let svc = svc.clone();
        details = details.child(
            div()
                .mt(px(4.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(div().flex_1().text_size(px(12.5)).text_color(theme::text_muted()).children(sync_line(s, launcher)))
                .child(
                    button_sm(
                        SharedString::from(format!("launchers-{id}-now")),
                        ButtonKind::Glass,
                        if busy { tr!("Bringing in\u{2026}") } else { tr!("Bring in now") },
                    )
                    .when(!busy, |b| b.on_click(move |_, _, cx| svc.update(cx, |s, cx| s.import(launcher, cx)))),
                ),
        );
    }
    if playnite {
        details = details.child(backup::render(d, live, busy, cx));
    }
    if !on && removable > 0 && !preview {
        let asking = d.launchers.confirm == Some(launcher) && !busy;
        let mut line = div().mt(px(4.)).flex().items_center().gap(px(12.));
        if asking {
            line = line
                .child(div().flex_1().text_size(px(12.5)).line_height(px(18.)).text_color(theme::text_muted()).child(trn!(
                    removable,
                    "{n} game from {launcher} leaves your Collection, with its status and notes. Its play time and journal come back if you bring it in again. Nothing changes in {launcher}.",
                    "{n} games from {launcher} leave your Collection, with their status and notes. Their play time and journal come back if you bring them in again. Nothing changes in {launcher}.",
                    launcher = launcher.name()
                )))
                .child(
                    button_sm(SharedString::from(format!("launchers-{id}-remove-no")), ButtonKind::Ghost, tr!("Cancel")).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.launchers.confirm = None;
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    button_sm(SharedString::from(format!("launchers-{id}-remove-yes")), ButtonKind::Danger, tr!("Remove them")).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.launchers.confirm = None;
                            svc.update(cx, |s, cx| s.remove(launcher, cx));
                        }),
                    ),
                );
        } else {
            let remaining = if live {
                trn!(
                    removable,
                    "{n} game from {launcher} is still in your Collection, no longer kept in sync.",
                    "{n} games from {launcher} are still in your Collection, no longer kept in sync.",
                    launcher = launcher.name()
                )
            } else {
                trn!(removable, "{n} game in your Collection", "{n} games in your Collection")
            };
            line = line.child(div().flex_1().text_size(px(12.5)).text_color(theme::text_muted()).child(remaining)).child(
                button_sm(SharedString::from(format!("launchers-{id}-remove")), ButtonKind::Danger, tr!("Remove them")).when(!busy, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        this.launchers.confirm = Some(launcher);
                        cx.notify();
                    }))
                }),
            );
        }
        details = details.child(line);
    }
    if let Some(e) = error {
        details = details.child(div().text_size(px(12.5)).text_color(theme::danger_text()).child(e));
    }
    card_box().py(px(16.)).when(!here && !on && !playnite && !pick, |c| c.opacity(0.6)).child(
        div()
            .flex()
            .items_start()
            .gap(px(14.))
            .child(
                div()
                    .flex_none()
                    .size(px(42.))
                    .rounded(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme::accent_alpha(0.14))
                    .child(icon(launcher_icon(launcher), px(22.), theme::accent())),
            )
            .child(details)
            .when(live, |d| d.child(div().flex_none().pt(px(2.)).child(switch))),
    )
}

/// A switch under a launcher's description: its label and what it does.
fn option_row(id: String, on: bool, label: String, desc: String, click: impl Fn(&mut App) + 'static) -> Div {
    let switch = toggle(SharedString::from(id), on, false).cursor_pointer().on_click(move |_, _, cx| click(cx));
    div()
        .mt(px(4.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(13.)).text_color(theme::text_primary()).child(label))
                .child(div().text_size(px(12.5)).line_height(px(18.)).text_color(theme::text_muted()).child(desc)),
        )
        .child(div().flex_none().child(switch))
}

fn not_installed_label() -> &'static str {
    tr!("Bring in the games that are not installed")
}

fn not_installed_desc() -> &'static str {
    tr!("They show as not installed, with their details, covers, status, play time and rating.")
}

fn store_games_label(launcher: Launcher) -> &'static str {
    if launcher == Launcher::Galaxy {
        tr!("Include games from linked platforms")
    } else {
        tr!("Bring in its Steam, Epic, GOG and other store games")
    }
}

fn store_games_desc(launcher: Launcher) -> String {
    if launcher == Launcher::Galaxy {
        return tr!("Also import games from Steam, Epic and other platforms connected to GOG Galaxy.").into();
    }
    tr!(
        "Their store's app starts them, or {launcher} when it is the only way. A game you also have from its store here shows twice.",
        launcher = launcher.name()
    )
}

fn start_here_label(launcher: Launcher) -> String {
    tr!("Start them here, without {launcher}", launcher = launcher.name())
}

fn start_here_desc(launcher: Launcher) -> String {
    tr!("Turned off, {launcher} starts them, as it does now.", launcher = launcher.name())
}

pub fn launcher_icon(launcher: Launcher) -> Icon {
    match launcher {
        Launcher::Heroic => Icon::CloudDownload,
        Launcher::Lutris => Icon::SportsEsports,
        Launcher::Bottles => Icon::Inbox,
        Launcher::Faugus => Icon::WineBar,
        Launcher::Playnite => Icon::Collections,
        Launcher::Galaxy => Icon::BrandGog,
    }
}

/// Why the two are taken for the same game.
fn why_text(dup: &Duplicate) -> String {
    let launcher = dup.launcher.name();
    match dup.why {
        Why::Prefix => tr!("It runs in the Wine prefix of {launcher}'s game.", launcher),
        Why::Folder => tr!("Its program is in the folder of {launcher}'s game.", launcher),
        Why::Title => tr!("Same name.").into(),
    }
}

/// One side of a pair: title, and where it is from with its play time.
fn side(title: &str, from: String, minutes: u64, accent: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .flex_1()
        .min_w_0()
        .child(
            div()
                .text_size(px(14.))
                .font_weight(theme::W_BOLD)
                .text_color(if accent { theme::accent() } else { theme::text_primary() })
                .truncate()
                .child(title.to_string()),
        )
        .child(div().text_size(px(12.5)).text_color(theme::text_muted()).child(format!("{from}  \u{b7}  {}", playtime_label(minutes))))
}

fn duplicate_row(svc: &Entity<LauncherImports>, dup: &Duplicate, busy: bool) -> Div {
    let id = dup.id();
    let button = |suffix: &str, kind: ButtonKind, label: &str, how: Resolve| {
        let (svc, dup) = (svc.clone(), dup.clone());
        button_sm(SharedString::from(format!("dup-{id}-{suffix}")), kind, label.to_string())
            .when(!busy, |b| b.on_click(move |_, _, cx| svc.update(cx, |s, cx| s.resolve(dup.clone(), how, cx))))
            .when(busy, |b| b.opacity(0.5))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .p(px(14.))
        .rounded(px(10.))
        .bg(theme::ink_a(0.04))
        .border_1()
        .border_color(theme::ink_a(0.08))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(side(&dup.mine.title, tr!("Added by you").into(), dup.mine.minutes, false))
                .child(icon(Icon::ChevronRight, px(18.), theme::text_dim()))
                .child(side(&dup.theirs.title, dup.launcher.name().to_string(), dup.theirs.minutes, true)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().text_size(px(12.5)).text_color(theme::text_dim()).child(why_text(dup)))
                .child(button("keep", ButtonKind::Ghost, tr!("Keep both"), Resolve::KeepBoth))
                .child(button("replace", ButtonKind::Glass, tr!("Replace"), Resolve::Replace))
                .child(button("merge", ButtonKind::Primary, if busy { tr!("Merging\u{2026}") } else { tr!("Merge") }, Resolve::Merge)),
        )
}

/// The games in the Collection twice, when there are any (or the outcome of
/// the last one settled).
fn duplicates_card(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> Option<Div> {
    let s = d.launchers.svc.read(cx);
    if s.duplicates.is_empty() && s.resolved.is_none() {
        return None;
    }
    let svc = d.launchers.svc.clone();
    let n = s.duplicates.len();
    let rows: Vec<Div> = s.duplicates.iter().map(|dup| duplicate_row(&svc, dup, s.resolving.contains(&dup.id()))).collect();
    let resolved = s
        .resolved
        .clone()
        .map(|(text, error)| div().text_size(px(12.5)).text_color(if error { theme::danger_text() } else { theme::success() }).child(text));
    let head = div()
        .flex()
        .items_start()
        .gap(px(14.))
        .child(
            div()
                .flex_none()
                .size(px(42.))
                .rounded(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .bg(theme::accent_alpha(0.14))
                .child(icon(Icon::CallMerge, px(22.), theme::accent())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .font_family(theme::font_heading())
                        .font_weight(theme::W_BOLD)
                        .text_size(px(16.))
                        .child(if n == 0 { tr!("Already in your Collection").to_string() } else { trn!(n, "{n} game is in your Collection twice", "{n} games are in your Collection twice") }),
                )
                .when(n > 0, |d| {
                    d.child(div().text_size(px(12.5)).line_height(px(18.)).text_color(theme::text_dim()).child(tr!(
                        "You added these here by hand, and their launcher has them too. Merge keeps the launcher's game, which it keeps starting with its own settings, and moves your play time, sessions, status, notes and journal to it. Replace removes the one you added, with its play time. Neither deletes any file."
                    )))
                })
                .children(resolved),
        );
    Some(card_box().py(px(16.)).gap(px(12.)).child(head).children(rows))
}

pub fn render(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) -> AnyElement {
    let duplicates = duplicates_card(d, cx);
    let reveal = std::mem::take(&mut d.launchers.backup.reveal);
    let cards: Vec<Div> = Launcher::here()
        .iter()
        .map(|l| launcher_card(d, *l, cx).when(reveal && *l == Launcher::Playnite, |card| backup::reveal(card, d.content_scroll.clone())))
        .collect();
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .children(duplicates)
        .children(cards)
        .child(div().mx(px(6.)).mt(px(4.)).text_size(px(12.5)).line_height(px(18.)).text_color(theme::text_dim()).child(tr!(
            "Nothing is changed in the other launchers. A game removed there stays here as not installed; its play time and notes are kept."
        )))
        .into_any_element()
}

/// Console mode rows: a switch per launcher found, and "Bring in now".
pub fn console_rows(d: &SettingsPage, cx: &App) -> Vec<Row> {
    let s = d.launchers.svc.read(cx);
    let mut rows = Vec::new();
    if !s.duplicates.is_empty() {
        rows.push(Row::header(trn!(s.duplicates.len(), "{n} game is in your Collection twice", "{n} games are in your Collection twice")));
        for dup in &s.duplicates {
            let busy = s.resolving.contains(&dup.id());
            let parent = format!("dup|{}", dup.id());
            rows.push(Row::group(parent.clone(), dup.mine.title.clone()).desc(format!(
                "{} \u{2192} {} ({})",
                dup.mine.title,
                dup.theirs.title,
                dup.launcher.name()
            )));
            rows.push(
                Row::action(SharedString::from(format!("dup-merge|{}", dup.id())), tr!("Merge"))
                    .icon(Icon::CallMerge)
                    .enabled(!busy)
                    .child_of(parent.clone()),
            );
            rows.push(
                Row::action(SharedString::from(format!("dup-replace|{}", dup.id())), tr!("Replace"))
                    .enabled(!busy)
                    .child_of(parent.clone()),
            );
            rows.push(Row::action(SharedString::from(format!("dup-keep|{}", dup.id())), tr!("Keep both")).enabled(!busy).child_of(parent));
        }
    }
    for &launcher in Launcher::here() {
        let (found, here) = found_line(s, launcher);
        let on = s.prefs.enabled.contains(&launcher);
        rows.push(Row::header(launcher.name()));
        if launcher == Launcher::Galaxy {
            galaxy::rows(s, on, &mut rows);
        }
        let playnite = launcher == Launcher::Playnite;
        if playnite && (d.launchers.backup.previewing() || !launcher.can_sync() || (!here && !on)) {
            backup::rows(d, false, cx, &mut rows);
            continue;
        }
        if !here && !on {
            rows.push(Row::info(SharedString::from(format!("{}-none", launcher.id())), launcher.name(), found));
            continue;
        }
        rows.push(Row::toggle(SharedString::from(launcher.id()), tr!("Bring its games in"), on).desc(found));
        if on && launcher.can_start_here() {
            let start_here = s.prefs.start_here.contains(&launcher);
            rows.push(
                Row::toggle(SharedString::from(format!("{}-here", launcher.id())), start_here_label(launcher), start_here)
                    .desc(start_here_desc(launcher))
                    .child_of(launcher.id()),
            );
        }
        if on && launcher.brings_more() {
            let picked = s.prefs.not_installed.contains(&launcher);
            rows.push(
                Row::toggle(SharedString::from(format!("{}-not-installed", launcher.id())), not_installed_label(), picked)
                    .desc(not_installed_desc())
                    .child_of(launcher.id()),
            );
            let picked = s.prefs.store_games.contains(&launcher);
            rows.push(
                Row::toggle(SharedString::from(format!("{}-store-games", launcher.id())), store_games_label(launcher), picked)
                    .desc(store_games_desc(launcher))
                    .child_of(launcher.id()),
            );
        }
        if on {
            let busy = s.busy.contains(&launcher);
            rows.push(
                Row::action(
                    SharedString::from(format!("{}-now", launcher.id())),
                    if busy { tr!("Bringing in\u{2026}") } else { tr!("Bring in now") },
                )
                .desc(sync_line(s, launcher).unwrap_or_default())
                .icon(Icon::Refresh)
                .enabled(!busy)
                .child_of(launcher.id()),
            );
        }
        if playnite {
            backup::rows(d, true, cx, &mut rows);
        }
    }
    rows
}

pub fn console_apply(d: &mut SettingsPage, outcome: Outcome, window: &mut Window, cx: &mut Context<SettingsPage>) {
    let svc = d.launchers.svc.clone();
    match outcome {
        Outcome::Changed(id, Value::Toggle(_)) | Outcome::Activate(id) if id.starts_with("zip-") => backup::apply(d, &id, window, cx),
        Outcome::Changed(id, Value::Toggle(on)) => {
            if let Some(l) = id.strip_suffix("-here").and_then(Launcher::from_source) {
                svc.update(cx, |s, cx| s.set_start_here(l, on, cx));
            } else if let Some(l) = id.strip_suffix("-not-installed").and_then(Launcher::from_source) {
                svc.update(cx, |s, cx| s.set_not_installed(l, on, cx));
            } else if let Some(l) = id.strip_suffix("-store-games").and_then(Launcher::from_source) {
                svc.update(cx, |s, cx| s.set_store_games(l, on, cx));
            } else if let Some(l) = Launcher::from_source(&id) {
                svc.update(cx, |s, cx| s.set_enabled(l, on, cx));
            }
        }
        Outcome::Activate(id) => {
            if let Some((what, pair)) = id.split_once('|') {
                let how = match what {
                    "dup-merge" => Resolve::Merge,
                    "dup-replace" => Resolve::Replace,
                    _ => Resolve::KeepBoth,
                };
                let dup = svc.read(cx).duplicates.iter().find(|d| d.id() == pair).cloned();
                if let Some(dup) = dup {
                    svc.update(cx, |s, cx| s.resolve(dup, how, cx));
                }
            } else if id == "galaxy-retry" {
                svc.update(cx, |s, cx| s.look(cx));
            } else if let Some(user) = id.strip_prefix("galaxy-user-").and_then(|id| id.parse().ok()) {
                svc.update(cx, |s, cx| s.select_galaxy_user(user, cx));
            } else if let Some(l) = id.strip_suffix("-now").and_then(Launcher::from_source) {
                svc.update(cx, |s, cx| s.import(l, cx));
            }
        }
        _ => {}
    }
}
