use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::game_actions::{Action, PlaySetup};
use heronite_i18n::tr;

use super::context_menu::{item, place_flyout};
use super::CollectionView;
use crate::dialogs::game_settings::{GameSettingsDialog, Tab};
use crate::dialogs::play_choice::{Choice, PlayChoiceDialog};
use crate::icons::Icon;
use crate::theme;
use crate::ui::game_actions::{icon_of, menu_note, target_summary};
use crate::ui::icon;

impl CollectionView {
    /// The game's actions, in the user's order.
    pub(super) fn actions_of(&self, key: &str) -> &[Action] {
        self.user_actions.get(key).map(Vec::as_slice).unwrap_or_default()
    }

    /// How the game's own Play shows and what the Play button starts.
    pub(super) fn play_setup(&self, key: &str) -> PlaySetup {
        self.play_setups.get(key).cloned().unwrap_or_default()
    }

    /// The action the Play button starts instead of the game's own way.
    pub(super) fn main_action(&self, key: &str) -> Option<Action> {
        self.play_setups.get(key)?.main_action(self.actions_of(key)).cloned()
    }

    /// The name of the game's own way in the menus: the user's, else "Play".
    pub(super) fn own_play_label(&self, key: &str) -> String {
        own_label(&self.play_setup(key))
    }

    /// "Play with: Steam" (or the name the user gave the game's own way), for
    /// lists that start it while the Play button starts one of its actions.
    pub(super) fn own_way_label(&self, game: &heronite_data::CollectionGame) -> String {
        let setup = self.play_setup(&game.key);
        let option = match setup.name.trim() {
            "" => heronite_data::copies::store_label(game).to_string(),
            name => name.to_string(),
        };
        tr!("Play with: {option}", option)
    }

    /// Starts the action the Play button starts instead of the game's own way,
    /// when there is one and the game is installed and stopped (Play then
    /// stops it, or cancels its launch, as always): `true` when it did.
    pub(super) fn play_main(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(action) = self.main_action(key) else { return false };
        let Some(lib) = self.lib.clone() else { return false };
        let Some(game) = self.copy_to_play(&lib, key) else { return false };
        if !game.installed || self.playing.contains_key(&game.app_name) || self.preparing.contains_key(&game.app_name) {
            return false;
        }
        self.run_user_action(key, &action.id, cx);
        true
    }

