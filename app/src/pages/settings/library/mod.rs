mod pager;
mod render;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::ratings::{self, Scale};
use heronite_data::ui_state::UiState;
use heronite_data::{config_games, game_config, AppPaths, DataPaths};
use heronite_i18n::{tr, trn};
use serde_json::json;

use super::SettingsPage;
use crate::pages::{PageCtx, PageEvent};
use crate::services::hidden_lock as lock;
use pager::Pager;

pub(super) use render::notice_line;

type Entries = Vec<(String, String)>;

#[derive(Default, Clone, Debug, PartialEq)]
struct Snapshot {
    show_hidden: bool,
    pin: bool,
    locked: bool,
    hidden: Entries,
    favourites: Entries,
    recent: Entries,
    max_recent: i64,
    removed: usize,
}

const DEFAULT_MAX_RECENT: i64 = 5;

fn read_snapshot(data_paths: &DataPaths, app: &AppPaths, home: &str) -> Snapshot {
    let settings = game_config::load_global(data_paths, home);
    let max_recent = settings.get("maxRecentGames").and_then(|v| v.as_i64()).filter(|n| *n >= 1).unwrap_or(DEFAULT_MAX_RECENT).min(10);
    let locked = !lock::open(app);
    let hidden = config_games::list_entries(data_paths, "hidden");
    Snapshot {
        show_hidden: lock::shown(UiState::load(app).show_hidden, app),
        pin: lock::pin_set(app),
        locked,
        favourites: listed_favourites(config_games::list_entries(data_paths, "favourites"), &hidden, locked),
        hidden: if locked { Vec::new() } else { hidden },
        recent: config_games::list_entries(data_paths, "recent"),
        max_recent,
        removed: heronite_data::removed_games::list(data_paths).len(),
    }
}

/// The scales a rating is given in, as Settings names them.
fn scale_names() -> [(Scale, &'static str); 2] {
    Scale::ALL.map(|scale| match scale {
        Scale::Stars => (scale, tr!("Stars")),
        Scale::Hundred => (scale, tr!("Out of 100")),
    })
}

fn scale_help() -> &'static str {
    tr!("Five stars, in halves, or a number. A star is 20 points: the ratings you gave stay the same when you switch.")
}

/// The favourites the page lists: behind the PIN a hidden game is in no list,
/// not even as a favourite.
fn listed_favourites(mut favourites: Entries, hidden: &Entries, locked: bool) -> Entries {
    if locked {
        favourites.retain(|(app, _)| !hidden.iter().any(|(h, _)| h == app));
    }
    favourites
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Clear {
    Hidden,
    Favourites,
    Recent,
}

impl Clear {
    /// The `games.*` list of `store/config.json`.
    fn key(self) -> &'static str {
        match self {
            Clear::Hidden => "hidden",
            Clear::Favourites => "favourites",
            Clear::Recent => "recent",
        }
    }
}

/// `ask:<hidden|favourites|recent>` of `HERONITE_DEBUG_SETTINGS_ACTION`: the
/// list's question opens, nothing is cleared.
pub(super) fn debug_ask(p: &mut SettingsPage, which: &str) -> bool {
    let ask = [Clear::Hidden, Clear::Favourites, Clear::Recent].into_iter().find(|c| c.key() == which);
    p.library.confirm = ask;
    ask.is_some()
}

pub(super) struct State {
    snap: Snapshot,
    /// The lists were read, or are being read, once.
    asked: bool,
    hidden_pg: Pager,
    fav_pg: Pager,
    open_select: bool,
    busy: bool,
    notice: Option<(SharedString, bool)>,
    confirm: Option<Clear>,
}

fn home() -> String {
    crate::env::home().unwrap_or_else(|| "/".into())
}

impl State {
    pub(super) fn new(ctx: &PageCtx) -> Self {
        // Debug captures only keep the first frames: read in place there.
        let asked = crate::env::value("HERONITE_DEBUG_PAGE").is_some();
        let snap = if asked {
            read_snapshot(&ctx.data_paths, &ctx.app, &home())
        } else {
            Snapshot { max_recent: DEFAULT_MAX_RECENT, ..Default::default() }
        };
        // Debug: `HERONITE_DEBUG_LIBRARY_PAGER=<hidden|fav>:<page index>` opens that list expanded.
        let (mut hidden_pg, mut fav_pg) = (Pager::default(), Pager::default());
        if let Some(v) = crate::env::value("HERONITE_DEBUG_LIBRARY_PAGER") {
            if let Some((which, page)) = v.split_once(':') {
                let pg = Pager::expanded_at(page.parse().unwrap_or(0));
                if which == "hidden" {
                    hidden_pg = pg
                } else {
                    fav_pg = pg
                }
            }
        }
        Self { snap, asked, hidden_pg, fav_pg, open_select: false, busy: false, notice: None, confirm: None }
    }

