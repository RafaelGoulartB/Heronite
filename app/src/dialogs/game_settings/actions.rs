use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::Game;
use heronite_data::game_actions::{self, Action, ActionKind, PlaySetup};
use heronite_i18n::tr;

use super::GameSettingsDialog;
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::pages::{status_pill, tag_pill};
use crate::theme;
use crate::ui::controls::{card_box, toggle_row};
use crate::ui::fields::new_input;
use crate::ui::game_actions::{icon_of, kind_label, target_summary};
use crate::ui::{icon, tooltip};

pub(super) use super::action_editor::{Editor, KINDS};

pub(super) struct ActionsState {
    pub(super) list: Vec<Action>,
    /// The game's own way to start: its name, its place in the menus and the
    /// action the Play button starts instead (`game_actions::PlaySetup`).
    pub(super) play: PlaySetup,
    /// The name typed for the game's own way.
    pub(super) own_name: Entity<InputState>,
    /// The editor of the game's own way is open, for a game whose start is not
    /// edited here (a local game's is `LaunchState::open`).
    pub(super) own_open: bool,
    pub(super) editor: Option<Editor>,
    /// Action asking "Delete?" in its row.
    pub(super) deleting: Option<String>,
    pub(super) saving: bool,
    /// Play asks how to play (`game_actions::set_ask_on_play`).
    pub(super) ask: bool,
}

/// How Play starts this game (it cannot change here except for local programs).
pub(super) fn play_summary(game: &Game) -> String {
    if let Some(client) = game.client() {
        return tr!("Starts through {client}.", client = client.name());
    }
    match (game.runner.as_str(), game.launch_kind.as_deref()) {
        _ if game.steam_launch_id.is_some() => tr!("Starts through Steam."),
        (_, Some("emulator")) => tr!("Starts the ROM in its emulator."),
        ("legendary", _) => tr!("Starts through Epic Games."),
        ("gog", _) => tr!("Starts through GOG."),
        ("nile", _) => tr!("Starts through Amazon Games."),
        ("itch", _) => tr!("Starts the program itch.io installed."),
        _ => tr!("Starts the game's program."),
    }
    .to_string()
}

