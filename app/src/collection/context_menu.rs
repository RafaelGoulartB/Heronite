//! Right-click menu of a card (`CollectionContextMenu`): glass menu (radius
//! 14, items radius 10) with the status, categories, install and saves
//! flyouts.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::status::SetStatusExtras;
use heronite_data::{CollectionGame, Library};

use super::game_actions::{GameAction, GameActionItem};
use super::CollectionView;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;
use heronite_i18n::{n_, tr, trn};

pub(super) struct ContextMenuState {
    pub key: SharedString,
    pub position: Point<Pixels>,
    /// The one flyout shown, if any.
    pub open: Option<Flyout>,
    /// Opened on a selected game: the menu acts on the whole selection.
    pub batch: bool,
}

/// Rows of the menu that open a flyout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Flyout {
    Status,
    /// The Play / Install row: the game's actions or the other ways to install.
    Install,
    Categories,
    /// "Manage installation" (the store's install actions).
    Manage,
    /// "Saves": the backup now and the after-play backup switch.
    Saves,
    /// "Shortcuts": desktop / menu shortcuts, Steam, "Remove from recent".
    Shortcuts,
    /// "Help": the game's log and Troubleshoot.
    Help,
    /// "Metadata" of a selection (`metadata_menu.rs`).
    Metadata,
    /// One extension `game_menu` nested submenu (max 1 flyout level).
    Ext(usize),
}

/// Groups of a game's context menu, in order: play, organize (status,
/// categories, favourite, hidden), the game, its installation, what is added
/// to the game (mods, ReShade), shortcuts,
/// removing it, the log, extension items, then "Select multiple".
const GROUPS: usize = 10;

/// The store's install actions (verify, modify, move...): one "Manage
/// installation" row with a flyout.
const INSTALL_GROUP: usize = 3;

/// The submenus the context menu folds a few rows into: the store's install
/// actions ("Manage installation"), the shortcuts and the help. With a
/// single action the row stays plain.
const SUBMENUS: [(Flyout, &str, Icon, &str); 3] = [
    (Flyout::Manage, "cm-manage", Icon::Build, n_!("Manage installation")),
    (Flyout::Shortcuts, "cm-shortcuts", Icon::OpenInNew, n_!("Shortcuts")),
    (Flyout::Help, "cm-help", Icon::InfoOutlined, n_!("Help")),
];

/// The submenu an action of the menu sits in, if any.
fn submenu_of(action: &GameAction) -> Option<Flyout> {
    use GameAction as A;
    match action {
        A::Shortcuts { .. } | A::Steam { .. } | A::RemoveRecent => Some(Flyout::Shortcuts),
        A::Log | A::Troubleshoot => Some(Flyout::Help),
        a if menu_place(a).0 == INSTALL_GROUP => Some(Flyout::Manage),
        _ => None,
    }
}

/// Actions under the "Saves" row.
fn in_saves(action: &GameAction) -> bool {
    matches!(action, GameAction::Ludusavi | GameAction::AutoBackup { .. })
}

/// Group and place in the group of an action in the context menu.
fn menu_place(action: &GameAction) -> (usize, u8) {
    use super::epic::EpicAction as E;
    use GameAction as A;
    match action {
        A::Primary | A::BackToGame | A::PlayWith(_) | A::User(_) | A::OpenClient | A::EditActions | A::InstallWay(_) => (0, 0),
        A::SteamPlay | A::PlayCopy(_) => (0, 1),
        A::SteamInstall => (0, 2),
        A::Epic(E::Update) => (0, 3),
        A::Epic(E::ShowInDownloads) => (0, 4),
        A::Epic(E::Import) => (0, 5),
        A::PlayAsPc => (0, 6),
        A::Status(_) | A::Category { .. } => (1, 0),
        A::Favourite => (1, 1),
        A::Hide => (1, 2),
        A::UngroupCopies => (1, 3),

        A::Settings => (2, 0),
        A::EditGame => (2, 1),
        A::Metadata => (2, 2),
        A::OpenFolder => (2, 3),
        A::Ludusavi | A::AutoBackup { .. } => (2, 4),
        A::Details | A::Covers | A::EditPlaytime | A::Epic(E::Sync) => (2, 5),
        A::Epic(E::Verify) => (3, 0),
        A::Epic(E::Modify) => (3, 1),
        A::Epic(E::Move) => (3, 2),
        A::Epic(E::Relocate) => (3, 3),
        A::Epic(E::Eos) => (3, 4),
        A::Epic(E::Forget) => (3, 5),
        // What is added to the game: a group of its own, above the shortcuts.
        A::Mods => (4, 0),
        A::Reshade => (4, 1),
        A::Shortcuts { .. } => (5, 0),
        A::Steam { .. } => (5, 1),
        A::RemoveRecent => (5, 2),
        A::Epic(E::Uninstall) => (6, 0),
        A::SteamUninstall => (6, 1),
        A::LocalUninstall => (6, 2),
        A::RemoveFromCollection => (6, 3),
        A::Log => (7, 0),
        A::Troubleshoot => (7, 1),
    }
}

