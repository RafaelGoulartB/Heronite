use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::library_host::{Question, QuestionAnswer, QuestionKind};
use heronite_i18n::tr;

use crate::console::kit::{self, u};
use crate::console::layers::{open_osk, HasLayer};
use crate::console::list::{ListNav, Outcome, Row};
use crate::console::{hint, Btn, Hint, Layer, Pad, PadTarget};
use crate::dialogs::DialogEvent;
use crate::services::extensions::{self, ExtensionsEvent, Reply};
use crate::theme;
use crate::ui::controls::{button, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::{input_box, labeled, new_input, paragraph};
use crate::ui::hui::{ext_display_name, host_badge};

/// The most items `ui.choose` shows before its list scrolls, in px.
const LIST_MAX_H: f32 = 360.;

/// A question an extension asks (`ui.confirm`, `ui.prompt`, `ui.choose`),
/// drawn by Heronite under the extension's name: Enter answers (the
/// highlighted item of a list), Esc cancels, ↑ ↓ move in a list. It closes,
/// cancelled, when the extension's process goes away (turned off, stopped,
/// removed).
pub struct ExtQuestionDialog {
    ext_name: String,
    question: Question,
    reply: Reply<Result<QuestionAnswer, String>>,
    /// Answered (Enter reaches both the field and the dialog): later answers do nothing.
    answered: bool,
    /// `ui.prompt`'s field on the desktop.
    input: Option<Entity<InputState>>,
    /// `ui.prompt`'s text in console mode (typed on the on-screen keyboard).
    typed: String,
    /// The highlighted item of `ui.choose`.
    focus: usize,
    list_scroll: ScrollHandle,
    console_list: ListNav,
    layer: Layer,
}

impl EventEmitter<DialogEvent> for ExtQuestionDialog {}

impl HasLayer for ExtQuestionDialog {
    fn layer_mut(&mut self) -> &mut Layer {
        &mut self.layer
    }
}

impl ExtQuestionDialog {
    pub fn new(
        ext_id: &str,
        question: Question,
        reply: Reply<Result<QuestionAnswer, String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = match &question.kind {
            QuestionKind::Prompt { value, placeholder, .. } => {
                let input = new_input(window, cx, value, placeholder.as_deref().unwrap_or(""));
                cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        this.confirm(cx);
                    }
                })
                .detach();
                if !crate::console::active() {
                    input.update(cx, |s, cx| s.focus(window, cx));
                }
                Some(input)
            }
            _ => None,
        };
        let typed = match &question.kind {
            QuestionKind::Prompt { value, .. } => value.clone(),
            _ => String::new(),
        };
        Self::watch_extension(ext_id, cx);
        Self {
            ext_name: ext_display_name(ext_id),
            question,
            reply,
            answered: false,
            input,
            typed,
            focus: 0,
            list_scroll: ScrollHandle::new(),
            console_list: ListNav::default(),
            layer: Layer::default(),
        }
    }

    /// Closes the question (cancelled) once the process that asked it is
    /// gone: the extension was turned off, stopped or removed, or it ended.
    fn watch_extension(ext_id: &str, cx: &mut Context<Self>) {
        when_extension_gone(ext_id, cx, |this, cx| this.answer(QuestionAnswer::Cancelled, cx));
    }

    fn answer(&mut self, answer: QuestionAnswer, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.answered, true) {
            return;
        }
        self.reply.send(Ok(answer));
        cx.emit(DialogEvent::Close);
    }

    /// The confirm button, Enter: yes, the text, or the highlighted item.
    fn confirm(&mut self, cx: &mut Context<Self>) {
        let answer = match &self.question.kind {
            QuestionKind::Confirm { .. } => QuestionAnswer::Confirmed,
            QuestionKind::Prompt { .. } => QuestionAnswer::Text(match &self.input {
                Some(input) if !crate::console::active() => input.read(cx).value().to_string(),
                _ => self.typed.clone(),
            }),
            QuestionKind::Choose { items, .. } => match items.get(self.focus) {
                Some(item) => QuestionAnswer::Chosen(item.id.clone()),
                None => QuestionAnswer::Cancelled,
            },
        };
        self.answer(answer, cx);
    }

    fn pick(&mut self, i: usize, cx: &mut Context<Self>) {
        self.focus = i;
        self.confirm(cx);
    }

    /// Esc, offered by the Collection before it closes the dialog.
    pub fn on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        self.answer(QuestionAnswer::Cancelled, cx);
        true
    }

    /// Enter answers; ↑ ↓ (and Tab) move in a list.
    pub fn on_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let ks = &ev.keystroke;
        let m = &ks.modifiers;
        // The Enter that ran the command, held, does not answer; console mode answers the pad.
        if crate::console::active() || ev.is_held || m.control || m.alt || m.platform {
            return false;
        }
        let n = match &self.question.kind {
            QuestionKind::Choose { items, .. } => items.len(),
            _ => 0,
        };
        match ks.key.as_str() {
            "enter" => self.confirm(cx),
            "up" if n > 0 => self.move_focus(n - 1, n),
            "tab" if n > 0 && m.shift => self.move_focus(n - 1, n),
            "down" | "tab" if n > 0 => self.move_focus(1, n),
            "home" if n > 0 => self.move_focus(n - self.focus, n),
            "end" if n > 0 => self.move_focus(n - 1 - self.focus, n),
            _ => return false,
        }
        cx.notify();
        true
    }

    fn move_focus(&mut self, by: usize, n: usize) {
        self.focus = (self.focus + by) % n;
        self.list_scroll.scroll_to_item(self.focus);
    }

    fn confirm_label(&self) -> SharedString {
        let label = match &self.question.kind {
            QuestionKind::Confirm { confirm, .. } | QuestionKind::Prompt { confirm, .. } => confirm.clone(),
            QuestionKind::Choose { .. } => None,
        };
        label.map_or_else(|| tr!("Continue").into(), Into::into)
    }

    fn cancel_label(&self) -> SharedString {
        let (QuestionKind::Confirm { cancel, .. } | QuestionKind::Prompt { cancel, .. } | QuestionKind::Choose { cancel, .. }) =
            &self.question.kind;
        cancel.clone().map_or_else(|| tr!("Cancel").into(), Into::into)
    }

    fn danger(&self) -> bool {
        matches!(self.question.kind, QuestionKind::Confirm { danger: true, .. })
    }

    fn message_lines(&self) -> impl Iterator<Item = &str> {
        self.question.message.as_deref().unwrap_or("").lines().filter(|l| !l.trim().is_empty())
    }

    fn item_row(&self, i: usize, label: &str, description: Option<&str>, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = i == self.focus;
        div()
            .id(SharedString::from(format!("ext-question-item-{i}")))
            .flex()
            .flex_col()
            .flex_none()
            .px(px(14.))
            .py(px(10.))
            .rounded(px(theme::R_TILE))
            .border_1()
            .border_color(if on { theme::accent_tint_border() } else { theme::card_border() })
            .bg(if on { theme::accent_tint() } else { theme::card_fill() })
            .cursor_pointer()
            .hover(|s| s.bg(if on { theme::accent_tint() } else { theme::ink_a(0.08) }))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(i, cx)))
            .child(div().truncate().font_weight(theme::W_BOLD).text_size(px(14.)).text_color(theme::text_primary()).child(label.to_owned()))
            .children(description.map(|d| div().text_size(px(12.)).text_color(theme::text_dim()).child(d.to_owned())))
    }

    fn console_rows(&self) -> Vec<Row> {
        let cancel = Row::action("cancel", self.cancel_label());
        match &self.question.kind {
            QuestionKind::Confirm { .. } => {
                let ok = Row::action("ok", self.confirm_label());
                vec![if self.danger() { ok.danger() } else { ok }, cancel]
            }
            QuestionKind::Prompt { label, .. } => vec![
                Row::text("text", label.clone().map_or_else(|| tr!("Text").into(), SharedString::from), self.typed.clone()),
                Row::action("ok", self.confirm_label()),
                cancel,
            ],
            QuestionKind::Choose { items, .. } => {
                let mut rows: Vec<Row> = items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| {
                        let row = Row::action(format!("c:{i}"), item.label.clone());
                        match &item.description {
                            Some(d) => row.desc(d.clone()),
                            None => row,
                        }
                    })
                    .collect();
                rows.push(cancel);
                rows
            }
        }
    }

    fn render_console(&mut self) -> AnyElement {
        let rows = self.console_rows();
        let mut body = div().flex().flex_col().flex_1().min_h_0().gap(u(12.)).child(
            div()
                .text_size(u(13.))
                .font_weight(theme::W_500)
                .text_color(theme::accent())
                .child(tr!("Extension \u{b7} {name}", name = self.ext_name.clone())),
        );
        for line in self.message_lines() {
            body = body.child(kit::body_text(line.to_owned()));
        }
        let list = self.console_list.render("console-ext-question", &rows, !self.layer.is_open());
        div()
            .absolute()
            .inset_0()
            .child(kit::modal(self.question.title.clone(), 680., body.child(list.flex_1().min_h_0())))
            .children(self.layer.view())
            .into_any_element()
    }
}

