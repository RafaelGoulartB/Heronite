use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::game_actions::Action;
use heronite_data::CollectionGame;
use heronite_epic::launch_options::{self, LaunchOption};
use heronite_i18n::tr;
use heronite_launch::launch_option::KEY;

use super::CollectionView;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

/// The menu's rows: the default start, then each option.
pub(super) fn choices(options: &[LaunchOption]) -> Vec<Option<LaunchOption>> {
    std::iter::once(None).chain(options.iter().cloned().map(Some)).collect()
}

pub(super) fn choice_label(choice: &Option<LaunchOption>) -> String {
    match choice {
        None => tr!("Default").to_string(),
        Some(o) => o.label().to_string(),
    }
}

pub(super) fn options_of(paths: &heronite_data::DataPaths, game: &CollectionGame) -> (Vec<LaunchOption>, Option<LaunchOption>) {
    if game.runner != "legendary" || !game.store_installed() {
        return (Vec::new(), None);
    }
    let options = launch_options::list(paths, &game.app_name);
    if options.is_empty() {
        return (options, None);
    }
    let home = crate::env::home().unwrap_or_default();
    let current = heronite_data::game_config::load_game(paths, &game.app_name, &home)
        .get(KEY)
        .and_then(LaunchOption::from_value)
        .filter(|c| options.contains(c));
    (options, current)
}

impl CollectionView {
    /// Reads the focused Epic game's ways to start off the UI thread.
    pub(super) fn load_launch_options(&mut self, key: SharedString, game: std::sync::Arc<CollectionGame>, cx: &mut Context<Self>) {
        if game.runner != "legendary" || !game.store_installed() {
            return;
        }
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let (options, current) = cx.background_spawn(async move { options_of(&paths, &game) }).await;
            this.update(cx, |this, cx| {
                if this.selected.as_ref() == Some(&key) {
                    this.facts.launch_options = options;
                    this.facts.launch_current = current;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// After a reload (the game settings may have changed the pick).
    pub(super) fn refresh_launch_options(&mut self, cx: &mut Context<Self>) {
        let (Some(key), Some(lib)) = (self.selected.clone(), self.lib.clone()) else { return };
        if let Some(game) = lib.get(&key).cloned() {
            self.load_launch_options(key, game, cx);
        }
    }

    /// Saves `choice` as the game's way to start (`None`: the default).
    pub(super) fn set_launch_option(&mut self, key: &str, choice: Option<LaunchOption>, cx: &mut Context<Self>) {
        let Some(game) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return };
        let value = choice.as_ref().map(LaunchOption::to_value).unwrap_or(serde_json::Value::Null);
        let home = crate::env::home().unwrap_or_default();
        if let Err(err) = heronite_data::game_config::set_game_settings(&self.data_paths, &game.app_name, &home, &[(KEY.into(), value)]) {
            self.show_toast(format!("{err:#}"), true, cx);
            return;
        }
        if self.selected.as_deref() == Some(key) {
            self.facts.launch_current = choice;
        }
        cx.notify();
    }

    /// Picks `choice` and plays.
    pub(super) fn play_with(&mut self, key: &str, choice: Option<LaunchOption>, cx: &mut Context<Self>) {
        self.facts.launch_menu_open = false;
        self.context_menu = None;
        self.set_launch_option(key, choice, cx);
        self.play_now(key, cx);
    }

    pub(super) fn launch_more_button(&self, key: &str, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if self.facts.launch_options.is_empty() && self.actions_of(key).is_empty() {
            return None;
        }
        let open = self.facts.launch_menu_open;
        Some(
            div()
                .id("focus-launch-more")
                .tooltip(crate::ui::tooltip(tr!("Launch options")))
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
                    this.facts.launch_menu_open = !this.facts.launch_menu_open;
                    cx.notify();
                })),
        )
    }