pub(super) fn item(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(12.))
        .py(px(6.))
        .min_h(px(34.))
        .rounded(px(theme::R_ITEM))
        .text_size(px(14.))
        .text_color(theme::text_primary())
        .cursor_pointer()
        .hover(|s| s.bg(theme::menu_item_hover()).text_color(theme::text_bright()))
}

/// A line that cannot be clicked: the sparkle and "In: …" with the smart
/// categories `names` (the menus and the dock).
pub(super) fn smart_in_line(id: impl Into<ElementId>, names: &[String]) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(12.))
        .py(px(6.))
        .min_h(px(34.))
        .text_size(px(13.))
        .text_color(theme::text_muted())
        .child(icon(Icon::AutoAwesome, px(18.), theme::text_dim()))
        .child(div().flex_1().min_w_0().truncate().child(tr!("In: {names}", names = names.join(", ")).to_string()))
        .tooltip(crate::ui::tooltip(tr!("Smart categories: their rules put the game in them.")))
}

/// Inner padding of the menu (and its flyouts).
const PAPER_PAD: f32 = 6.;

fn paper() -> Div {
    crate::ui::glass::glass_menu_surface(theme::R_MENU).flex().flex_col().gap(px(2.)).p(px(PAPER_PAD))
}

/// Puts an absolute flyout next to its row, clear of the menu's edge: the
/// row is inset by the menu padding, so step over it plus a small gap.
pub(super) fn place_flyout(fly: Div, left: bool) -> Div {
    let offset = px(PAPER_PAD + 4.);
    if left {
        fly.right(relative(1.)).mr(offset)
    } else {
        fly.left(relative(1.)).ml(offset)
    }
}

impl CollectionView {
    pub(super) fn open_context_menu(&mut self, key: SharedString, position: Point<Pixels>, cx: &mut Context<Self>) {
        let batch = self.sel.contains(&key);
        self.sel.pop = None;
        self.context_menu = Some(ContextMenuState { key, position, open: None, batch });
        cx.notify();
    }

    /// Opens the log viewer on the logs of the game under `key`.
    pub(super) fn open_game_log(&mut self, key: &str, cx: &mut Context<Self>) {
        let (Some(ctx), Some(game)) = (self.dialog_ctx(), self.lib.as_ref().and_then(|l| l.get(key)).cloned()) else { return };
        let (app, title) = (game.app_name.clone(), game.title.clone());
        let view = cx.new(|cx| crate::dialogs::log_viewer::LogViewerDialog::new(ctx, app, title, cx));
        self.open_dialog(view, cx);
    }

    fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        self.context_menu = None;
        cx.notify();
    }

    /// Shows `which` flyout and folds the others (`None`: folds them all).
    fn show_flyout(&mut self, which: Option<Flyout>, cx: &mut Context<Self>) {
        if let Some(m) = self.context_menu.as_mut().filter(|m| m.open != which) {
            m.open = which;
            cx.notify();
        }
        if which == Some(Flyout::Metadata) {
            self.ensure_meta_counts(cx);
        }
    }

    /// Sets the status of the game under `key` (of every copy while they are grouped).
    pub(super) fn set_status(&mut self, key: &str, status_id: String, cx: &mut Context<Self>) {
        let games = self.with_copies(key);
        if games.is_empty() {
            return;
        }
        let writes: Vec<_> = games
            .iter()
            .map(|g| {
                let extras = SetStatusExtras {
                    runner: Some(g.runner.clone()),
                    title: Some(g.title.clone()),
                    playnite_id: g.meta.as_ref().map(|m| m.playnite_id.clone()),
                };
                (g.app_name.clone(), status_id.clone(), extras)
            })
            .collect();
        if let Err(err) = heronite_data::status::set_games_status(&self.data_paths, &writes) {
            self.show_toast(tr!("Could not change status: {err}", err = format!("{err:#}")), true, cx);
        } else {
            self.mark_onboarding(crate::dialogs::onboarding::Step::Statuses);
        }
        self.reload(cx);
    }

    pub(super) fn render_context_menu(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.context_menu.as_ref()?;
        let lib = self.lib.clone()?;
        lib.get(&state.key)?;
        let card_key = state.key.clone();
        let (position, open, batch) = (state.position, state.open, state.batch);
        let flyout_left = f32::from(crate::ui::content_bounds(window).right() - position.x) < 280. + 240.;
        if batch {
            let menu = self.batch_menu(open, flyout_left, cx);
            return Some(Self::menu_backdrop(menu, position, cx));
        }
        // A card of several copies offers the actions of the copy it acts on
        // (the one its Play starts): that copy's Play, Uninstall, Settings...
        let game = self.acting_copy(&card_key)?;
        let key: SharedString = game.key.clone().into();
        let playing = self.playing.contains_key(&game.app_name);

        // Rows by group (see `menu_place`); separators between the groups.
        let mut groups: [Vec<AnyElement>; GROUPS] = Default::default();
        groups[0].push(self.primary_row(&game, &key, playing, open == Some(Flyout::Install), flyout_left, cx).into_any_element());
        groups[1].push(Self::status_row(&lib, &game, &key, open == Some(Flyout::Status), flyout_left, cx).into_any_element());
        groups[1].push(self.categories_row(&game, &key, open == Some(Flyout::Categories), flyout_left, cx).into_any_element());
        if let Some(row) = self.smart_in_row(&game, cx) {
            groups[1].push(row.into_any_element());
        }
        // Everything else comes from the game's action list (shared with the
        // command palette, see `game_actions.rs`).
        let mut actions: Vec<GameActionItem> = self.game_actions(&game, cx).into_iter().filter(|a| a.in_menu).collect();
        actions.sort_by_key(|a| menu_place(&a.action));
        let (folded, actions): (Vec<_>, Vec<_>) = actions.into_iter().partition(|a| submenu_of(&a.action).is_some());
        let (saves, actions): (Vec<_>, Vec<_>) = actions.into_iter().partition(|a| in_saves(&a.action));
        let mut saves_row = self.saves_row(&key, saves, open == Some(Flyout::Saves), flyout_left, cx);
        let saves_at = menu_place(&GameAction::Ludusavi);
        for a in actions {
            let place = menu_place(&a.action);
            // The sorted rows reach past the saves' place: put the row in.
            if place > saves_at {
                groups[saves_at.0].extend(saves_row.take().map(IntoElement::into_any_element));
            }
            groups[place.0].push(Self::action_row(&key, a, true, cx).into_any_element());
        }
        groups[saves_at.0].extend(saves_row.map(IntoElement::into_any_element));
        // The submenus: one row each, in their actions' group; a single action stays a plain row.
        for (flyout, id, ic, label) in SUBMENUS {
            let inside: Vec<GameActionItem> = folded.iter().filter(|a| submenu_of(&a.action) == Some(flyout)).cloned().collect();
            let Some(group) = inside.first().map(|a| menu_place(&a.action).0) else { continue };
            if inside.len() == 1 {
                groups[group].extend(inside.into_iter().map(|a| Self::action_row(&key, a, true, cx).into_any_element()));
            } else {
                let row = Self::submenu_row(&key, (flyout, id, ic, tr(label)), inside, open == Some(flyout), flyout_left, cx);
                groups[group].push(row.into_any_element());
            }
        }
        groups[GROUPS - 2].extend(self.ext_game_menu_rows(&game, &key, playing, open, flyout_left, cx));
        groups[GROUPS - 1].push(self.select_row(&card_key, cx).into_any_element());
        let mut menu = paper().min_w(px(240.));
        for (i, rows) in groups.into_iter().filter(|g| !g.is_empty()).enumerate() {
            if i > 0 {
                menu = menu.child(crate::ui::dropdown::menu_separator());
            }
            menu = menu.children(rows);
        }
        Some(Self::menu_backdrop(menu, position, cx))
    }

    /// "Select multiple" (starts selecting with this game), or "Add to
    /// selection" while other games are selected.
    fn select_row(&self, key: &SharedString, cx: &mut Context<Self>) -> Stateful<Div> {
        let adding = self.sel.active();
        let k = key.clone();
        item("cm-select")
            .on_hover(cx.listener(|this, h: &bool, _, cx| {
                if *h {
                    this.show_flyout(None, cx);
                }
            }))
            .child(icon(if adding { Icon::Add } else { Icon::Checklist }, px(18.), theme::accent()))
            .child(if adding { tr!("Add to selection") } else { tr!("Select multiple") })
            .when(!adding, |d| d.child(div().flex_1()).child(crate::ui::controls::kbd(tr!("Ctrl click"))))
            .on_click(cx.listener(move |this, _, _, cx| this.start_selection(k.clone(), cx)))
    }

    /// The menu of a selected game: the batch changes for the whole selection.
    fn batch_menu(&mut self, open: Option<Flyout>, flyout_left: bool, cx: &mut Context<Self>) -> Div {
        let games = self.selected_games();
        let n = games.len();
        let status_fly = paper().min_w(px(230.)).max_h(px(420.)).child(
            div().id("cm-b-st-list").flex().flex_col().gap(px(2.)).overflow_y_scroll().children(self.batch_status_rows(&games, "cm-b", cx)),
        );
        let cats_fly = paper().w(px(320.)).child(self.batch_categories_body(&games, "cm-b", cx));
        let meta_fly = paper().w(px(300.)).children(self.metadata_rows("cm-b", false, cx));
        let fold = |which: Option<Flyout>| {
            cx.listener(move |this: &mut Self, h: &bool, _, cx: &mut Context<Self>| {
                if *h {
                    this.show_flyout(which, cx);
                }
            })
        };
        let sub = |id: &'static str, ic: Icon, label: SharedString, open: bool, body: Div, hover| {
            let row = item(id)
                .on_hover(hover)
                .child(icon(ic, px(18.), theme::text_muted()))
                .child(label)
                .child(div().flex_1())
                .child(icon(Icon::ChevronRight, px(18.), theme::text_muted()));
            let mut wrap = div().relative().child(row);
            if open {
                wrap = wrap.child(place_flyout(div().absolute().top(px(-6.)).occlude().child(body), flyout_left));
            }
            wrap
        };
        let status =
            sub("cm-b-status", Icon::Flag, tr!("Status").into(), open == Some(Flyout::Status), status_fly, fold(Some(Flyout::Status)));
        let cats =
            sub("cm-b-cats", Icon::Label, tr!("Add to").into(), open == Some(Flyout::Categories), cats_fly, fold(Some(Flyout::Categories)));
        let meta = sub(
            "cm-b-meta",
            Icon::CloudDownload,
            tr!("Metadata").into(),
            open == Some(Flyout::Metadata),
            meta_fly,
            fold(Some(Flyout::Metadata)),
        );
        let all_fav = games.iter().all(|g| g.favourite);
        let all_hidden = games.iter().all(|g| g.hidden);
        let removable = !self.removable_selection().0.is_empty();
        let plain =
            |id: &'static str, ic: Icon, label: &str| item(id).child(icon(ic, px(18.), theme::text_muted())).child(label.to_string());
        paper()
            .min_w(px(250.))
            .child(div().px(px(12.)).pt(px(6.)).pb(px(4.)).text_size(px(12.)).text_color(theme::text_dim()).child(trn!(
                n,
                "{n} game selected",
                "{n} games selected"
            )))
            .child(status)
            .child(cats)
            .child(
                plain(
                    "cm-b-fav",
                    if all_fav { Icon::Favorite } else { Icon::FavoriteBorder },
                    if all_fav { tr!("Remove from favourites") } else { tr!("Add to favourites") },
                )
                .on_hover(fold(None))
                .on_click(cx.listener(|this, _, _, cx| this.batch_favourite(cx))),
            )
            .child(
                plain(
                    "cm-b-hide",
                    if all_hidden { Icon::Visibility } else { Icon::VisibilityOff },
                    if all_hidden { tr!("Unhide") } else { tr!("Hide") },
                )
                .on_hover(fold(None))
                .on_click(cx.listener(|this, _, _, cx| this.batch_hide(cx))),
            )
            .child(meta)
            .child(
                plain("cm-b-edit", Icon::Edit, tr!("Edit fields…"))
                    .child(div().flex_1())
                    .child(crate::ui::controls::kbd("F3"))
                    .on_hover(fold(None))
                    .on_click(cx.listener(|this, _, window, cx| this.open_batch_edit(window, cx))),
            )
            .when(n > 1, |d| {
                d.child(
                    plain("cm-b-copies", Icon::CallMerge, tr!("Link as copies of one game"))
                        .on_hover(fold(None))
                        .on_click(cx.listener(|this, _, _, cx| this.link_selected_copies(cx))),
                )
            })
            // Only games added to Heronite can leave the Collection; the dialog asks first.
            .when(removable, |d| {
                d.child(crate::ui::dropdown::menu_separator()).child(
                    item("cm-b-remove")
                        .text_color(theme::danger_text())
                        .child(icon(Icon::DeleteForever, px(18.), theme::danger_text()))
                        .child(tr!("Remove from Collection…"))
                        .on_hover(fold(None))
                        .on_click(cx.listener(|this, _, _, cx| this.open_batch_remove(cx))),
                )
            })
            .child(crate::ui::dropdown::menu_separator())
            .child(
                plain("cm-b-all", Icon::SelectAll, tr!("Select all"))
                    .child(div().flex_1())
                    .child(crate::ui::controls::kbd("Ctrl A"))
                    .on_hover(fold(None))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_all_shown();
                        cx.notify();
                    })),
            )
            .child(
                plain("cm-b-clear", Icon::Close, tr!("Clear selection"))
                    .child(div().flex_1())
                    .child(crate::ui::controls::kbd("Esc"))
                    .on_hover(fold(None))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        this.clear_selection();
                        cx.notify();
                    })),
            )
    }

    /// "Status" row with its flyout of statuses.
    fn status_row(
        lib: &Library,
        game: &CollectionGame,
        key: &SharedString,
        status_open: bool,
        flyout_left: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = game.status_id.clone();
        let mut status_row = div().relative().child(
            item("cm-status")
                .child(icon(Icon::Flag, px(18.), theme::text_muted()))
                .child(tr!("Status"))
                .child(div().flex_1())
                .child(icon(Icon::ChevronRight, px(18.), theme::text_muted()))
                .on_hover(cx.listener(|this, h: &bool, _, cx| {
                    if *h {
                        this.show_flyout(Some(Flyout::Status), cx);
                    }
                })),
        );
        if status_open {
            let mut fly = paper().py(px(6.)).min_w(px(220.)).max_h(px(420.));
            for st in lib.statuses.iter() {
                let id = st.id.clone();
                let k = key.clone();
                fly = fly.child(
                    item(SharedString::from(format!("cm-st-{}", st.id)))
                        .py(px(8.))
                        .child(div().size(px(10.)).rounded_full().bg(theme::status_color(&st.slug)))
                        .child(heronite_data::status::status_label(&st.name).to_string())
                        .when(st.id == current, |d| d.child(div().flex_1()).child(icon(Icon::Check, px(18.), theme::accent())))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_status(&k, id.clone(), cx);
                            this.close_context_menu(cx);
                        })),
                );
            }
            let fly = place_flyout(div().absolute().top(px(-6.)).occlude().child(fly), flyout_left);
            status_row = status_row.child(fly);
        }
        status_row
    }

    /// The smart categories the game is in, read only (its rules put it
    /// there): "In: Unplayed, Short ones". None while it is in none.
    fn smart_in_row(&self, game: &CollectionGame, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let names: Vec<String> = self.smart_categories_of(game).into_iter().map(|g| g.name.clone()).collect();
        (!names.is_empty()).then(|| {
            smart_in_line("cm-smart-in", &names).on_hover(cx.listener(|this, h: &bool, _, cx| {
                if *h {
                    this.show_flyout(None, cx);
                }
            }))
        })
    }

    /// "Add to" row with its flyout: every manual category with a check (a
    /// click puts the game in or out, the menu stays open), then "Manage
    /// categories…".
    fn categories_row(&self, game: &CollectionGame, key: &SharedString, open: bool, flyout_left: bool, cx: &mut Context<Self>) -> Div {
        let mut row = div().relative().child(
            item("cm-categories")
                .child(icon(Icon::Label, px(18.), theme::text_muted()))
                .child(tr!("Add to"))
                .child(div().flex_1())
                .child(icon(Icon::ChevronRight, px(18.), theme::text_muted()))
                .on_hover(cx.listener(|this, h: &bool, _, cx| {
                    if *h {
                        this.show_flyout(Some(Flyout::Categories), cx);
                    }
                })),
        );
        if !open {
            return row;
        }
        let mut fly = paper().py(px(6.)).min_w(px(220.)).max_h(px(420.));
        let mut list = div().id("cm-cat-list").flex().flex_col().gap(px(2.)).overflow_y_scroll().max_h(px(330.));
        if self.categories.is_empty() {
            list = list
                .child(div().px(px(12.)).py(px(6.)).text_size(px(13.)).text_color(theme::text_muted()).child(tr!("No categories yet.")));
        }
        for (i, name) in self.categories.names().enumerate() {
            let on = self.categories.contains(name, &game.runner, &game.app_name);
            let (k, name) = (key.clone(), name.to_string());
            list = list.child(
                item(SharedString::from(format!("cm-cat-{i}")))
                    .py(px(8.))
                    .child(crate::ui::controls::mini_checkbox(SharedString::from(format!("cm-cat-{i}-sw")), on, false).mt(px(0.)))
                    .child(div().min_w_0().truncate().child(name.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_game_category(&k, &name, !on, cx))),
            );
        }
        fly = fly.child(list).child(
            item("cm-cat-manage")
                .py(px(8.))
                .child(icon(Icon::Add, px(18.), theme::text_muted()))
                .child(tr!("Manage categories…"))
                .on_click(cx.listener(|this, _, window, cx| this.open_manage_categories(window, cx))),
        );
        let fly = place_flyout(div().absolute().top(px(-6.)).occlude().child(fly), flyout_left);
        row = row.child(fly);
        row
    }

    /// Play / Stop / Install; a not installed game with other ways to
    /// install gets them in a flyout (same as the arrow of the focus panel).
    fn primary_row(
        &mut self,
        game: &CollectionGame,
        key: &SharedString,
        playing: bool,
        install_open: bool,
        flyout_left: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let k = key.clone();
        let (label, ic) = if playing {
            (tr!("Stop"), Icon::Stop)
        } else if game.installed {
            (tr!("Play"), Icon::PlayArrow)
        } else {
            (tr!("Install"), Icon::Download)
        };
        // Not installed: the other ways to install; installed: the game's actions.
        let ways = !playing && super::install_options::has_more_ways(game);
        let more = ways || (!playing && game.installed && !self.actions_of(key).is_empty());
        let mut row = item("cm-primary")
            .on_hover(cx.listener(move |this, h: &bool, _, cx| {
                if *h {
                    this.show_flyout(more.then_some(Flyout::Install), cx);
                }
            }))
            .child(icon(ic, px(18.), theme::text_muted()))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.close_context_menu(cx);
                this.install_or_play(&k, window, cx);
            }));
        if more {
            row = row.child(div().flex_1()).child(icon(Icon::ChevronRight, px(18.), theme::text_muted()));
        }
        let mut wrap = div().relative().child(row);
        if more && install_open {
            wrap = wrap.child(if ways { self.install_flyout(game, flyout_left, cx) } else { self.actions_flyout(key, flyout_left, cx) });
        }
        wrap
    }

    /// A row of [`SUBMENUS`] ("Manage installation", "Shortcuts", "Help")
    /// with its actions in a flyout.
    fn submenu_row(
        key: &SharedString,
        (flyout, id, ic, label): (Flyout, &'static str, Icon, &'static str),
        actions: Vec<GameActionItem>,
        open: bool,
        flyout_left: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut row = div().relative().child(
            item(id)
                .child(icon(ic, px(18.), theme::text_muted()))
                .child(label)
                .child(div().flex_1())
                .child(icon(Icon::ChevronRight, px(18.), theme::text_muted()))
                .on_hover(cx.listener(move |this, h: &bool, _, cx| {
                    if *h {
                        this.show_flyout(Some(flyout), cx);
                    }
                })),
        );
        if open {
            let rows: Vec<Stateful<Div>> = actions.into_iter().map(|a| Self::action_row(key, a, false, cx)).collect();
            let fly = paper().min_w(px(240.)).children(rows);
            row = row.child(place_flyout(div().absolute().top(px(-6.)).occlude().child(fly), flyout_left));
        }
        row
    }

    /// "Saves" with the backup now and the after-play backup switch in a
    /// flyout (a click on the switch keeps it open). `None` without either.
    fn saves_row(
        &self,
        key: &SharedString,
        actions: Vec<GameActionItem>,
        open: bool,
        flyout_left: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if actions.is_empty() {
            return None;
        }
        let mut row = div().relative().child(
            item("cm-saves")
                .child(icon(Icon::Save, px(18.), theme::text_muted()))
                .child(tr!("Saves"))
                .child(div().flex_1())
                .child(icon(Icon::ChevronRight, px(18.), theme::text_muted()))
                .on_hover(cx.listener(|this, h: &bool, _, cx| {
                    if *h {
                        this.show_flyout(Some(Flyout::Saves), cx);
                    }
                })),
        );
        if !open {
            return Some(row);
        }
        let global_enabled = self.lib.as_ref().is_some_and(|l| l.settings.ludusavi.enabled);
        let rows = actions.into_iter().map(|a| match a.action {
            GameAction::AutoBackup { on } => {
                let k = key.clone();
                let current_on = !on;
                let desc = match (global_enabled, current_on) {
                    (true, true) => tr!("After each session of this game"),
                    (true, false) => tr!("Off for this game"),
                    (false, true) => tr!("On for this game"),
                    (false, false) => tr!("Off by default; turn on for this game"),
                };
                item(SharedString::from(format!("cm-{}", a.id)))
                    .py(px(8.))
                    .child(crate::ui::controls::mini_checkbox("cm-auto-backup-sw", current_on, false).mt(px(0.)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(tr!("Automatic backup"))
                            .child(div().text_size(px(12.)).text_color(theme::text_dim()).child(desc)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_auto_backup(&k, on, window, cx);
                    }))
            }
            _ => Self::action_row(key, a, false, cx),
        });
        let fly = paper().min_w(px(260.)).children(rows);
        row = row.child(place_flyout(div().absolute().top(px(-6.)).occlude().child(fly), flyout_left));
        Some(row)
    }

    /// One plain row: a click runs the action. In the menu itself (`fold`)
    /// hovering it folds the open flyouts; rows inside a flyout keep it open.
    fn action_row(key: &SharedString, a: GameActionItem, fold: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let (k, action) = (key.clone(), a.action);
        item(SharedString::from(format!("cm-{}", a.id)))
            .on_hover(cx.listener(move |this, h: &bool, _, cx| {
                if fold && *h {
                    this.show_flyout(None, cx);
                }
            }))
            .child(icon(a.icon, px(18.), theme::text_muted()))
            .child(a.label)
            .on_click(cx.listener(move |this, _, window, cx| this.run_game_action(&k, &action, window, cx)))
    }

    /// Extension-contributed `game_menu` rows for `game`, evaluated in 0 ms
    /// against `ExtThemeData` / `ExtSnapshot` (zero JS on menu open), with `✓`
    /// checkmarks and up to 1 nested flyout level.
    fn ext_game_menu_rows(
        &self,
        game: &CollectionGame,
        key: &SharedString,
        playing: bool,
        open: Option<Flyout>,
        flyout_left: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        use crate::ui::hui::{cached_manifests, contribution_slot, eval_ext_when, ext_icon, Contribution, ExtWhenGame};
        let manifests = cached_manifests();
        if manifests.is_empty() {
            return Vec::new();
        }
        let mut slot_key = "";
        let ext_data = crate::services::extensions::theme_data(Some(&game.key));
        let gctx = ExtWhenGame { selected: true, installed: game.installed, playing, favourite: game.favourite };
        let mut candidates = Vec::new();
        for m in manifests {
            for mi in &m.contributes.game_menu {
                if let Some(expr) = &mi.when {
                    if !eval_ext_when(expr, &m.id, ext_data.as_deref(), gctx) {
                        continue;
                    }
                }
                let (slot, item_id) = contribution_slot(Contribution::GameMenu, &m.id, &mi.id);
                slot_key = slot;
                candidates.push((item_id, (m.id.clone(), mi.clone())));
            }
        }
        let ordered = crate::ui::hui::slots::filter_and_order(slot_key, candidates);
        let mut rows = Vec::new();
        for (idx, (_, (ext_id, mi))) in ordered.into_iter().enumerate() {
            let ic = mi.icon.as_deref().map(ext_icon).unwrap_or(Icon::Extension);
            if !mi.items.is_empty() {
                // Max 1 nested flyout level: leaf sub-items only.
                let sub_items: Vec<_> = mi
                    .items
                    .iter()
                    .filter(|sub| sub.command.is_some())
                    .filter(|sub| sub.when.as_deref().is_none_or(|e| eval_ext_when(e, &ext_id, ext_data.as_deref(), gctx)))
                    .collect();
                if sub_items.is_empty() {
                    continue;
                }
                let flyout = Flyout::Ext(idx);
                let mut wrap = div().relative().child(
                    item(SharedString::from(format!("cm-ext-{idx}")))
                        .child(icon(ic, px(18.), theme::text_muted()))
                        .child(mi.label.clone())
                        .child(div().flex_1())
                        .child(icon(Icon::ChevronRight, px(18.), theme::text_muted()))
                        .on_hover(cx.listener(move |this, h: &bool, _, cx| {
                            if *h {
                                this.show_flyout(Some(flyout), cx);
                            }
                        })),
                );
                if open == Some(flyout) {
                    let mut fly = paper().min_w(px(230.));
                    for (si, sub) in sub_items.into_iter().enumerate() {
                        let Some(cmd) = sub.command.clone() else { continue };
                        let checked = sub.checked.as_deref().is_some_and(|e| eval_ext_when(e, &ext_id, ext_data.as_deref(), gctx));
                        let sub_ic = sub.icon.as_deref().map(ext_icon);
                        let eid = ext_id.clone();
                        let gkey = key.to_string();
                        fly = fly.child(
                            item(SharedString::from(format!("cm-ext-{idx}-sub-{si}")))
                                .children(sub_ic.map(|i| icon(i, px(18.), theme::text_muted())))
                                .child(sub.label.clone())
                                .when(checked, |d| d.child(div().flex_1()).child(icon(Icon::Check, px(18.), theme::accent())))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.close_context_menu(cx);
                                    this.invoke_ext_command(eid.clone(), cmd.clone(), serde_json::json!({ "gameKey": gkey }), cx);
                                })),
                        );
                    }
                    wrap = wrap.child(place_flyout(div().absolute().top(px(-6.)).occlude().child(fly), flyout_left));
                }
                rows.push(wrap.into_any_element());
            } else if let Some(cmd) = mi.command {
                let checked = mi.checked.as_deref().is_some_and(|e| eval_ext_when(e, &ext_id, ext_data.as_deref(), gctx));
                let eid = ext_id.clone();
                let gkey = key.to_string();
                let row = item(SharedString::from(format!("cm-ext-{idx}")))
                    .on_hover(cx.listener(|this, h: &bool, _, cx| {
                        if *h {
                            this.show_flyout(None, cx);
                        }
                    }))
                    .child(icon(ic, px(18.), theme::text_muted()))
                    .child(mi.label.clone())
                    .when(checked, |d| d.child(div().flex_1()).child(icon(Icon::Check, px(18.), theme::accent())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_context_menu(cx);
                        this.invoke_ext_command(eid.clone(), cmd.clone(), serde_json::json!({ "gameKey": gkey }), cx);
                    }));
                rows.push(row.into_any_element());
            }
        }
        rows
    }

    /// Full-window click catcher that closes the menu, with `menu` anchored at `position`.
    fn menu_backdrop(menu: Div, position: Point<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        deferred(
            div()
                .id("cm-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_context_menu(cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| this.close_context_menu(cx)))
                .child(
                    anchored()
                        .position(position)
                        .snap_to_window_with_margin(px(8.))
                        .child(div().occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(menu)),
                ),
        )
        .with_priority(20)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{menu_place, GameAction};

    #[test]
    fn mods_share_the_group_of_reshade_and_come_first() {
        let (mods, reshade) = (menu_place(&GameAction::Mods), menu_place(&GameAction::Reshade));
        assert_eq!(mods.0, reshade.0);
        assert!(mods.1 < reshade.1);
        assert_ne!(mods.0, menu_place(&GameAction::Settings).0);
    }
}