/// Runs `gone` once the process of extension `ext_id` running now goes away
/// (turned off, stopped, removed, or ended): a dialog it opened has no one
/// left to answer.
pub(super) fn when_extension_gone<V: 'static>(ext_id: &str, cx: &mut Context<V>, gone: impl Fn(&mut V, &mut Context<V>) + 'static) {
    let Some(svc) = extensions::extensions_started(cx) else { return };
    let pid_of = |svc: &extensions::ExtensionsService, id: &str| svc.manager().and_then(|m| m.supervisor().pid(id));
    let (ext_id, asked_by) = (ext_id.to_owned(), pid_of(svc.read(cx), ext_id));
    cx.subscribe(&svc, move |this, svc, ev: &ExtensionsEvent, cx| {
        if matches!(ev, ExtensionsEvent::Changed) && (asked_by.is_none() || pid_of(svc.read(cx), &ext_id) != asked_by) {
            gone(this, cx);
        }
    })
    .detach();
}

impl Render for ExtQuestionDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console();
        }
        let mut body = div().flex().flex_col().gap(px(12.)).child(div().flex().child(host_badge(&self.ext_name)));
        for line in self.message_lines() {
            body = body.child(paragraph(line.to_owned()));
        }
        match &self.question.kind {
            QuestionKind::Prompt { label, .. } => {
                if let Some(input) = &self.input {
                    body = match label {
                        Some(label) => body.child(labeled(label.clone(), input_box(input, false))),
                        None => body.child(input_box(input, false)),
                    };
                }
            }
            QuestionKind::Choose { items, .. } => {
                let rows: Vec<Stateful<Div>> =
                    items.iter().enumerate().map(|(i, item)| self.item_row(i, &item.label, item.description.as_deref(), cx)).collect();
                body = body.child(
                    div()
                        .id("ext-question-items")
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .max_h(px(LIST_MAX_H))
                        .overflow_y_scroll()
                        .track_scroll(&self.list_scroll)
                        .children(rows),
                );
            }
            QuestionKind::Confirm { .. } => {}
        }
        let mut footer = div().flex().gap(px(10.)).child(
            button("ext-question-cancel", ButtonKind::Glass, self.cancel_label())
                .on_click(cx.listener(|this, _, _, cx| this.answer(QuestionAnswer::Cancelled, cx))),
        );
        if !matches!(self.question.kind, QuestionKind::Choose { .. }) {
            let kind = if self.danger() { ButtonKind::Danger } else { ButtonKind::Primary };
            footer = footer
                .child(button("ext-question-confirm", kind, self.confirm_label()).on_click(cx.listener(|this, _, _, cx| this.confirm(cx))));
        }
        let entity = cx.entity().downgrade();
        dialog(
            DialogProps { id: "ext-question".into(), title: self.question.title.clone().into(), width: 520., height: None },
            body.into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                entity.update(cx, |this, cx| this.answer(QuestionAnswer::Cancelled, cx)).ok();
            },
        )
    }
}

impl PadTarget for ExtQuestionDialog {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        if pad == Pad::B {
            self.answer(QuestionAnswer::Cancelled, cx);
            return true;
        }
        let rows = self.console_rows();
        match self.console_list.on_pad(pad, &rows) {
            Outcome::Activate(id) => match id.as_ref() {
                "ok" => self.confirm(cx),
                "cancel" => self.answer(QuestionAnswer::Cancelled, cx),
                "text" => {
                    let title = match &self.question.kind {
                        QuestionKind::Prompt { label: Some(label), .. } => label.clone(),
                        _ => self.question.title.clone(),
                    };
                    let typed = self.typed.clone();
                    open_osk(&mut self.layer, &title, &typed, window, cx, |this, text, _, _| this.typed = text);
                }
                other => {
                    if let Some(i) = other.strip_prefix("c:").and_then(|n| n.parse::<usize>().ok()) {
                        self.pick(i, cx);
                    }
                }
            },
            Outcome::Ignored => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        if let Some(h) = self.layer.hints(cx) {
            return h;
        }
        vec![hint(Btn::A, tr!("Select")), hint(Btn::B, tr!("Cancel"))]
    }
}