    /// Drops the question about clearing a list; true when there was one.
    pub(super) fn dismiss(&mut self) -> bool {
        self.confirm.take().is_some()
    }

    /// The section is on screen: its lists are read the first time (after
    /// that, by [`State::reload`] when they may have changed).
    pub(super) fn shown(&mut self, ctx: &PageCtx, cx: &mut Context<SettingsPage>) {
        if !self.asked {
            self.reload(ctx, cx);
        }
    }

    /// Re-reads the lists off the UI thread.
    pub(super) fn reload(&mut self, ctx: &PageCtx, cx: &mut Context<SettingsPage>) {
        self.asked = true;
        let (data_paths, app) = (ctx.data_paths.clone(), ctx.app.clone());
        cx.spawn(async move |this, cx| {
            let snap = cx.background_spawn(async move { read_snapshot(&data_paths, &app, &home()) }).await;
            this.update(cx, |this, cx| {
                this.library.snap = snap;
                this.library.hidden_pg.clamp(this.library.snap.hidden.len());
                this.library.fav_pg.clamp(this.library.snap.favourites.len());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

type Job = Box<dyn FnOnce(&DataPaths, &str) -> anyhow::Result<String> + Send>;

impl SettingsPage {
    fn set_rating_scale(&mut self, scale: Scale, cx: &mut Context<Self>) {
        if ratings::scale() == scale {
            return;
        }
        crate::rating_scale::choose(&self.ctx.app, scale, cx);
        // The list's sections of ratings are named in it.
        cx.emit(PageEvent::LibraryChanged);
        cx.notify();
    }

    /// Runs a write off the UI thread; on success shows its message, reloads
    /// the lists and tells the Collection.
    fn library_job(&mut self, job: Job, cx: &mut Context<Self>) {
        if self.library.busy {
            return;
        }
        self.library.busy = true;
        let data_paths = self.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { job(&data_paths, &home()) }).await;
            this.update(cx, |this, cx| {
                this.library.busy = false;
                match res {
                    Ok(text) => {
                        this.library.notice = (!text.is_empty()).then(|| (text.into(), false));
                        cx.emit(PageEvent::LibraryChanged);
                    }
                    Err(err) => this.library.notice = Some((format!("{err:#}").into(), true)),
                }
                let ctx = this.ctx.clone();
                this.library.reload(&ctx, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn library_clear(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.library.confirm = None;
        // Behind the PIN only the favourites listed go: the hidden ones stay.
        let listed = (key == "favourites" && self.library.snap.locked).then(|| self.library.snap.favourites.clone());
        self.library_job(
            Box::new(move |data_paths, _| {
                let n = match listed {
                    Some(listed) => {
                        let off: Vec<(String, String, bool)> = listed.into_iter().map(|(app, title)| (app, title, false)).collect();
                        config_games::set_favourites(data_paths, &off)?;
                        off.len()
                    }
                    None => config_games::clear_list(data_paths, key)?,
                };
                Ok(match key {
                    "hidden" => trn!(n, "{n} game unhidden.", "{n} games unhidden."),
                    "favourites" => trn!(n, "{n} favourite removed.", "{n} favourites removed."),
                    _ => trn!(n, "{n} recent game cleared.", "{n} recent games cleared."),
                })
            }),
            cx,
        );
    }

    /// Console: the first press of A asks, the second (`asked` is this list) clears.
    fn console_clear(&mut self, which: Clear, asked: Option<Clear>, cx: &mut Context<Self>) {
        if asked == Some(which) {
            self.library_clear(which.key(), cx);
        } else {
            self.library.confirm = Some(which);
            cx.notify();
        }
    }

    pub(super) fn library_unhide(&mut self, app: String, cx: &mut Context<Self>) {
        self.library_job(
            Box::new(move |data_paths, _| {
                config_games::unhide_game(data_paths, &app)?;
                Ok(String::new())
            }),
            cx,
        );
    }

    pub(super) fn set_show_hidden(&mut self, on: bool, cx: &mut Context<Self>) {
        // Behind a PIN the switch moves once it was typed (`hidden_lock_changed`).
        if !(on && self.library.snap.locked) {
            self.library.snap.show_hidden = on;
        }
        cx.emit(PageEvent::ShowHidden(on));
        cx.notify();
    }

    /// The PIN switch: sets a PIN, or asks for it to turn it off.
    pub(super) fn toggle_hidden_pin(&mut self, cx: &mut Context<Self>) {
        use crate::dialogs::hidden_pin::PinMode;
        cx.emit(PageEvent::HiddenPin(if self.library.snap.pin { PinMode::Remove } else { PinMode::Set }));
    }

    pub(super) fn change_hidden_pin(&mut self, cx: &mut Context<Self>) {
        cx.emit(PageEvent::HiddenPin(crate::dialogs::hidden_pin::PinMode::Change));
    }

    pub(super) fn open_restore_removed(&mut self, cx: &mut Context<Self>) {
        cx.emit(PageEvent::RestoreRemoved);
    }

    /// "Removed games" restored a game or closed: the count is read again.
    pub fn removed_games_changed(&mut self, cx: &mut Context<Self>) {
        let ctx = self.ctx.clone();
        self.library.reload(&ctx, cx);
    }

    /// The Collection's "Show hidden games" after the PIN was typed, set or
    /// turned off: the switch follows it and the lists are read again.
    pub fn hidden_lock_changed(&mut self, on: bool, cx: &mut Context<Self>) {
        self.library.snap.show_hidden = on;
        let ctx = self.ctx.clone();
        self.library.reload(&ctx, cx);
        cx.notify();
    }

    pub(super) fn set_max_recent(&mut self, n: i64, cx: &mut Context<Self>) {
        self.library.snap.max_recent = n;
        self.library_job(
            Box::new(move |data_paths, home| {
                game_config::set_global_setting(data_paths, home, "maxRecentGames", json!(n))?;
                Ok(String::new())
            }),
            cx,
        );
    }
}

/// A list of games as a group (an empty one: a plain line saying so).
fn list_row(id: &'static str, label: String, list: &[(String, String)]) -> crate::console::list::Row {
    use crate::console::list::Row;
    if list.is_empty() {
        return Row::info(id, label, tr!("None"));
    }
    Row::group(id, label).summary(names(list))
}

/// The first titles of a list, for its closed group.
fn names(list: &[(String, String)]) -> String {
    let mut out: Vec<&str> = list.iter().take(3).map(|(_, t)| t.as_str()).collect();
    if list.len() > 3 {
        out.push("\u{2026}");
    }
    out.join(", ")
}

/// Console mode rows of the section.
pub(super) fn console_rows(p: &SettingsPage) -> Vec<crate::console::list::Row> {
    use crate::console::list::Row;
    let s = &p.library.snap;
    let mut rows = vec![
        Row::choice(
            "rating-scale",
            tr!("Your rating"),
            scale_names().map(|(_, name)| name.into()).to_vec(),
            Scale::ALL.iter().position(|s| *s == ratings::scale()).unwrap_or(0),
        )
        .desc(scale_help()),
        Row::toggle("show-hidden", tr!("Show hidden games"), s.show_hidden).desc(tr!("Hidden games stay in the library, marked")),
        Row::toggle("hidden-pin", tr!("Ask for a PIN"), s.pin).desc(tr!("Before hidden games show")),
    ];
    if s.pin {
        rows.push(Row::action("hidden-pin-change", tr!("Change the PIN")).child_of("hidden-pin"));
    }
    rows.extend([Row::number("max-recent", tr!("Recent games to keep"), s.max_recent, 1, 10, 1, "")]);
    // The lists are groups: closed, they say how many they hold.
    if s.locked {
        rows.push(Row::info("grp:hidden", tr!("Hidden games"), tr!("Locked by the PIN")));
    } else {
        rows.push(list_row("grp:hidden", tr!("Hidden games \u{b7} {count}", count = s.hidden.len()), &s.hidden));
    }
    for (app, title) in &s.hidden {
        rows.push(Row::info(SharedString::from(format!("h:{app}")), title.clone(), tr!("A shows it again")).child_of("grp:hidden"));
    }
    if !s.hidden.is_empty() {
        let mut row = Row::action("unhide-all", tr!("Show all hidden games")).enabled(!p.library.busy);
        if p.library.confirm == Some(Clear::Hidden) {
            row = row.danger().desc(trn!(
                s.hidden.len(),
                "A again shows {n} hidden game in the Collection again.",
                "A again shows {n} hidden games in the Collection again."
            ));
        }
        rows.push(row.child_of("grp:hidden"));
    }
    rows.push(list_row("grp:fav", tr!("Favourites \u{b7} {count}", count = s.favourites.len()), &s.favourites));
    for (app, title) in &s.favourites {
        rows.push(Row::info(SharedString::from(format!("f:{app}")), title.clone(), "").child_of("grp:fav"));
    }
    if !s.favourites.is_empty() {
        let mut row = Row::action("fav-clear", tr!("Clear favourites")).danger().enabled(!p.library.busy);
        if p.library.confirm == Some(Clear::Favourites) {
            row = row.desc(trn!(
                s.favourites.len(),
                "A again removes {n} game from your favourites.",
                "A again removes {n} games from your favourites."
            ));
        }
        rows.push(row.child_of("grp:fav"));
    }
    rows.push(Row::header(tr!("Recent \u{b7} {count}", count = s.recent.len())));
    if !s.recent.is_empty() {
        let mut row = Row::action("recent-clear", tr!("Clear recent games")).danger().enabled(!p.library.busy);
        if p.library.confirm == Some(Clear::Recent) {
            row = row.desc(trn!(
                s.recent.len(),
                "A again clears {n} game from the recent list.",
                "A again clears {n} games from the recent list."
            ));
        }
        rows.push(row);
    }
    rows.push(Row::action("restore-removed", tr!("Removed games\u{2026}")).desc(removed_summary(s.removed)).enabled(s.removed > 0));
    if let Some((text, _)) = &p.library.notice {
        rows.push(Row::info("notice", text.clone(), ""));
    }
    rows
}

/// Under "Removed games": how many there are to bring back.
fn removed_summary(n: usize) -> String {
    if n == 0 {
        tr!("None: games of a store or launcher you remove from the Collection show here").to_string()
    } else {
        trn!(n, "{n} game of a store or launcher to bring back", "{n} games of a store or launcher to bring back").to_string()
    }
}

pub(super) fn console_apply(p: &mut SettingsPage, outcome: crate::console::list::Outcome, cx: &mut Context<SettingsPage>) {
    use crate::console::list::{Outcome, Value};
    let asked = p.library.confirm.take();
    match outcome {
        Outcome::Changed(id, Value::Toggle(on)) if id.as_ref() == "show-hidden" => p.set_show_hidden(on, cx),
        Outcome::Changed(id, Value::Choice { index, .. }) if id.as_ref() == "rating-scale" => {
            if let Some(scale) = Scale::ALL.get(index) {
                p.set_rating_scale(*scale, cx);
            }
        }
        Outcome::Changed(id, Value::Toggle(_)) if id.as_ref() == "hidden-pin" => p.toggle_hidden_pin(cx),
        Outcome::Changed(id, Value::Number { value, .. }) if id.as_ref() == "max-recent" => p.set_max_recent(value, cx),
        Outcome::Activate(id) => match id.as_ref() {
            "unhide-all" => p.console_clear(Clear::Hidden, asked, cx),
            "fav-clear" => p.console_clear(Clear::Favourites, asked, cx),
            "recent-clear" => p.console_clear(Clear::Recent, asked, cx),
            "hidden-pin-change" => p.change_hidden_pin(cx),
            "restore-removed" => p.open_restore_removed(cx),
            id => {
                if let Some(app) = id.strip_prefix("h:") {
                    p.library_unhide(app.to_string(), cx);
                }
            }
        },
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{game_config, json, read_snapshot, AppPaths, DataPaths, UiState};

    #[test]
    fn snapshot_reads_lists_flag_and_max_recent() {
        let dir = std::env::temp_dir().join(format!("heronite-lib-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let data_paths = DataPaths::at(dir.join("heroic"));
        let app = AppPaths { config: dir.join("cfg"), cache: dir.join("cache") };
        std::fs::create_dir_all(data_paths.store_config().parent().unwrap()).unwrap();
        std::fs::write(
            data_paths.store_config(),
            r#"{"games":{"hidden":[{"appName":"h","title":"H"}],"favourites":[{"appName":"f","title":"F"}],"recent":[]}}"#,
        )
        .unwrap();
        let snap = read_snapshot(&data_paths, &app, "/home/u");
        assert_eq!(snap.hidden, [("h".to_string(), "H".to_string())]);
        assert_eq!(snap.favourites.len(), 1);
        assert!(snap.recent.is_empty());
        assert_eq!(snap.max_recent, 5);
        assert!(!snap.show_hidden);

        game_config::set_global_setting(&data_paths, "/home/u", "maxRecentGames", json!(8)).unwrap();
        let ui = UiState { show_hidden: true, ..Default::default() };
        ui.save(&app).unwrap();
        let snap = read_snapshot(&data_paths, &app, "/home/u");
        assert_eq!(snap.max_recent, 8);
        assert!(snap.show_hidden);
        game_config::set_global_setting(&data_paths, "/home/u", "maxRecentGames", json!(0)).unwrap();
        assert_eq!(read_snapshot(&data_paths, &app, "/home/u").max_recent, 5);
        game_config::set_global_setting(&data_paths, "/home/u", "maxRecentGames", json!(40)).unwrap();
        assert_eq!(read_snapshot(&data_paths, &app, "/home/u").max_recent, 10);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
