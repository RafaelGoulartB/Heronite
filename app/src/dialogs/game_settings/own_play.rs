//! The game's own way to start (its store, launcher or program) in the Actions
//! tab: its name in the menus, and, for a local game, its program.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::game_actions::PlaySetup;
use heronite_i18n::tr;

use super::action_editor::Editor;
use super::actions::play_summary;
use super::GameSettingsDialog;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, help_text, icon_button_sm, ButtonKind};
use crate::ui::fields::{input_box, labeled};
use crate::ui::icon;

impl GameSettingsDialog {
    /// The editor of the game's own way is open.
    pub(super) fn own_open(&self) -> bool {
        self.launch.as_ref().map_or(self.actions.own_open, |l| l.open)
    }

    /// Its name in the menus: the user's, else "Play".
    pub(super) fn own_label(&self) -> String {
        match self.actions.play.name.trim() {
            "" => tr!("Play").to_string(),
            name => name.to_string(),
        }
    }

    /// Opens its editor (an action's closes).
    pub(super) fn open_own(&mut self, cx: &mut Context<Self>) {
        if self.launch.is_some() {
            self.open_play(cx);
            return;
        }
        self.actions.own_open = true;
        self.actions.editor = None;
        self.actions.deleting = None;
        cx.notify();
    }

    /// Closes its editor, back to what is saved.
    pub(super) fn close_own(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_play(window, cx);
        self.actions.own_open = false;
        let saved = self.actions.play.name.clone();
        self.actions.own_name.update(cx, |s, cx| s.set_value(saved, window, cx));
    }

    /// The name typed differs from the saved one.
    pub(super) fn own_name_changed(&self, cx: &App) -> bool {
        Editor::text(&self.actions.own_name, cx) != self.actions.play.name.trim()
    }

    /// Saves its name and, for a local game, its program.
    pub(super) fn save_own(&mut self, cx: &mut Context<Self>) {
        if self.own_name_changed(cx) {
            let play = PlaySetup { name: Editor::text(&self.actions.own_name, cx), ..self.actions.play.clone() };
            self.write_actions(self.actions.list.clone(), play, cx);
        }
        match self.launch.as_mut() {
            Some(l) if l.dirty(cx) && l.can_save(cx) => self.save_launch(cx),
            Some(l) => l.open = false,
            None => {}
        }
        cx.notify();
    }

    /// The editor of a game another program starts (a store, a launcher, an
    /// emulator): its name, and how it starts, which only a main action changes.
    pub(super) fn own_editor(&mut self, cx: &mut Context<Self>) -> Div {
        if self.launch.is_some() {
            return self.play_editor(cx);
        }
        let saving = self.actions.saving;
        let how = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(theme::R_INPUT))
            .border_1()
            .border_color(theme::ink_a(0.08))
            .text_size(px(13.))
            .text_color(theme::text_dim())
            .child(icon(Icon::Lock, px(16.), theme::text_dim()))
            .child(div().min_w_0().truncate().child(play_summary(&self.game)));
        let footer = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .pt(px(2.))
            .child(icon_button_sm(
                "gs-own-replace",
                ButtonKind::Glass,
                Icon::Add,
                tr!("Add an action to start it instead"),
                !saving,
                cx.listener(|this, _, window, cx| {
                    this.edit_action(None, window, cx);
                    if let Some(e) = this.actions.editor.as_mut() {
                        e.plays = true;
                        e.main = true;
                    }
                }),
            ))
            .child(div().flex_1())
            .child(action_button(
                "gs-own-cancel",
                ButtonKind::Ghost,
                tr!("Cancel"),
                !saving,
                cx.listener(|this, _, window, cx| {
                    this.close_own(window, cx);
                    cx.notify();
                }),
            ))
            .child(action_button(
                "gs-own-save",
                ButtonKind::Primary,
                if saving { tr!("Saving…") } else { tr!("Save") },
                !saving && self.own_name_changed(cx),
                cx.listener(|this, _, _, cx| this.save_own(cx)),
            ));
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .pt(px(2.))
            .pb(px(14.))
            .child(self.own_name_field())
            .child(div().flex().flex_col().gap(px(6.)).child(labeled(tr!("How it starts"), how)).child(help_text(tr!(
                "To start it another way, such as with another Steam client, add an action and turn on \u{201c}Main action\u{201d}."
            ))))
            .child(footer)
    }

    /// "Name", for the menus and the "Ask how to play" choice.
    pub(super) fn own_name_field(&self) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(labeled(tr!("Name"), input_box(&self.actions.own_name, false)))
            .child(help_text(tr!("How it shows in the menu next to Play and when Play asks how to play.")))
    }
}
