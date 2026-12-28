use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::CollectionGame;

use super::epic::Request;
use super::CollectionView;
use crate::dialogs::add_game::{Mode, Prefill};
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;
use heronite_i18n::tr;

/// What "Install" does today for `game`, if its store can install it.
pub(super) fn store_install_label(game: &CollectionGame) -> Option<&'static str> {
    use heronite_data::clients::Client;
    if let Some(client) = game.client() {
        // The client installs its games: "Install" opens it.
        return Some(match client {
            Client::BattleNet => tr!("Install with Battle.net"),
            Client::Ea => tr!("Install with the EA app"),
            Client::Ubisoft => tr!("Install with Ubisoft Connect"),
            Client::Rockstar => tr!("Install with the Rockstar Games Launcher"),
        });
    }
    if game.runner == "legendary" {
        Some(tr!("Install with Epic Games"))
    } else if game.runner == "gog" {
        Some(tr!("Install with GOG"))
    } else if game.runner == "nile" {
        Some(tr!("Install with Amazon Games"))
    } else if game.runner == "itch" {
        Some(tr!("Install with itch.io"))
    } else if game.steam_app_id.as_deref().is_some_and(|id| !id.is_empty()) {
        Some(tr!("Install with Steam"))
    } else {
        None
    }
}

/// The primary action of an uninstalled game. Cards and quick search
/// keep this small value instead of retaining the whole game.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum InstallAction {
    #[default]
    Install,
    Retry,
    Cleanup,
    Offline,
}

impl InstallAction {
    pub(super) fn of(game: &CollectionGame) -> Self {
        match game.xbox_transfer() {
            Some("cleanup") => Self::Cleanup,
            Some("offline") => Self::Offline,
            _ if super::epic::xbox_partial_dir(game).is_some() => Self::Retry,
            _ => Self::Install,
        }
    }

    pub(super) fn button(self) -> (&'static str, Icon) {
        match self {
            Self::Cleanup => (tr!("Uninstall"), Icon::DeleteForever),
            Self::Offline => (tr!("Drive unavailable"), Icon::Warning),
            Self::Retry => (tr!("Download again"), Icon::Download),
            Self::Install => (tr!("Install"), Icon::Download),
        }
    }

    pub(super) fn hidden(self, installed: bool) -> bool {
        if !installed && self == Self::Cleanup {
            crate::ui::hidden_parts::hidden(heronite_package::ui_parts::UiPart::Uninstall)
        } else {
            crate::ui::hidden_parts::primary_hidden(installed)
        }
    }
}

pub(super) fn can_install_manually(game: &CollectionGame) -> bool {
    !game.installed
        && game.game.install.is_dlc != Some(true)
        && game.client().is_none()
        && !(cfg!(target_os = "linux") && game.is_xbox())
        && !store_brings_its_rom(game)
}

/// A store extension's emulated game: its store puts the ROM in the folder, not a program picked by hand,
/// so "Install" says it is not downloaded yet ([`crate::runtime::rom_not_downloaded`]).
fn store_brings_its_rom(game: &CollectionGame) -> bool {
    game.meta.as_deref().is_some_and(|m| m.source.starts_with("ext:") && m.launch_kind == "emulator")
}

/// "Install" has other ways next to it: the arrow / submenu are shown.
pub(super) fn has_more_ways(game: &CollectionGame) -> bool {
    can_install_manually(game) && store_install_label(game).is_some()
}

pub(super) fn steam_way(game: &CollectionGame) -> bool {
    !game.installed && game.steam_installable().is_some() && store_install_label(game) != Some(tr!("Install with Steam"))
}

