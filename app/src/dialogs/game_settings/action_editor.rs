use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::game_actions::{self, Action, ActionKind, PlaySetup};
use heronite_i18n::tr;

use super::actions::kind_can_be_main;
use super::GameSettingsDialog;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, help_text, icon_button_sm, tabs, toggle_row, ButtonKind};
use crate::ui::fields::{choose_path, input_box, labeled, new_input};
use crate::ui::game_actions::{default_name, kind_label};
use crate::ui::icon;

pub(super) struct Editor {
    pub(super) id: Option<String>,
    pub(super) name: Entity<InputState>,
    pub(super) kind: ActionKind,
    pub(super) target: Entity<InputState>,
    pub(super) args: Entity<InputState>,
    pub(super) plays: bool,
    /// The Play button starts it instead of the game's own way.
    pub(super) main: bool,
}

impl Editor {
    pub(super) fn text(input: &Entity<InputState>, cx: &App) -> String {
        input.read(cx).value().trim().to_string()
    }

    pub(super) fn can_save(&self, cx: &App) -> bool {
        !Self::text(&self.target, cx).is_empty()
    }

    /// "Main action" applies: what it opens can be what Play starts.
    pub(super) fn can_be_main(&self) -> bool {
        kind_can_be_main(self.kind, self.plays)
    }
}

/// The kinds, in the editor's order. A command runs in a Linux shell, which
/// Windows does not have (`heronite_launch::actions` refuses one there).
pub(super) const KINDS: &[ActionKind] =
    if cfg!(windows) { &[ActionKind::Program, ActionKind::Open] } else { &[ActionKind::Program, ActionKind::Command, ActionKind::Open] };

