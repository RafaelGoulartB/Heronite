//! What the dialogs that browse and install packages (themes, metadata sources, extensions) draw alike.

use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::DialogEvent;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button, icon_action_button, ButtonKind};
use crate::ui::dialog::{dialog_scrolled, dialog_scrolled_with_back, DialogProps};
use crate::ui::fields::{field_label, input_box, meta_text, new_input, search_box};
use crate::ui::icon;

/// The search box of a gallery, and the field to add a list by its address (Enter adds it).
pub(super) fn inputs<T: 'static>(
    search: &str,
    window: &mut Window,
    cx: &mut Context<T>,
    add_list: fn(&mut T, &mut Window, &mut Context<T>),
) -> (Entity<InputState>, Entity<InputState>) {
    let query = new_input(window, cx, "", search);
    cx.subscribe_in(&query, window, |_, _, ev: &InputEvent, _, cx| {
        if matches!(ev, InputEvent::Change) {
            cx.notify();
        }
    })
    .detach();
    let list_input = new_input(window, cx, "", "https://");
    cx.subscribe_in(&list_input, window, move |this, _, ev: &InputEvent, window, cx| {
        if matches!(ev, InputEvent::PressEnter { .. }) {
            add_list(this, window, cx);
        }
    })
    .detach();
    (query, list_input)
}

/// A step over the dialog's main page; `back` adds a way back to it.
pub(super) fn step<T: EventEmitter<DialogEvent>>(
    props: DialogProps,
    scroll: &ScrollHandle,
    body: impl IntoElement,
    footer: Option<Div>,
    back: Option<fn(&mut T, &mut Context<T>) -> bool>,
    cx: &mut Context<T>,
) -> AnyElement {
    let (body, footer) = (body.into_any_element(), footer.map(|f| f.into_any_element()));
    let entity = cx.entity().downgrade();
    let closing = entity.clone();
    let on_close = move |_: &mut Window, cx: &mut App| {
        closing.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
    };
    let Some(back) = back else { return dialog_scrolled(props, scroll, body, footer, on_close) };
    let on_back = move |_: &mut Window, cx: &mut App| {
        entity
            .update(cx, |d, cx| {
                back(d, cx);
            })
            .ok();
    };
    dialog_scrolled_with_back(props, scroll, body, footer, on_back, on_close)
}

/// `update`: the pill that counts updates, in the accent colour.
pub(super) fn filter_pill(id: impl Into<ElementId>, label: String, on: bool, update: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(11.))
        .py(px(5.))
        .rounded_full()
        .text_size(px(12.5))
        .cursor_pointer()
        .when(on, |d| d.bg(theme::seg_active()).text_color(theme::text_bright()))
        .when(!on && update, |d| d.bg(theme::accent_alpha(0.12)).text_color(theme::readable(theme::accent())))
        .when(!on && !update, |d| d.text_color(theme::text_muted()).hover(|s| s.bg(theme::ink_a(0.06)).text_color(theme::text_primary())))
        .child(label)
}

/// The search box and the filters over a gallery.
pub(super) fn filter_bar(query: &Entity<InputState>, pills: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    let row = div().flex().flex_wrap().items_center().gap(px(4.)).children(pills);
    div().flex().items_center().gap(px(12.)).child(div().w(px(260.)).flex_none().child(search_box(query))).child(row)
}

pub(super) fn entry_card(id: String, picked: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .gap(px(14.))
        .rounded(px(14.))
        .border_1()
        .cursor_pointer()
        .when(picked, |d| d.bg(theme::accent_alpha(0.07)).border_color(theme::accent_alpha(0.45)))
        .when(!picked, |d| d.bg(theme::card_fill()).border_color(theme::card_border()).hover(|s| s.bg(theme::button_fill())))
}

/// A package's name over its `line` (author and version).
pub(super) fn package_title(name: &str, line: String) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(div().text_size(px(18.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).truncate().child(name.to_string()))
        .child(div().text_size(px(12.)).text_color(theme::text_dim()).truncate().child(line))
}

pub(super) fn author_line(author: &str, version: &str) -> String {
    tr!("{author} \u{b7} version {version}", author, version)
}

pub(super) fn homepage_link(id: &'static str, link: String) -> Stateful<Div> {
    let shown = link.clone();
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(4.))
        .text_size(px(12.5))
        .text_color(theme::readable(theme::accent()))
        .cursor_pointer()
        .hover(|s| s.opacity(0.8))
        .on_click(move |_, _, _| crate::ui::open_external(&link))
        .child(tr!("Homepage"))
        .child(icon(Icon::OpenInNew, px(13.), theme::readable(theme::accent())))
        .tooltip(crate::ui::tooltip(shown))
}

fn trust_icon(cautious: bool, size: f32) -> Div {
    let colour = if cautious { theme::readable(theme::warning()) } else { theme::text_muted().into() };
    div().pt(px(1.)).child(icon(if cautious { Icon::Warning } else { Icon::Check }, px(size), colour))
}