/// One way to install, as listed by the arrow and the context submenu.
struct Way {
    id: &'static str,
    icon: Icon,
    label: &'static str,
    desc: &'static str,
    kind: WayKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WayKind {
    Store,
    EpicImport,
    Steam,
    Manual,
}

fn prefill(game: &CollectionGame) -> Prefill {
    let pick =
        |a: &Option<String>, b: Option<&String>| a.clone().filter(|s| !s.trim().is_empty()).or_else(|| b.cloned()).unwrap_or_default();
    let art = game.art.as_deref();
    Prefill {
        app_name: (game.runner == "sideload").then(|| game.app_name.clone()),
        title: game.title.clone(),
        square: pick(&game.game.art_square, art.and_then(|a| a.cover_url.as_ref())),
        hero: pick(&game.game.art_cover, art.and_then(|a| a.hero_url.as_ref())),
        convert: false,
    }
}

impl CollectionView {
    pub(super) fn install_or_play(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.primary_hidden(key) || self.ask_which_version(key, cx) || self.ask_how_to_play(key, cx) || self.play_main(key, cx) {
            return;
        }
        let lib = self.lib.clone();
        let Some(game) = lib.as_deref().and_then(|l| self.copy_to_play(l, key)).cloned() else { return };
        self.install_or_play_on(&game, window, cx);
    }

    pub(super) fn install_or_play_on(&mut self, game: &heronite_data::collection::Game, window: &mut Window, cx: &mut Context<Self>) {
        if !self.playing.contains_key(&game.app_name) && store_install_label(game).is_none() && can_install_manually(game) {
            if !self.open_recomp(game, window, cx) {
                self.open_manual_install(&game.key, window, cx);
            }
            return;
        }
        self.primary_action_on(game, cx);
    }

    pub(super) fn open_play_as_pc(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return };
        if game.runner != "sideload" {
            return;
        }
        let Some(ctx) = self.dialog_ctx() else { return };
        self.context_menu = None;
        self.open_menu = None;
        let fill = Prefill { convert: true, ..prefill(&game) };
        let view = cx.new(|cx| crate::dialogs::add_game::AddGameDialog::new(ctx, Mode::Install(fill), window, cx));
        self.open_dialog(view, cx);
    }