    /// Runs the action `id` of the game under `key`.
    pub(super) fn run_user_action(&mut self, key: &str, id: &str, cx: &mut Context<Self>) {
        self.facts.launch_menu_open = false;
        self.context_menu = None;
        let Some(game) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return };
        let Some(action) = self.actions_of(key).iter().find(|a| a.id == id).cloned() else { return };
        if action.plays() && self.playing.contains_key(&game.app_name) {
            self.show_toast(tr!("{title} is already running.", title = game.title), true, cx);
            return;
        }
        if action.plays() && self.refuse_busy_launch(&game, cx) {
            return;
        }
        match self.runtime.run_action(&game, &action) {
            Ok(()) if !action.plays() => self.show_toast(tr!("Starting {name}\u{2026}", name = action.name), false, cx),
            Ok(()) => {}
            Err(err) => self.report_launch_error(err, cx),
        }
        cx.notify();
    }

    pub(super) fn ask_how_to_play(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if !self.ask_on_play.contains(key) {
            return false;
        }
        let Some(lib) = self.lib.clone() else { return false };
        let Some(game) = self.copy_to_play(&lib, key).cloned() else { return false };
        let busy = self.playing.contains_key(&game.app_name) || self.preparing.contains_key(&game.app_name);
        if ways_to_ask(game.installed, busy, self.actions_of(key)).is_empty() {
            return false;
        }
        let actions = self.actions_of(key).to_vec();
        self.open_play_choice(key, &game, &actions, cx);
        true
    }

    /// "Choose how to start the game" for `game` (under `key`): its own way and
    /// those of `actions` that play, in the Actions tab's order.
    pub(super) fn open_play_choice(&mut self, key: &str, game: &heronite_data::CollectionGame, actions: &[Action], cx: &mut Context<Self>) {
        self.facts.launch_menu_open = false;
        self.context_menu = None;
        let choices = play_choices(heronite_data::copies::store_label(game).to_string(), &self.play_setup(key), actions);
        let last = self.last_play_choice.get(key).cloned();
        let weak = cx.entity().downgrade();
        let k = key.to_string();
        let on_play: Rc<dyn Fn(Option<String>, &mut App)> = Rc::new(move |action, cx| {
            let k = k.clone();
            weak.update(cx, |this, cx| {
                this.dialog = None;
                this.dialog_sub = None;
                this.last_play_choice.insert(k.clone(), action.clone());
                match action {
                    None => this.play_now(&k, cx),
                    Some(id) => this.run_user_action(&k, &id, cx),
                }
                cx.notify();
            })
            .ok();
        });
        let weak = cx.entity().downgrade();
        let k = key.to_string();
        let on_edit: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |window, cx| {
            weak.update(cx, |this, cx| this.open_actions_editor(&k, window, cx)).ok();
        });
        let view = cx.new(|_| PlayChoiceDialog::new(game.title.clone(), choices, last, on_play, on_edit));
        self.open_dialog(view, cx);
    }

    /// The game settings on the Actions tab, where the actions are edited.
    pub(super) fn open_actions_editor(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.facts.launch_menu_open = false;
        self.context_menu = None;
        let (Some(ctx), Some(game)) = (self.dialog_ctx(), self.game_for(key)) else { return };
        let view = cx.new(|cx| GameSettingsDialog::new(ctx, game, Tab::Actions, window, cx));
        self.open_dialog(view, cx);
    }

    /// The context menu's flyout of the Play row: the actions, then "Edit
    /// actions". While Play starts one of them, the game's own way is there too.
    pub(super) fn actions_flyout(&mut self, key: &SharedString, flyout_left: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut fly = crate::ui::glass::glass_menu_surface(theme::R_MENU).flex().flex_col().gap(px(2.)).p(px(6.)).min_w(px(280.));
        let setup = self.play_setup(key);
        let actions = self.actions_of(key).to_vec();
        let main = setup.main_action(&actions).map(|a| a.id.clone());
        let note =
            self.lib.as_ref().and_then(|l| l.get(key)).map(|g| heronite_data::copies::store_label(g).to_string()).unwrap_or_default();
        for way in setup.ordered(&actions) {
            let k = key.to_string();
            let (id, ic, name, line, is_main) = match way {
                None if main.is_none() => continue,
                None => ("play".to_string(), Icon::PlayArrow, own_label(&setup), note.clone(), false),
                Some(a) => (a.id.clone(), icon_of(a), a.name.clone(), menu_note(a), main.as_deref() == Some(a.id.as_str())),
            };
            let run = way.map(|a| a.id.clone());
            fly = fly.child(
                item(SharedString::from(format!("cm-action-{id}")))
                    .child(icon(ic, px(18.), theme::text_muted()))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(name))
                            .child(div().text_size(px(12.)).text_color(theme::text_muted()).truncate().child(line)),
                    )
                    .when(is_main, |d| d.child(crate::pages::status_pill(tr!("Main"), theme::accent())))
                    .on_click(cx.listener(move |this, _, _, cx| match run.as_deref() {
                        Some(id) => this.run_user_action(&k, id, cx),
                        None => {
                            this.context_menu = None;
                            this.play_now(&k, cx);
                        }
                    })),
            );
        }
        let k = key.to_string();
        fly = fly.child(crate::ui::dropdown::menu_separator()).child(
            item("cm-action-edit")
                .child(icon(Icon::Edit, px(18.), theme::text_muted()))
                .child(tr!("Edit actions\u{2026}"))
                .on_click(cx.listener(move |this, _, window, cx| this.open_actions_editor(&k, window, cx))),
        );
        place_flyout(div().absolute().top(px(-6.)).occlude().child(fly), flyout_left).into_any_element()
    }
}

fn ways_to_ask(installed: bool, busy: bool, actions: &[Action]) -> Vec<Action> {
    if !installed || busy {
        return Vec::new();
    }
    // A command runs in a Linux shell: not offered on Windows (one brought from Linux).
    actions.iter().filter(|a| a.can_be_main()).cloned().collect()
}

