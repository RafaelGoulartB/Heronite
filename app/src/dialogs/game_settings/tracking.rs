//! How the game is told to be running, in Start (`heronite_data::game_actions::Tracking`): for games
//! whose session ends too early or goes on after them.

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::Game;
use heronite_data::game_actions::{self, TrackBy, Tracking};
use heronite_i18n::tr;

use super::action_editor::Editor;
use super::GameSettingsDialog;
use crate::console::browser::{Browser, BrowserEvent, PickKind};
use crate::console::list::Row;
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::ui::controls::{card_box, help_text, icon_button_sm, toggle_row, ButtonKind};
use crate::ui::fields::{choose_path, input_box, labeled, new_input, on_commit, select_field};

pub(super) struct TrackingState {
    saved: Tracking,
    last_write: Option<futures::channel::oneshot::Receiver<()>>,
    show_outside: bool,
    /// The way picked: a program or folder is saved once there is one.
    by: TrackBy,
    open: bool,
    target: Entity<InputState>,
    /// What the target is on the disk, read when it changes.
    found: Found,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Found {
    Program,
    Folder,
    Nothing,
}

impl Found {
    fn at(target: &str) -> Self {
        match std::fs::metadata(target) {
            Ok(m) if m.is_dir() => Found::Folder,
            Ok(_) => Found::Program,
            Err(_) => Found::Nothing,
        }
    }
}

/// The ways this game has. A store's client starts its game itself: there is no program of ours. On
/// Linux the process Steam starts lasts as long as everything it starts: that is the automatic way.
fn ways(game: &Game) -> &'static [TrackBy] {
    let by_steam = game.steam_launch_id.is_some() && !cfg!(windows);
    if game.client().is_some() || by_steam {
        return &[TrackBy::Automatic, TrackBy::Chosen];
    }
    &[TrackBy::Automatic, TrackBy::Started, TrackBy::Chosen]
}

fn way_label(by: TrackBy, game: &Game) -> &'static str {
    match by {
        TrackBy::Automatic => tr!("Automatic"),
        TrackBy::Started if game.steam_launch_id.is_some() => tr!("Only the program Steam starts"),
        TrackBy::Started => tr!("Only the program Heronite starts"),
        TrackBy::Chosen => tr!("A program or folder I choose"),
    }
}

fn way_help(by: TrackBy) -> &'static str {
    match by {
        TrackBy::Automatic => tr!("Change this if Play comes back while the game is still open, or if the time played is wrong."),
        TrackBy::Started => tr!("The session ends when that program closes, even if it left something else open."),
        TrackBy::Chosen => {
            tr!("Time counts while it runs. If the game has its own launcher, choose the game's program, not the launcher's.")
        }
    }
}

impl GameSettingsDialog {
    pub(super) fn build_tracking(
        game: &Game,
        paths: &heronite_data::DataPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> TrackingState {
        let saved = game_actions::tracking_of(paths, &game.key);
        let target = new_input(window, cx, &saved.target, "");
        on_commit(&target, window, cx, |this, text, _, cx| this.set_tracking_target(text, cx));
        // `HERONITE_DEBUG_OPEN_SELECT=tracking` starts with the choices open.
        let open = crate::env::value("HERONITE_DEBUG_OPEN_SELECT").as_deref() == Some("tracking");
        let show_outside =
            saved.ignore_outside || heronite_launch::settings::GlobalSettings::load(paths).flag(heronite_launch::KEY_OUTSIDE_GAMES);
        TrackingState { by: saved.by, open, target, found: Found::at(&saved.target), saved, show_outside, last_write: None }
    }

    /// A game that opens in the browser has no program to follow.
    pub(super) fn has_tracking(&self) -> bool {
        !self.game.game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("browser"))
    }

    pub(super) fn set_tracking_way(&mut self, index: usize, cx: &mut Context<Self>) {
        self.tracking.open = false;
        if let Some(by) = ways(&self.game).get(index) {
            self.tracking.by = *by;
            self.save_tracking(cx);
        }
        cx.notify();
    }

    fn set_tracking_target(&mut self, text: String, cx: &mut Context<Self>) {
        self.tracking.found = Found::at(&text);
        self.save_tracking(cx);
        cx.notify();
    }

    fn save_tracking(&mut self, cx: &mut Context<Self>) {
        let mut tracking = Tracking {
            by: self.tracking.by,
            target: Editor::text(&self.tracking.target, cx),
            ignore_outside: self.tracking.saved.ignore_outside,
        };
        // Nothing chosen yet: what was saved holds until then.
        if tracking.by == TrackBy::Chosen && tracking.chosen().is_none() {
            return;
        }
        if tracking.by != TrackBy::Chosen {
            tracking.target.clear();
        }
        self.persist_tracking(tracking, cx);
    }

    pub(super) fn ignore_outside(&mut self, ignore_outside: bool, cx: &mut Context<Self>) {
        self.persist_tracking(Tracking { ignore_outside, ..self.tracking.saved.clone() }, cx);
        cx.notify();
    }