    pub(super) fn back_to_game_button(&self, key: &str, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !heronite_overlay::game_window::supported() {
            return None;
        }
        let app_name = self.lib.as_ref()?.get(key)?.app_name.clone();
        Some(
            div()
                .id("focus-back-to-game")
                .tooltip(crate::ui::tooltip(tr!("Back to game")))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(46.))
                .h(px(46.))
                .map(theme::control_corners)
                .bg(theme::play_fill())
                .hover(|s| s.bg(theme::play_fill_hover()))
                .cursor_pointer()
                .child(icon(Icon::ArrowForward, px(22.), theme::play_text()))
                .on_click(cx.listener(move |this, _, _, cx| this.back_to_game(&app_name, cx))),
        )
    }

    /// Gives the focus to the running game's window.
    pub(super) fn back_to_game(&mut self, app_name: &str, cx: &mut Context<Self>) {
        let Some(pid) = self.runtime.pid_of(app_name) else {
            self.show_toast(tr!("Could not go back to the game: {err}", err = tr!("the game has not started yet")), true, cx);
            return;
        };
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { heronite_overlay::game_window::focus(pid) }).await;
            if let Err(e) = res {
                log::warn!("back to the game: {e}");
                this.update(cx, |this, cx| this.show_toast(tr!("Could not go back to the game: {err}", err = e), true, cx)).ok();
            }
        })
        .detach();
    }

    pub(super) fn launch_menu(&mut self, key: &SharedString, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.facts.launch_menu_open {
            return None;
        }
        let heading =
            |text: &str| div().px(px(10.)).pt(px(4.)).pb(px(4.)).text_size(px(12.)).text_color(theme::text_muted()).child(text.to_string());
        // `main`: what the Play button starts, marked when the game has other ways to play.
        let row =
            |id: String, active: bool, ic: Icon, tint: Rgba, label: String, desc: String, main: bool| {
                crate::ui::dropdown::menu_item(SharedString::from(id), active)
                    .child(icon(ic, px(18.), tint))
                    .child(div().flex().flex_col().flex_1().min_w_0().child(div().truncate().child(label)).when(!desc.is_empty(), |d| {
                        d.child(div().text_size(px(12.)).text_color(theme::text_muted()).truncate().child(desc))
                    }))
                    .when(main, |d| d.child(crate::pages::status_pill(tr!("Main"), theme::accent())))
            };
        let setup = self.play_setup(key);
        let actions = self.actions_of(key).to_vec();
        let main = setup.main_action(&actions).map(|a| a.id.clone());
        let more_ways = actions.iter().any(Action::can_be_main);
        let own_main = more_ways && main.is_none();
        let renamed = !setup.name.trim().is_empty();
        let mut menu = crate::ui::dropdown::menu_panel(300.);
        menu = menu.child(heading(if self.facts.launch_options.is_empty() && !more_ways { tr!("Play") } else { tr!("Play with") }));
        // The game's own way and the actions that play, in the order Start lists them.
        for way in setup.ordered(&actions) {
            match way {
                None if self.facts.launch_options.is_empty() => {
                    let k = key.to_string();
                    menu = menu.child(
                        row(
                            "focus-launch-play".into(),
                            false,
                            Icon::PlayArrow,
                            theme::accent(),
                            self.own_play_label(key),
                            tr!("How the game starts normally").into(),
                            own_main,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.facts.launch_menu_open = false;
                            this.play_now(&k, cx);
                            cx.notify();
                        })),
                    );
                }
                None => {
                    let current = self.facts.launch_current.clone();
                    for (i, choice) in choices(&self.facts.launch_options).into_iter().enumerate() {
                        let on = choice == current;
                        let desc = match &choice {
                            None => tr!("How the game starts normally").to_string(),
                            Some(LaunchOption::Basic { parameters, .. }) => parameters.clone(),
                            Some(LaunchOption::Dlc { .. }) => tr!("Starts this DLC instead of the game").to_string(),
                        };
                        let label = if choice.is_none() && renamed { self.own_play_label(key) } else { choice_label(&choice) };
                        let (ic, tint) = if on { (Icon::Check, theme::accent()) } else { (Icon::PlayArrow, theme::text_muted()) };
                        let k = key.to_string();
                        menu = menu.child(
                            row(format!("focus-launch-{i}"), on, ic, tint, label, desc, own_main && choice.is_none())
                                .on_click(cx.listener(move |this, _, _, cx| this.play_with(&k, choice.clone(), cx))),
                        );
                    }
                }
                Some(a) if a.can_be_main() => {
                    let (k, id) = (key.to_string(), a.id.clone());
                    menu = menu.child(
                        row(
                            format!("focus-action-{}", a.id),
                            false,
                            crate::ui::game_actions::icon_of(a),
                            theme::text_muted(),
                            a.name.clone(),
                            crate::ui::game_actions::menu_note(a),
                            main.as_deref() == Some(a.id.as_str()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.run_user_action(&k, &id, cx))),
                    );
                }
                Some(_) => {}
            }
        }
        let tools: Vec<Action> = actions.iter().filter(|a| !a.can_be_main()).cloned().collect();
        if !tools.is_empty() {
            menu = menu.child(crate::ui::dropdown::menu_separator()).child(heading(tr!("Actions")));
            for a in tools {
                let (k, id) = (key.to_string(), a.id.clone());
                menu = menu.child(
                    row(
                        format!("focus-action-{}", a.id),
                        false,
                        crate::ui::game_actions::icon_of(&a),
                        theme::text_muted(),
                        a.name.clone(),
                        crate::ui::game_actions::menu_note(&a),
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.run_user_action(&k, &id, cx))),
                );
            }
        }
        let k = key.to_string();
        let edit_label = if self.actions_of(key).is_empty() { tr!("Add an action\u{2026}") } else { tr!("Edit actions\u{2026}") };
        menu = menu.child(crate::ui::dropdown::menu_separator()).child(
            row("focus-action-edit".into(), false, Icon::Edit, theme::text_muted(), edit_label.into(), String::new(), false)
                .on_click(cx.listener(move |this, _, window, cx| this.open_actions_editor(&k, window, cx))),
        );
        let close = cx.listener(|this, _, _, cx| {
            this.facts.launch_menu_open = false;
            cx.notify();
        });
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .child(
                    deferred(anchored().position(point(px(0.), px(0.))).child(
                        div().id("focus-launch-catcher").w(px(20000.)).h(px(20000.)).occlude().on_mouse_down(MouseButton::Left, close),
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
}