impl GameSettingsDialog {
    /// Opens the editor on `id`, or on a new action.
    pub(super) fn edit_action(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let current = id.as_ref().and_then(|id| self.actions.list.iter().find(|a| &a.id == id)).cloned().unwrap_or_default();
        let name = new_input(window, cx, &current.name, tr!("Mod manager"));
        let target = new_input(window, cx, &current.target, "");
        let args = new_input(window, cx, &current.args, tr!("Optional"));
        for input in [&name, &target, &args] {
            cx.subscribe_in(input, window, |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
        }
        // A command brought from Linux is edited into a program on Windows.
        let kind = if KINDS.contains(&current.kind) { current.kind } else { ActionKind::Program };
        let main = id.is_some() && self.main_id() == id;
        self.actions.editor = Some(Editor { id, name, kind, target, args, plays: current.counts_as_playing, main });
        self.actions.deleting = None;
        self.close_own(window, cx);
        cx.notify();
    }

    fn edit_new_action(&mut self, kind: ActionKind, name: &str, plays: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_action(None, window, cx);
        if let Some(e) = self.actions.editor.as_mut() {
            e.kind = kind;
            e.plays = plays;
            e.name.update(cx, |s, cx| s.set_value(name.to_string(), window, cx));
        }
    }

    pub(super) fn save_action(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.actions.editor.as_ref() else { return };
        if !e.can_save(cx) {
            return;
        }
        let target = Editor::text(&e.target, cx);
        let mut name = Editor::text(&e.name, cx);
        if name.is_empty() {
            name = default_name(e.kind, &target);
        }
        let action = Action {
            id: e.id.clone().unwrap_or_else(|| game_actions::new_id(&self.actions.list)),
            name,
            kind: e.kind,
            target,
            args: if e.kind == ActionKind::Program { Editor::text(&e.args, cx) } else { String::new() },
            counts_as_playing: e.plays && e.kind != ActionKind::Open,
        };
        let mut play = self.actions.play.clone();
        if e.main && action.can_be_main() {
            play.main = Some(action.id.clone());
        } else if play.main.as_deref() == Some(action.id.as_str()) {
            play.main = None;
        }
        let mut list = self.actions.list.clone();
        match list.iter_mut().find(|a| a.id == action.id) {
            Some(slot) => *slot = action,
            None => list.push(action),
        }
        self.write_actions(list, play, cx);
    }

    pub(super) fn delete_action(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut play = self.actions.play.clone();
        if let Some(i) = self.actions.list.iter().position(|a| a.id == id) {
            if i < play.at {
                play.at -= 1;
            }
        }
        if play.main.as_deref() == Some(id) {
            play.main = None;
        }
        let list = self.actions.list.iter().filter(|a| a.id != id).cloned().collect();
        self.write_actions(list, play, cx);
    }

    /// The Play button starts the game its own way again.
    pub(super) fn restore_own_play(&mut self, cx: &mut Context<Self>) {
        let play = PlaySetup { main: None, ..self.actions.play.clone() };
        self.write_actions(self.actions.list.clone(), play, cx);
    }

    /// The link that gives Play back to the game's own way: "Start with Steam again".
    pub(super) fn restore_label(&self) -> String {
        match self.actions.play.name.trim() {
            "" if self.launch.is_some() => tr!("Start the game's program again").to_string(),
            "" => tr!("Start with {name} again", name = heronite_data::copies::store_label(&self.game)),
            name => tr!("Start with {name} again", name),
        }
    }

    pub(super) fn empty_menu(&self, free: bool, cx: &mut Context<Self>) -> Div {
        let shortcuts = TEMPLATES.iter().enumerate().filter(|(_, t)| KINDS.contains(&t.kind)).map(|(i, t)| {
            let (kind, name, plays) = (t.kind, t.name, t.plays);
            icon_button_sm(
                SharedString::from(format!("gs-action-tpl-{i}")),
                ButtonKind::Glass,
                t.icon,
                template_text(t.label),
                free,
                cx.listener(move |this, _, window, cx| this.edit_new_action(kind, template_text(name), plays, window, cx)),
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .pt(px(12.))
            .pb(px(14.))
            .when(!free, |d| d.opacity(0.4))
            .child(help_text(tr!("Nothing here yet. Add a mod manager, a settings tool, a script or a web page.")))
            .child(div().flex().child(icon_button_sm(
                "gs-action-new",
                ButtonKind::Primary,
                Icon::Add,
                tr!("Add action"),
                free,
                cx.listener(|this, _, window, cx| this.edit_action(None, window, cx)),
            )))
            .child(div().text_size(px(12.)).text_color(theme::text_dim()).child(tr!("Or start from")))
            .child(div().flex().flex_wrap().gap(px(6.)).children(shortcuts))
    }

    pub(super) fn action_editor(&self, cx: &mut Context<Self>) -> Div {
        let Some(e) = self.actions.editor.as_ref() else { return div() };
        let weak = cx.entity().downgrade();
        let kinds: Vec<_> = KINDS.iter().map(|&k| (k, kind_label(k))).collect();
        let kind_tabs = tabs("gs-action-kind", &kinds, e.kind, move |k, _, cx| {
            weak.update(cx, |this, cx| {
                if let Some(e) = this.actions.editor.as_mut() {
                    e.kind = k;
                }
                cx.notify();
            })
            .ok();
        });
        let (target_label, target_help, browse) = match e.kind {
            // Windows runs its programs as they are: no Wine there.
            ActionKind::Program if cfg!(windows) => (tr!("Program"), tr!("Runs the program from its folder."), true),
            ActionKind::Program => {
                (tr!("Program"), tr!("Linux programs run directly; .exe files run with this game's Wine or Proton."), true)
            }
            ActionKind::Command => {
                (tr!("Command"), tr!("Runs in the game's folder, like a terminal opened there. Example: ./tools/patch.sh --all"), false)
            }
            ActionKind::Open => {
                (tr!("Address, file or folder"), tr!("Opened with your default app: a web page, a manual, the mods folder..."), true)
            }
        };
        let target_field =
            div().flex().items_center().gap(px(8.)).child(div().flex_1().min_w_0().child(input_box(&e.target, false))).when(browse, |d| {
                d.child(action_button(
                    "gs-action-browse",
                    ButtonKind::Glass,
                    tr!("Browse"),
                    true,
                    cx.listener(|_, _, window, cx| {
                        choose_path(window, cx, false, tr!("Select"), |this: &mut Self, path, window, cx| {
                            if let Some(e) = this.actions.editor.as_ref() {
                                e.target.update(cx, |s, cx| s.set_value(path, window, cx));
                            }
                        })
                    }),
                ))
            });
        let saving = self.actions.saving;
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .pt(px(2.))
            .pb(px(14.))
            .child(labeled(tr!("Name"), input_box(&e.name, false)))
            .child(labeled(tr!("What it opens"), kind_tabs))
            .child(div().flex().flex_col().gap(px(6.)).child(labeled(target_label, target_field)).child(help_text(target_help)));
        if e.kind == ActionKind::Program {
            col = col.child(labeled(tr!("Arguments"), input_box(&e.args, false)));
        }
        if e.kind != ActionKind::Open {
            col = col.child(
                toggle_row(
                    "gs-action-plays",
                    tr!("Counts as playing"),
                    Some(tr!("Starts like Play, with this game's settings; counts as playtime and Stop closes it.")),
                    e.plays,
                )
                .py(px(0.))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(e) = this.actions.editor.as_mut() {
                        e.plays = !e.plays;
                    }
                    cx.notify();
                })),
            );
        }
        if e.can_be_main() {
            col = col.child(
                toggle_row(
                    "gs-action-main",
                    tr!("Main action"),
                    Some(tr!("The Play button starts this instead of the game's usual way.")),
                    e.main,
                )
                .py(px(0.))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(e) = this.actions.editor.as_mut() {
                        e.main = !e.main;
                    }
                    cx.notify();
                })),
            );
        }
        col.child(self.action_footer(e, saving, cx))
    }

    fn action_footer(&self, e: &Editor, saving: bool, cx: &mut Context<Self>) -> Div {
        let confirming = e.id.as_ref().filter(|id| self.actions.deleting.as_ref() == Some(*id)).cloned();
        let footer = div().flex().items_center().gap(px(8.)).pt(px(2.));
        if let Some(id) = confirming {
            let name = self.actions.list.iter().find(|a| a.id == id).map(|a| a.name.clone()).unwrap_or_default();
            return footer
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(14.))
                        .text_color(theme::text_primary())
                        .child(tr!("Delete \u{201c}{name}\u{201d}?", name = name)),
                )
                .child(action_button(
                    "gs-action-keep",
                    ButtonKind::Ghost,
                    tr!("Cancel"),
                    !saving,
                    cx.listener(|this, _, _, cx| {
                        this.actions.deleting = None;
                        cx.notify();
                    }),
                ))
                .child(action_button(
                    "gs-action-del",
                    ButtonKind::Danger,
                    tr!("Delete"),
                    !saving,
                    cx.listener(move |this, _, _, cx| this.delete_action(&id, cx)),
                ));
        }
        let existing = e.id.clone();
        // Only on the action Play starts now: back to the game's own way, at once.
        let restore = (e.id.is_some() && self.main_id() == e.id).then(|| restore_link(self.restore_label(), !saving, cx));
        footer
            .children(existing.map(|id| {
                action_button(
                    "gs-action-rm",
                    ButtonKind::Danger,
                    tr!("Delete"),
                    !saving,
                    cx.listener(move |this, _, _, cx| {
                        this.actions.deleting = Some(id.clone());
                        cx.notify();
                    }),
                )
            }))
            .children(restore)
            .child(div().flex_1())
            .child(action_button(
                "gs-action-cancel",
                ButtonKind::Ghost,
                tr!("Cancel"),
                !saving,
                cx.listener(|this, _, _, cx| {
                    this.actions.editor = None;
                    cx.notify();
                }),
            ))
            .child(action_button(
                "gs-action-save",
                ButtonKind::Primary,
                if saving { tr!("Saving…") } else { tr!("Save") },
                e.can_save(cx) && !saving,
                cx.listener(|this, _, _, cx| this.save_action(cx)),
            ))
    }
}