impl GameSettingsDialog {
    pub(super) fn build_actions(
        game: &Game,
        paths: &heronite_data::DataPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ActionsState {
        let list = game_actions::load(paths).remove(&game.key).unwrap_or_default();
        let ask = game_actions::load_ask_on_play(paths).contains(&game.key);
        let play = game_actions::load_play(paths).remove(&game.key).unwrap_or_default();
        let own_name = new_input(window, cx, &play.name, tr!("Play"));
        cx.subscribe_in(&own_name, window, |_, _, ev: &gpui_kit::component::input::InputEvent, _, cx| {
            if matches!(ev, gpui_kit::component::input::InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        // `HERONITE_DEBUG_PLAY_EDIT=1` opens the game's own way too where it is not edited here.
        let own_open = crate::env::flag("HERONITE_DEBUG_PLAY_EDIT");
        ActionsState { list, play, own_name, own_open, editor: None, deleting: None, saving: false, ask }
    }

    /// The action the Play button starts, as saved (`None`: the game's own way).
    pub(super) fn main_id(&self) -> Option<String> {
        self.actions.play.main_action(&self.actions.list).map(|a| a.id.clone())
    }

    /// Moves a row (`None`: the game's own way) to `to` in the menus' order.
    fn move_way_to(&mut self, id: Option<&str>, to: usize, cx: &mut Context<Self>) {
        let mut ways: Vec<Option<Action>> = self.actions.play.ordered(&self.actions.list).into_iter().map(|w| w.cloned()).collect();
        let Some(from) = ways.iter().position(|w| w.as_ref().map(|a| a.id.as_str()) == id) else { return };
        if from == to {
            return;
        }
        let moved = ways.remove(from);
        ways.insert(to.min(ways.len()), moved);
        let play = PlaySetup { at: ways.iter().position(Option::is_none).unwrap_or(0), ..self.actions.play.clone() };
        self.write_actions(ways.into_iter().flatten().collect(), play, cx);
    }

    /// Saves the actions and the game's own way together, then closes the editors.
    pub(super) fn write_actions(&mut self, list: Vec<Action>, play: PlaySetup, cx: &mut Context<Self>) {
        if self.actions.saving {
            return;
        }
        self.actions.saving = true;
        self.error.clear();
        let (paths, key) = (self.ctx.data_paths.clone(), self.game.key.clone());
        let (written, setup) = (list.clone(), play.clone());
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { game_actions::save_with_play(&paths, &key, &written, &setup) }).await;
            this.update(cx, |this, cx| {
                this.actions.saving = false;
                match res {
                    Ok(()) => {
                        this.actions.list = list;
                        this.actions.play = play;
                        if this.actions.editor.take().is_some() {
                            this.reset_console_rows(cx);
                        }
                        this.actions.deleting = None;
                        this.actions.own_open = false;
                        cx.emit(DialogEvent::Changed);
                    }
                    Err(err) => this.error = format!("{err:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn toggle_ask(&mut self, cx: &mut Context<Self>) {
        let on = !self.actions.ask;
        self.actions.ask = on;
        self.error.clear();
        let (paths, key) = (self.ctx.data_paths.clone(), self.game.key.clone());
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { game_actions::set_ask_on_play(&paths, &key, on) }).await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(()) => cx.emit(DialogEvent::Changed),
                    Err(err) => {
                        this.actions.ask = !on;
                        this.error = format!("{err:#}");
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn ask_card(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.actions.list.iter().any(Action::plays) {
            return None;
        }
        Some(
            card_box().child(
                toggle_row(
                    "gs-action-ask",
                    tr!("Ask how to play"),
                    Some(tr!("Pressing Play asks whether to start the game normally or with one of the actions that count as playing.")),
                    self.actions.ask,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_ask(cx))),
            ),
        )
    }

    /// Start's first card: the game's own way and the actions in the menus' order.
    pub(super) fn actions_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let own_open = self.own_open();
        let editing = self.actions.editor.as_ref().map(|e| e.id.clone());
        // Something is open: the other rows step back and do nothing.
        let quiet = own_open || editing.is_some();
        let free = !quiet && !self.actions.saving;
        let list = self.actions.list.clone();
        let play = self.actions.play.clone();
        let ways = play.ordered(&list);
        let count = ways.len();
        let main = self.main_id();

        let mut c = card_box().child(menu_heading(count > 1 && free));
        for (i, way) in ways.into_iter().enumerate() {
            c = c.child(separator());
            match way {
                None if own_open => {
                    c = c.child(self.open_action_row(self.own_label().into(), Icon::PlayArrow, cx)).child(self.own_editor(cx))
                }
                None => c = c.child(self.own_row(i, count, free, main.is_none(), editing.is_some(), cx)),
                Some(a) if editing.as_ref().is_some_and(|id| id.as_deref() == Some(a.id.as_str())) => {
                    c = c.child(self.open_action_row(a.name.clone().into(), icon_of(a), cx)).child(self.action_editor(cx))
                }
                Some(a) => c = c.child(self.action_row(a, i, count, free, main.as_deref() == Some(a.id.as_str()), cx)),
            }
        }
        if editing.as_ref().is_some_and(|id| id.is_none()) {
            c = c.child(separator()).child(self.open_action_row(tr!("New action").into(), Icon::Add, cx)).child(self.action_editor(cx));
        } else {
            let add = div().flex().items_center().gap(px(8.)).child(self.add_row(free, cx).flex_1());
            c = c.child(separator()).child(add.when(list.is_empty(), |d| d.child(self.template_shortcuts(free, cx))));
        }
        div().flex().flex_col().gap(px(12.)).child(c).children(self.ask_card(cx))
    }

    /// The game's own way as a row: its name, how it starts, "Main" while the
    /// Play button starts it.
    fn own_row(&self, i: usize, count: usize, free: bool, main: bool, other_open: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let summary = match self.launch.as_ref() {
            Some(l) => l.summary(cx),
            None => play_summary(&self.game),
        };
        let leading = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(count > 1, |d| d.child(icon(Icon::DragIndicator, px(18.), theme::ink_a(0.3))))
            .child(tile(Icon::PlayArrow, main));
        let title = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .min_w_0()
            .child(div().truncate().text_size(px(14.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(self.own_label()))
            .when(main, |d| d.child(status_pill(tr!("Main"), theme::accent())))
            .when(!self.actions.list.is_empty(), |d| d.child(tag_pill(tr!("Original"))))
            .into_any_element();
        let row = line("gs-play", leading, title, Some(summary), icon(Icon::ChevronRight, px(18.), theme::text_muted()));
        if other_open || !free {
            return row.opacity(0.4);
        }
        draggable(clickable(row).on_click(cx.listener(|this, _, _, cx| this.open_own(cx))), None, self.own_label().into(), i, count, cx)
    }

    fn action_row(&self, a: &Action, i: usize, count: usize, free: bool, main: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let leading = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(count > 1, |d| d.child(icon(Icon::DragIndicator, px(18.), theme::ink_a(0.3))))
            .child(tile(icon_of(a), main));
        let title = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .min_w_0()
            .child(div().text_size(px(14.)).text_color(theme::text_primary()).truncate().child(a.name.clone()))
            .when(main, |d| d.child(status_pill(tr!("Main"), theme::accent())))
            .into_any_element();
        let summary = format!("{} \u{b7} {}", kind_label(a.kind), target_summary(a));
        let trailing = div().flex().items_center().gap(px(8.)).when(a.plays(), |d| d.child(playtime_pill(&a.id))).child(icon(
            Icon::ChevronRight,
            px(18.),
            theme::text_muted(),
        ));
        let row = line(SharedString::from(format!("gs-action-{}", a.id)), leading, title, Some(summary), trailing);
        if !free {
            return row.opacity(0.4);
        }
        let edit = a.id.clone();
        let row = clickable(row).on_click(cx.listener(move |this, _, window, cx| this.edit_action(Some(edit.clone()), window, cx)));
        draggable(row, Some(a.id.clone()), a.name.clone().into(), i, count, cx)
    }

    pub(super) fn open_action_row(&self, name: SharedString, ic: Icon, cx: &mut Context<Self>) -> Stateful<Div> {
        let title = div().text_size(px(14.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).truncate().child(name);
        clickable(line("gs-action-open", tile(ic, false), title, None, icon(Icon::ExpandMore, px(18.), theme::text_muted()))).on_click(
            cx.listener(|this, _, window, cx| {
                this.actions.editor = None;
                this.actions.deleting = None;
                this.close_own(window, cx);
                cx.notify();
            }),
        )
    }

    fn add_row(&self, free: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        // Smaller than an action's tile, in the same slot: a button, not an action; the title stays aligned.
        let tile = div().flex().items_center().justify_center().size(px(24.)).rounded(px(7.)).bg(theme::accent_alpha(0.12)).child(icon(
            Icon::Add,
            px(14.),
            theme::accent(),
        ));
        let lead = div().flex().flex_none().items_center().justify_center().size(px(34.)).child(tile);
        let title = div().text_size(px(14.)).font_weight(theme::W_BOLD).text_color(theme::accent()).child(tr!("Add action"));
        let row = line("gs-action-add", lead, title, None, div()).py(px(8.));
        if !free {
            return row.opacity(0.4);
        }
        clickable(row).on_click(cx.listener(|this, _, window, cx| this.edit_action(None, window, cx)))
    }
}

/// Lets a row be dragged onto another (`id`: the action's, `None` for the game's own way).
fn draggable(
    row: Stateful<Div>,
    id: Option<String>,
    name: SharedString,
    i: usize,
    count: usize,
    cx: &mut Context<GameSettingsDialog>,
) -> Stateful<Div> {
    if count < 2 {
        return row;
    }
    let drop = id.clone();
    row.on_drag(ActionDrag { id, name }, |d, _, _, cx| cx.new(|_| ActionGhost(d.name.clone())))
        .drag_over::<ActionDrag>(|s, _, _, _| s.bg(theme::accent_alpha(0.1)))
        .on_drop(cx.listener(move |this, d: &ActionDrag, _, cx| {
            if d.id != drop {
                this.move_way_to(d.id.as_deref(), i, cx);
            }
        }))
}

struct ActionDrag {
    /// `None`: the game's own way.
    id: Option<String>,
    name: SharedString,
}

struct ActionGhost(SharedString);

impl Render for ActionGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::ui::glass::glass_menu_surface(theme::R_ITEM)
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .text_size(px(13.))
            .text_color(theme::text_primary())
            .child(icon(Icon::DragIndicator, px(16.), theme::text_dim()))
            .child(self.0.clone())
    }
}

pub(super) fn line(
    id: impl Into<ElementId>,
    leading: impl IntoElement,
    title: impl IntoElement,
    summary: Option<String>,
    trailing: impl IntoElement,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(12.))
        .mx(px(-8.))
        .px(px(8.))
        .py(px(11.))
        .rounded(px(theme::R_ITEM))
        .child(leading)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(title)
                .children(summary.map(|s| div().text_size(px(12.)).text_color(theme::text_dim()).truncate().child(s))),
        )
        .child(div().flex().flex_none().items_center().child(trailing))
}

pub(super) fn clickable(row: Stateful<Div>) -> Stateful<Div> {
    row.cursor_pointer().hover(|s| s.bg(theme::ink_a(0.04)))
}

pub(super) fn tile(ic: Icon, accent: bool) -> Div {
    let (bg, fg): (Hsla, Hsla) =
        if accent { (theme::accent().into(), theme::on_accent().into()) } else { (theme::ink_a(0.06), theme::text_muted().into()) };
    div().flex().flex_none().items_center().justify_center().size(px(34.)).rounded(px(10.)).bg(bg).child(icon(ic, px(18.), fg))
}

fn separator() -> Div {
    div().h(px(1.)).w_full().bg(theme::row_separator())
}

fn menu_heading(can_drag: bool) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .pt(px(4.))
        .pb(px(10.))
        .text_size(px(12.))
        .child(div().text_color(theme::text_muted()).child(tr!("Play and the menu next to it")))
        .when(can_drag, |d| d.child(div().text_color(theme::text_dim()).child(tr!("Drag to reorder"))))
}

fn playtime_pill(id: &str) -> Stateful<Div> {
    let c: Hsla = theme::success().into();
    div()
        .id(SharedString::from(format!("gs-action-pt-{id}")))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(Hsla { a: 0.14, ..c })
        .text_size(px(11.))
        .text_color(c)
        .child(icon(Icon::AccessTime, px(12.), c))
        .child(tr!("Playtime"))
        .tooltip(tooltip(tr!("Starts like Play, with this game's settings; counts as playtime and Stop closes it.")))
}

/// Whether an action of `kind` that counts as playing can be what Play starts here.
pub(super) fn kind_can_be_main(kind: ActionKind, plays: bool) -> bool {
    Action { kind, counts_as_playing: plays, ..Default::default() }.can_be_main()
}