    pub(super) fn open_manual_install(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.facts.install_menu_open = false;
        let Some(game) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return };
        if !can_install_manually(&game) {
            return;
        }
        let Some(ctx) = self.dialog_ctx() else { return };
        self.context_menu = None;
        self.open_menu = None;
        let view = cx.new(|cx| crate::dialogs::add_game::AddGameDialog::new(ctx, Mode::Install(prefill(&game)), window, cx));
        self.open_dialog(view, cx);
    }

    fn install_ways(&mut self, game: &CollectionGame, cx: &mut Context<Self>) -> Vec<Way> {
        let mut ways = Vec::new();
        if let Some(label) = store_install_label(game) {
            ways.push(Way { id: "store", icon: Icon::Download, label, desc: tr!("Default for this game"), kind: WayKind::Store });
        }
        if self.epic_can_import(game, cx) {
            let desc = match game.runner.as_str() {
                "gog" => tr!("Use a copy of the game already on this computer"),
                "nile" => tr!("Use a copy of the game already on this computer"),
                _ => tr!("Use a copy already installed by Epic"),
            };
            ways.push(Way { id: "import", icon: Icon::FolderOpen, label: tr!("Import game"), desc, kind: WayKind::EpicImport });
        }
        if steam_way(game) {
            ways.push(Way {
                id: "steam",
                icon: Icon::SportsEsports,
                label: tr!("Install with Steam"),
                desc: tr!("You own it on Steam too"),
                kind: WayKind::Steam,
            });
        }
        if can_install_manually(game) {
            ways.push(Way {
                id: "manual",
                icon: Icon::Edit,
                label: tr!("Install manually\u{2026}"),
                desc: tr!("Run an installer or pick the game's files"),
                kind: WayKind::Manual,
            });
        }
        ways
    }

    pub(super) fn install_way_actions(
        &mut self,
        game: &CollectionGame,
        cx: &mut Context<Self>,
    ) -> Vec<super::game_actions::GameActionItem> {
        use super::game_actions::{GameAction, GameActionItem};
        // Without the flyout, Epic's "Import game" is a menu row of its own.
        if !has_more_ways(game) {
            return Vec::new();
        }
        self.install_ways(game, cx)
            .into_iter()
            .filter(|w| !matches!(w.kind, WayKind::Store))
            .map(|w| {
                GameActionItem::new(GameAction::InstallWay(w.kind), format!("way-{}", w.id), w.label, w.icon, "install instalar baixar")
                    .palette_only()
            })
            .collect()
    }

    pub(super) fn run_way(&mut self, key: &str, kind: WayKind, window: &mut Window, cx: &mut Context<Self>) {
        self.facts.install_menu_open = false;
        self.context_menu = None;
        match kind {
            // This game's store, as the other ways: never another copy's Play.
            WayKind::Store => {
                if let Some(game) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() {
                    self.primary_action_on(&game, cx);
                }
            }
            WayKind::EpicImport => self.epic.pending = Some(Request::Install { key: key.to_string(), import: true }),
            WayKind::Steam => self.install_with_steam(key, cx),
            WayKind::Manual => self.open_manual_install(key, window, cx),
        }
        cx.notify();
    }

    /// The ways as menu rows (`prefix` keeps the element ids apart).
    fn way_rows(&mut self, game: &CollectionGame, prefix: &str, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let ways = self.install_ways(game, cx);
        ways.into_iter()
            .map(|w| {
                let (key, kind) = (game.key.clone(), w.kind);
                crate::ui::dropdown::menu_item(SharedString::from(format!("{prefix}-{}", w.id)), false)
                    .child(icon(w.icon, px(18.), theme::text_muted()))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(w.label)
                            .child(div().text_size(px(12.)).text_color(theme::text_muted()).child(w.desc)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.run_way(&key, kind, window, cx)))
            })
            .collect()
    }

    /// The arrow next to "Install" (only when there is more than one way).
    pub(super) fn install_more_button(&self, game: &CollectionGame, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !has_more_ways(game) {
            return None;
        }
        let open = self.facts.install_menu_open;
        Some(
            div()
                .id("focus-install-more")
                .tooltip(crate::ui::tooltip(tr!("Other ways to install")))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(46.))
                .h(px(46.))
                .map(theme::control_corners)
                .bg(if open { theme::play_fill_hover() } else { theme::play_fill() })
                .hover(|s| s.bg(theme::play_fill_hover()))
                .cursor_pointer()
                .child(icon(Icon::ExpandMore, px(22.), theme::play_text()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.facts.install_menu_open = !this.facts.install_menu_open;
                    cx.notify();
                })),
        )
    }

    pub(super) fn install_menu(&mut self, game: &CollectionGame, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.facts.install_menu_open {
            return None;
        }
        let menu = crate::ui::dropdown::menu_panel(280.).children(self.way_rows(game, "focus-install", cx));
        let close = cx.listener(|this, _, _, cx| {
            this.facts.install_menu_open = false;
            cx.notify();
        });
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .child(
                    deferred(anchored().position(point(px(0.), px(0.))).child(
                        div().id("focus-install-catcher").w(px(20000.)).h(px(20000.)).occlude().on_mouse_down(MouseButton::Left, close),
                    ))
                    .with_priority(20),
                )
                .child(
                    div().absolute().top(px(52.)).left_0().child(
                        deferred(
                            anchored()
                                .snap_to_window_with_margin(px(8.))
                                .child(div().occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(menu)),
                        )
                        .with_priority(21),
                    ),
                )
                .into_any_element(),
        )
    }

    /// The context menu's flyout of the Install row (like the status one).
    pub(super) fn install_flyout(&mut self, game: &CollectionGame, flyout_left: bool, cx: &mut Context<Self>) -> AnyElement {
        let fly = crate::ui::glass::glass_menu_surface(theme::R_MENU)
            .flex()
            .flex_col()
            .gap(px(2.))
            .p(px(6.))
            .min_w(px(280.))
            .children(self.way_rows(game, "cm-install", cx));
        super::context_menu::place_flyout(div().absolute().top(px(-6.)).occlude().child(fly), flyout_left).into_any_element()
    }
}