/// Where a listed package comes from, with a link to its code at the version listed.
pub(super) fn trust_line(origin: String, guarantee: String, cautious: bool, source: Option<Stateful<Div>>) -> Div {
    div().flex().items_start().gap(px(8.)).child(trust_icon(cautious, 14.)).child(
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .min_w_0()
            .child(div().text_size(px(12.5)).text_color(theme::text_primary()).child(origin))
            .child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_dim()).child(guarantee))
            .children(source.map(|s| s.mt(px(4.)))),
    )
}

/// [`trust_line`] of the package about to be installed.
pub(super) fn trust_box(origin: String, guarantee: String, cautious: bool) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(10.))
        .p(px(12.))
        .rounded(px(12.))
        .bg(if cautious { Hsla { a: 0.08, ..theme::warning().into() } } else { theme::ink_a(0.04) })
        .child(trust_icon(cautious, 16.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .child(div().text_size(px(13.)).text_color(theme::text_primary()).child(origin))
                .child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_muted()).child(guarantee)),
        )
}

/// The panel of the entry picked: `foot` stays in view however long `content` is.
pub(super) fn entry_panel(content: Stateful<Div>, foot: impl IntoIterator<Item = Div>) -> Div {
    let foot = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(12.))
        .px(px(18.))
        .py(px(14.))
        .border_t_1()
        .border_color(theme::ink_a(0.08))
        .children(foot);
    div()
        .flex()
        .flex_col()
        .rounded(px(theme::r_card()))
        .bg(theme::card_fill())
        .border_1()
        .border_color(theme::card_border())
        .overflow_hidden()
        .child(content)
        .child(foot)
}

#[derive(Clone, Copy)]
pub(super) enum FooterAction {
    Refresh,
    PickFile,
    Lists,
    Done,
}

/// The footer of a gallery; `line` says where its entries come from.
pub(super) fn gallery_footer<T: 'static>(
    id: &str,
    line: Option<String>,
    reading: bool,
    cx: &mut Context<T>,
    on: fn(&mut T, FooterAction, &mut Window, &mut Context<T>),
) -> Div {
    let act = |action: FooterAction| cx.listener(move |this, _: &ClickEvent, window, cx| on(this, action, window, cx));
    let ghost = |part: &str, ic: Icon, label: &'static str, action: FooterAction| {
        icon_action_button(format!("{id}-{part}"), ButtonKind::Ghost, ic, label, act(action))
    };
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .flex_wrap()
        .justify_end()
        .items_center()
        .gap(px(8.))
        .child(div().flex_1().min_w(px(90.)).truncate().text_size(px(12.)).text_color(theme::text_dim()).children(line))
        .child(ghost("refresh", Icon::Refresh, tr!("Refresh"), FooterAction::Refresh).when(reading, |b| b.opacity(0.45)))
        .child(ghost("file", Icon::FolderOpen, tr!("Install from a file\u{2026}"), FooterAction::PickFile))
        .child(ghost("lists", Icon::Link, tr!("Lists\u{2026}"), FooterAction::Lists))
        .child(button(format!("{id}-done"), ButtonKind::Glass, tr!("Done")).on_click(act(FooterAction::Done)))
}

pub(super) fn list_row(name: String, url: String, state: String, builtin: bool, remove: Option<Stateful<Div>>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .py(px(10.))
        .child(icon(if builtin { Icon::Check } else { Icon::Link }, px(16.), theme::text_muted()))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(div().text_size(px(14.)).text_color(theme::text_primary()).child(name))
                .child(div().text_size(px(12.)).text_color(theme::text_dim()).truncate().child(url))
                .child(div().text_size(px(12.)).text_color(theme::text_muted()).child(state)),
        )
        .children(remove)
}

pub(super) fn add_list_row(label: &'static str, input: &Entity<InputState>, busy: bool, add: Stateful<Div>) -> Div {
    div()
        .flex()
        .items_end()
        .gap(px(8.))
        .child(div().flex_1().min_w_0().flex().flex_col().child(field_label(label)).child(input_box(input, busy)))
        .child(add.mb(px(2.)))
}

pub(super) fn warning_note(text: &'static str) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .child(div().pt(px(1.)).child(icon(Icon::Warning, px(14.), theme::readable(theme::warning()))))
        .child(div().flex_1().min_w_0().child(meta_text(text)))
}

/// The gallery's place while "Lists…" is open. `parts`: the lists in use, the field to add one, and what to know.
pub(super) fn lists_page(id: &'static str, back: Stateful<Div>, parts: impl IntoIterator<Item = Div>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap(px(14.))
        .size_full()
        .overflow_y_scroll()
        .p(px(18.))
        .rounded(px(theme::r_card()))
        .bg(theme::card_fill())
        .border_1()
        .border_color(theme::card_border())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().text_size(px(16.)).text_color(theme::text_primary()).child(tr!("Lists in use")))
                .child(back),
        )
        .children(parts)
}