/// A quiet text button: an undo arrow and the label, underlined on hover.
fn restore_link(label: String, enabled: bool, cx: &mut Context<GameSettingsDialog>) -> Stateful<Div> {
    let link = div()
        .id("gs-action-restore")
        .flex()
        .items_center()
        .gap(px(4.))
        .min_w_0()
        .px(px(6.))
        .text_size(px(13.))
        .text_color(theme::text_muted())
        .child(icon(Icon::Replay, px(16.), theme::text_muted()))
        .child(div().truncate().child(label));
    if !enabled {
        return link.opacity(0.4);
    }
    link.cursor_pointer()
        .hover(|s| s.text_color(theme::text_primary()).underline())
        .on_click(cx.listener(|this, _, _, cx| this.restore_own_play(cx)))
}

struct Template {
    label: &'static str,
    icon: Icon,
    kind: ActionKind,
    name: &'static str,
    plays: bool,
}

const TEMPLATES: [Template; 4] = [
    Template { label: "Mod manager", icon: Icon::Build, kind: ActionKind::Program, name: "Mod manager", plays: true },
    Template { label: "Settings tool", icon: Icon::Tune, kind: ActionKind::Program, name: "", plays: false },
    Template { label: "Script", icon: Icon::Terminal, kind: ActionKind::Command, name: "", plays: false },
    Template { label: "Web page", icon: Icon::Language, kind: ActionKind::Open, name: "", plays: false },
];

fn template_text(english: &'static str) -> &'static str {
    match english {
        "Mod manager" => tr!("Mod manager"),
        "Settings tool" => tr!("Settings tool"),
        "Script" => tr!("Script"),
        "Web page" => tr!("Web page"),
        other => other,
    }
}