/// The name of the game's own way: the user's, else "Play".
fn own_label(setup: &PlaySetup) -> String {
    match setup.name.trim() {
        "" => tr!("Play").to_string(),
        name => name.to_string(),
    }
}

/// The game's own way (`store`: what starts it) and the actions that play, in
/// the Actions tab's order.
fn play_choices(store: String, setup: &PlaySetup, actions: &[Action]) -> Vec<Choice> {
    let main = setup.main_action(actions).map(|a| a.id.as_str());
    setup
        .ordered(actions)
        .into_iter()
        .filter_map(|way| match way {
            None => {
                Some(Choice { action: None, label: own_label(setup), note: store.clone(), icon: Icon::PlayArrow, main: main.is_none() })
            }
            Some(a) if a.can_be_main() => Some(Choice {
                action: Some(a.id.clone()),
                label: a.name.clone(),
                note: target_summary(a),
                icon: icon_of(a),
                main: main == Some(a.id.as_str()),
            }),
            Some(_) => None,
        })
        .collect()
}

impl CollectionView {
    /// `HERONITE_DEBUG_DIALOG=play-choice:<key>`: "Choose how to start the game"
    /// of that game, its own actions or two made up (nothing is saved).
    pub(super) fn debug_play_choice(&mut self, key: &str, cx: &mut Context<Self>) {
        use heronite_data::game_actions::ActionKind;
        let Some(game) = self.lib.as_ref().and_then(|l| l.get(key)).cloned() else { return };
        let mut actions: Vec<Action> = self.actions_of(key).iter().filter(|a| a.plays()).cloned().collect();
        if actions.is_empty() {
            let made_up = |id: &str, name: &str, target: &str| Action {
                id: id.into(),
                name: name.into(),
                kind: ActionKind::Program,
                target: target.into(),
                counts_as_playing: true,
                ..Default::default()
            };
            actions = vec![
                made_up("recomp", "Recompiled (offline)", "/games/recomp/mkrecomp.exe"),
                made_up("online", "Online", "/games/online/launcher.exe"),
            ];
        }
        self.open_play_choice(key, &game, &actions, cx);
    }
}

#[cfg(test)]
mod tests {
    use heronite_data::game_actions::{Action, ActionKind, PlaySetup};

    use super::{play_choices, ways_to_ask};

    fn action(id: &str, kind: ActionKind, plays: bool) -> Action {
        Action { id: id.into(), name: id.into(), kind, target: "/x".into(), counts_as_playing: plays, ..Default::default() }
    }

    #[test]
    fn play_asks_only_when_free_with_ways_to_play() {
        let list = [
            action("recomp", ActionKind::Program, true),
            action("tool", ActionKind::Program, false),
            action("wiki", ActionKind::Open, true),
            action("online", ActionKind::Command, true),
        ];
        let ids = |v: Vec<Action>| v.into_iter().map(|a| a.id).collect::<Vec<_>>();
        let commands = if cfg!(windows) { vec![] } else { vec!["online"] };
        assert_eq!(ids(ways_to_ask(true, false, &list)), [vec!["recomp"], commands].concat());
        assert!(ways_to_ask(false, false, &list).is_empty());
        assert!(ways_to_ask(true, true, &list).is_empty());
        assert!(ways_to_ask(true, false, &list[1..3]).is_empty());
    }

    #[test]
    fn the_choices_follow_the_order_names_and_main_of_the_actions_tab() {
        let list = [action("tool", ActionKind::Program, false), action("alt", ActionKind::Program, true)];
        let setup = PlaySetup { name: "Steam".into(), at: 2, main: Some("alt".into()) };
        let choices = play_choices("Steam".into(), &setup, &list);
        let seen: Vec<_> = choices.iter().map(|c| (c.label.as_str(), c.action.as_deref(), c.main)).collect();
        assert_eq!(seen, [("alt", Some("alt"), true), ("Steam", None, false)], "only ways to play, in order");
        let plain = play_choices(String::new(), &PlaySetup::default(), &list);
        assert_eq!(plain.iter().map(|c| (c.action.as_deref(), c.main)).collect::<Vec<_>>(), [(None, true), (Some("alt"), false)]);
    }
}