    fn persist_tracking(&mut self, tracking: Tracking, cx: &mut Context<Self>) {
        if tracking == self.tracking.saved {
            return;
        }
        self.tracking.saved = tracking.clone();
        self.error.clear();
        let (paths, key) = (self.ctx.data_paths.clone(), self.game.key.clone());
        let app = self.game.app_name.clone();
        let steam = self
            .game
            .steam_link
            .as_ref()
            .map(|l| &l.app_id)
            .or(self.game.steam_app_id.as_ref())
            .or(self.game.steam_launch_id.as_ref())
            .cloned();
        // Save in click order, even if the dialog closes before the first write finishes.
        let (done, wait) = futures::channel::oneshot::channel();
        let previous = self.tracking.last_write.replace(wait);
        cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            let saved = tracking.clone();
            let res = cx
                .background_spawn(async move {
                    game_actions::set_tracking(&paths, &key, &saved).map_err(|e| (e, game_actions::tracking_of(&paths, &key)))
                })
                .await;
            if res.is_ok() {
                cx.update(|cx| crate::services::outside_games::tracking_changed(cx, app, steam, tracking.ignore_outside));
            }
            let _ = done.send(());
            this.update(cx, |this, cx| {
                match res {
                    Ok(()) => cx.emit(DialogEvent::Changed),
                    Err((err, saved)) if this.tracking.saved == tracking => {
                        this.tracking.saved = saved;
                        this.error = format!("{err:#}");
                    }
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn choose_tracking_target(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        choose_path(window, cx, folder, tr!("Select"), |this: &mut Self, path, window, cx| {
            this.tracking.target.update(cx, |s, cx| s.set_value(path.clone(), window, cx));
            this.set_tracking_target(path, cx);
        });
    }

    pub(super) fn tracking_card(&self, cx: &mut Context<Self>) -> Div {
        let t = &self.tracking;
        let options = ways(&self.game).iter().map(|w| (way_label(*w, &self.game).into(), *w == t.by)).collect();
        let way = select_field(
            "gs-tracking",
            Some(tr!("How to tell the game is running")),
            way_label(t.by, &self.game),
            false,
            t.open,
            options,
            cx,
            |this: &mut Self, _, cx| {
                this.tracking.open = !this.tracking.open;
                cx.notify();
            },
            |this: &mut Self, i, _, cx| this.set_tracking_way(i, cx),
        );
        let card = card_box().py(px(14.)).gap(px(8.)).child(way).child(help_text(way_help(t.by)));
        let card = card.when(t.show_outside, |card| {
            let ignore = t.saved.ignore_outside;
            card.child(
                toggle_row("gs-ignore-outside", tr!("Ignore this game when started outside Heronite"), None, ignore)
                    .on_click(cx.listener(move |this, _, _, cx| this.ignore_outside(!ignore, cx))),
            )
        });
        if t.by != TrackBy::Chosen {
            return card;
        }
        let pick = |id: &'static str, ic: Icon, label: &'static str, folder: bool, cx: &mut Context<Self>| {
            let choose = cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.choose_tracking_target(folder, window, cx));
            icon_button_sm(id, ButtonKind::Glass, ic, label, true, choose)
        };
        let field = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(input_box(&t.target, false)))
            .child(pick("gs-tracking-program", Icon::Description, tr!("Program"), false, cx))
            .child(pick("gs-tracking-folder", Icon::FolderOpen, tr!("Folder"), true, cx));
        let missing = t.saved.by == TrackBy::Chosen && t.found == Found::Nothing;
        card.child(labeled(tr!("Program or folder"), field).mt(px(4.)))
            .when(missing, |d| d.child(help_text(tr!("File not found")).text_color(crate::theme::danger_text())))
    }

    pub(super) fn console_tracking_rows(&self, cx: &App) -> Vec<Row> {
        let t = &self.tracking;
        let ways = ways(&self.game);
        let labels = ways.iter().map(|w| SharedString::from(way_label(*w, &self.game))).collect();
        let at = ways.iter().position(|w| *w == t.by).unwrap_or(0);
        let mut rows = vec![
            Row::header(tr!("Time played")),
            Row::choice("track", tr!("How to tell the game is running"), labels, at).desc(way_help(t.by)),
        ];
        if t.by == TrackBy::Chosen {
            let target = Editor::text(&t.target, cx);
            let (program, folder) = if t.found == Found::Folder { (String::new(), target) } else { (target, String::new()) };
            let mut program_row = Row::text("track:program", tr!("Program"), program.clone()).icon(Icon::Description);
            if !program.is_empty() && t.found == Found::Nothing {
                program_row = program_row.desc(tr!("File not found"));
            }
            rows.push(program_row);
            rows.push(Row::text("track:folder", tr!("Folder"), folder).icon(Icon::FolderOpen));
        }
        if t.show_outside {
            rows.push(Row::toggle("track:ignore-outside", tr!("Ignore this game when started outside Heronite"), t.saved.ignore_outside));
        }
        rows
    }

    pub(super) fn console_pick_tracking(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = Editor::text(&self.tracking.target, cx);
        let start = if current.is_empty() { self.game.game.install.install_path.clone() } else { Some(current) };
        let start = start.filter(|p| !p.is_empty()).map(std::path::PathBuf::from);
        let (title, kind) = if folder { (tr!("Folder"), PickKind::Folder) } else { (tr!("Program"), PickKind::File(Vec::new())) };
        let browser = cx.new(|cx| Browser::new(title, kind, start.as_deref(), cx));
        let sub = cx.subscribe_in(&browser, window, |this, _, ev: &BrowserEvent, window, cx| {
            this.layer.close();
            if let BrowserEvent::Picked(p) = ev {
                let path = p.display().to_string();
                this.tracking.target.update(cx, |s, cx| s.set_value(path.clone(), window, cx));
                this.set_tracking_target(path, cx);
            }
            cx.notify();
        });
        self.layer.open(&browser, sub);
    }
}
