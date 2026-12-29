use gpui_kit::prelude::*;
use gpui_kit::*;

use heronite_i18n::tr;

use super::SettingsPanel;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, caption, card, row, toggle, with_sub_rows, ButtonKind};
use crate::ui::fields::{choose_path, field_label, input_box, path_field, select_field, select_menu_field, SelectOption};
use crate::ui::icon;

const SEARCH_FROM: usize = 8;

pub fn hint(text: &str) -> Div {
    div()
        .px(px(14.))
        .py(px(10.))
        .rounded(px(theme::R_INPUT))
        .bg(theme::accent_tint())
        .border_1()
        .border_color(theme::ink_a(0.08))
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(theme::text_primary())
        .child(text.to_string())
}

/// Small muted explanation (Heroic's `InfoIcon` tooltip / `InfoBox`).
pub fn help(text: &str) -> Div {
    div().text_size(px(13.)).line_height(px(18.)).text_color(theme::text_muted()).child(text.to_string())
}

/// A small round button with only an icon, at the end of a row.
pub fn round_button(id: String, ic: Icon) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded_full()
        .cursor_pointer()
        .hover(|s| s.bg(theme::ink_a(0.10)))
        .child(icon(ic, px(16.), theme::text_muted()))
}

pub fn danger_text(text: &str) -> Div {
    div().text_size(px(13.)).text_color(theme::danger_text()).child(text.to_string())
}

pub fn heading(text: &str) -> Div {
    caption(text.to_string())
}

/// Captions, each right over its card: the caption brings the room around it.
pub fn captioned() -> Div {
    div().flex().flex_col()
}

pub fn column() -> Div {
    div().flex().flex_col().gap(px(6.))
}

#[derive(Default)]
pub struct Rows(Vec<AnyElement>);

pub fn rows() -> Rows {
    Rows::default()
}

impl Rows {
    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.0.push(el.into_any_element());
        self
    }

    pub fn field(self, el: impl IntoElement) -> Self {
        self.child(div().py(px(12.)).child(el))
    }

    pub fn field_help(self, el: impl IntoElement, notes: Vec<Div>) -> Self {
        self.child(field_help(el, notes))
    }

    pub fn extend(mut self, more: Rows) -> Self {
        self.0.extend(more.0);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The rows as `parent`'s own, under it.
    pub fn under(self, parent: AnyElement) -> AnyElement {
        with_sub_rows(parent, self.0)
    }

    /// The card holding the rows (nothing when there are none).
    pub fn card(self) -> Div {
        if self.0.is_empty() {
            return div();
        }
        card(self.0)
    }
}

pub fn field_help(el: impl IntoElement, notes: Vec<Div>) -> AnyElement {
    div().flex().flex_col().gap(px(5.)).py(px(12.)).child(el).children(notes).into_any_element()
}

impl SettingsPanel {
    /// A technical path (a Wine binary, a prefix): a "Show path" link with
    /// the path in its tooltip; a click spells it out with "Hide path" next
    /// to it, and "Copy path" before that puts it on the clipboard (and says
    /// "Copied" for a moment).
    pub(super) fn path_note(&self, id: &'static str, path: &str, cx: &mut Context<Self>) -> Div {
        let shown = self.show_paths;
        let link = |id: SharedString| {
            div()
                .id(id)
                .flex_none()
                .text_size(px(12.))
                .text_color(theme::accent())
                .cursor_pointer()
                .hover(|s| s.text_color(theme::accent_overlay()))
        };
        let toggle = link(id.into())
            .child(if shown { tr!("Hide path") } else { tr!("Show path") })
            .when(!shown, |d| d.tooltip(crate::ui::tooltip(path.to_string())))
            .on_click(cx.listener(|this, _, _, cx| {
                this.show_paths = !this.show_paths;
                cx.notify();
            }));
        let copied = self.path_copied == Some(id);
        let copy = {
            let path = path.to_string();
            link(SharedString::from(format!("{id}-copy"))).child(if copied { tr!("Copied") } else { tr!("Copy path") }).on_click(
                cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                    this.path_copied = Some(id);
                    // "Copied" goes back to "Copy path" after a moment.
                    this.path_copied_task = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                        this.update(cx, |this, cx| {
                            this.path_copied = None;
                            cx.notify();
                        })
                        .ok();
                    }));
                    cx.notify();
                }),
            )
        };
        div()
            .flex()
            .items_start()
            .gap(px(14.))
            .child(div().flex_1().min_w_0().when(shown, |d| d.child(help(path))))
            .when(shown, |d| d.child(copy))
            .child(toggle)
    }

    /// A settings row: label, explanation and a switch. `disabled` shows it
    /// dimmed and inert.
    pub(super) fn toggle_row(
        &self,
        id: &'static str,
        key: &'static str,
        default: bool,
        label: &str,
        help_text: Option<&str>,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = self.flag(key, default);
        let group = if super::changes::group(id).is_some() { id } else { key };
        let mut row = self.switch_row(id, group, label, help_text, on, None, cx);
        if disabled {
            row = row.opacity(0.4).cursor_not_allowed();
        } else {
            row = row.on_click(cx.listener(move |this, _, _, cx| this.toggle(key, default, cx)));
        }
        row.into_any_element()
    }

    fn marked_field(&self, id: &str, labeled: bool, field: impl IntoElement, cx: &mut Context<Self>) -> Div {
        if labeled {
            self.marked(id, field, cx)
        } else {
            div().child(field)
        }
    }

    /// `toggle_row` with the reset button of `group` before the switch when
    /// it changed, and the chevron of what is under it (the caller adds the click).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn switch_row(
        &self,
        id: &'static str,
        group: &str,
        label: &str,
        help_text: Option<&str>,
        on: bool,
        fold: Option<Stateful<Div>>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let control = div().flex().items_center().gap(px(10.)).children(self.reset_button(group, cx)).children(fold).child(toggle(
            SharedString::from(format!("{id}-sw")),
            on,
            false,
        ));
        row(label.to_string(), help_text, control).id(id).cursor_pointer()
    }

    pub(super) fn text_row(&self, id: &'static str, label: Option<&str>, help_text: Option<&str>, cx: &mut Context<Self>) -> Div {
        let field = div()
            .flex()
            .flex_col()
            .children(label.map(|l| field_label(l.to_string())))
            .child(input_box(&self.input(id), false))
            .children(help_text.map(|t| help(t).pt(px(5.))));
        self.marked_field(id, label.is_some(), field, cx)
    }

    /// [`Self::text_row`] whose setting is empty by default: "Restore default"
    /// beside the field empties it, while it holds something.
    pub(super) fn text_row_restore(&self, id: &'static str, label: &str, help_text: &str, cx: &mut Context<Self>) -> Div {
        let filled = !self.input_text(id, cx).trim().is_empty();
        let input = div().flex().items_center().gap(px(8.)).child(div().flex_1().min_w_0().child(input_box(&self.input(id), false))).when(
            filled,
            |d| {
                d.child(action_button(
                    SharedString::from(format!("{id}-restore")),
                    ButtonKind::Glass,
                    tr!("Restore default"),
                    true,
                    cx.listener(move |this, _, window, cx| {
                        this.set_input(id, "", window, cx);
                        this.commit(id, cx);
                    }),
                ))
            },
        );
        let field = div().flex().flex_col().child(field_label(label.to_string())).child(input).child(help(help_text).pt(px(5.)));
        self.marked_field(id, true, field, cx)
    }

    /// `PathSelectionBox`: input + folder/clear icon. `deletable`: the icon
    /// clears a non-empty value.
    pub(super) fn path_row(
        &self,
        id: &'static str,
        label: Option<&str>,
        directory: bool,
        prompt: &'static str,
        deletable: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let input = self.input(id);
        let has = deletable && !input.read(cx).value().is_empty();
        let field = path_field(
            SharedString::from(format!("{id}-pick")),
            label,
            &input,
            has,
            false,
            cx.listener(move |this, _, window, cx| {
                if has {
                    this.set_input(id, "", window, cx);
                    this.commit(id, cx);
                } else {
                    choose_path(window, cx, directory, prompt, move |this: &mut Self, path, window, cx| {
                        this.set_input(id, &path, window, cx);
                        this.commit(id, cx);
                    });
                }
            }),
        );
        self.marked_field(id, label.is_some(), field, cx)
    }

    /// `SelectField`; `options` are `(label, selected)`.
    pub(super) fn select_row(
        &self,
        id: &'static str,
        label: Option<&str>,
        current: String,
        options: Vec<(SharedString, bool)>,
        disabled: bool,
        cx: &mut Context<Self>,
        on_pick: impl Fn(&mut Self, usize, &mut Window, &mut Context<Self>) + 'static,
    ) -> Div {
        let field = select_field(
            id,
            label,
            current,
            disabled,
            self.open_select == Some(id),
            options,
            cx,
            move |this: &mut Self, _, cx| {
                this.open_select = if this.open_select == Some(id) { None } else { Some(id) };
                cx.notify();
            },
            move |this: &mut Self, i, window, cx| {
                this.open_select = None;
                on_pick(this, i, window, cx);
                cx.notify();
            },
        );
        self.marked_field(id, label.is_some(), field, cx)
    }

    /// [`select_row`](Self::select_row) with groups and notes; long lists
    /// get a search box (focused, and emptied, when the menu opens).
    pub(super) fn select_menu_row(
        &self,
        id: &'static str,
        label: Option<&str>,
        current: String,
        options: Vec<SelectOption>,
        disabled: bool,
        cx: &mut Context<Self>,
        on_pick: impl Fn(&mut Self, usize, &mut Window, &mut Context<Self>) + 'static,
    ) -> Div {
        let searchable = options.len() > SEARCH_FROM;
        let filter = searchable.then(|| self.input("select.filter"));
        let field = select_menu_field(
            id,
            label,
            current,
            disabled,
            self.open_select == Some(id),
            options,
            filter.as_ref(),
            cx,
            move |this: &mut Self, window, cx| {
                let opening = this.open_select != Some(id);
                this.open_select = if opening { Some(id) } else { None };
                if opening && searchable {
                    this.set_input("select.filter", "", window, cx);
                    this.input("select.filter").update(cx, |s, cx| s.focus(window, cx));
                }
                cx.notify();
            },
            move |this: &mut Self, i, window, cx| {
                this.open_select = None;
                on_pick(this, i, window, cx);
                cx.notify();
            },
        );
        self.marked_field(id, label.is_some(), field, cx)
    }

    pub(super) fn outline_button(
        &self,
        id: impl Into<ElementId>,
        label: &str,
        enabled: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        action_button(id, ButtonKind::Glass, label.to_string(), enabled, cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
    }
}
