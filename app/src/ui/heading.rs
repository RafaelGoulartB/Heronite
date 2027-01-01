//! What a page, a dialog or a drawer says of itself, and the names of the
//! groups in a list or a menu: the same on all of them.

use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{help_text, section_title};
use crate::ui::{glass, icon};

/// What an item is told by: its icon, or a few letters where items of a kind
/// have no logo of their own.
#[derive(Clone, Debug)]
pub enum Mark {
    Icon(Icon),
    Image(Arc<Image>),
    Letters(SharedString),
}

impl From<Icon> for Mark {
    fn from(ic: Icon) -> Self {
        Mark::Icon(ic)
    }
}

/// A consistent frame for logos of different shapes.
pub fn mark_box(mark: impl Into<Mark>, tint: impl Into<Hsla>) -> Div {
    let tile = div().flex().flex_none().items_center().justify_center().size(px(32.)).rounded(px(9.)).bg(theme::ink_a(0.06));
    match mark.into() {
        Mark::Icon(ic) => tile.child(icon(ic, px(18.), tint)),
        Mark::Image(image) => tile.child(img(ImageSource::Image(image)).size(px(24.)).object_fit(ObjectFit::Contain)),
        Mark::Letters(text) => {
            tile.font_family(theme::font_heading()).text_size(px(12.5)).font_weight(theme::W_BOLD).text_color(tint.into()).child(text)
        }
    }
}

/// The head of a page, a dialog or a drawer: its mark in the accent, its
/// title with `tags` after it, `lead` under them and `actions` on the right.
pub fn header(
    mark: impl Into<Mark>,
    title: impl Into<SharedString>,
    tags: impl IntoIterator<Item = AnyElement>,
    lead: impl Into<SharedString>,
    actions: Option<AnyElement>,
) -> Div {
    let lead = lead.into();
    let label = div()
        .flex()
        .items_center()
        .min_h(px(32.))
        .gap(px(10.))
        .child(match mark.into() {
            Mark::Icon(ic) => icon(ic, px(20.), theme::accent()).into_any_element(),
            mark => mark_box(mark, theme::accent()).into_any_element(),
        })
        .child(div().flex_1().min_w_0().flex().flex_wrap().items_center().gap(px(10.)).child(section_title(title)).children(tags));
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.))
                .child(label.flex_grow(1.).flex_basis(px(270.)).min_w_0())
                .children(actions),
        )
        .when(!lead.is_empty(), |d| d.child(help_text(lead)))
}

/// The name of a group in a list or a menu: small capitals, then a line to
/// the edge. What the caller adds (a count, an action) goes after the line.
pub fn group_label(text: impl Into<SharedString>) -> Div {
    let text: SharedString = text.into();
    div()
        .flex()
        .items_center()
        .gap(px(9.))
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(theme::W_BOLD)
        .text_color(theme::text_muted())
        .child(SharedString::from(text.to_uppercase()))
        .child(div().flex_1().h(px(1.)).bg(theme::row_separator()))
}

/// The panel under a pill of the header (a download, an update): what goes
/// on in a [`popover_title`], a [`help_text`] and its buttons.
pub fn popover_panel() -> Div {
    glass::glass_panel(theme::R_POPOVER).w(px(360.)).p(px(16.)).flex().flex_col().gap(px(8.))
}

/// The title of a [`popover_panel`].
pub fn popover_title(text: impl Into<SharedString>) -> Div {
    div()
        .font_family(theme::font_heading())
        .text_size(px(16.))
        .line_height(px(22.))
        .font_weight(theme::W_BOLD)
        .text_color(theme::text_primary())
        .child(text.into())
}

/// Nothing to show: an icon on an accent tile, what is missing (`title`, may
/// be empty) and what to do about it. A button goes under it (`.child(..)`).
pub fn empty_state(ic: Icon, title: impl Into<SharedString>, text: impl Into<SharedString>) -> Div {
    let (title, text): (SharedString, SharedString) = (title.into(), text.into());
    div()
        .flex()
        .flex_col()
        .w_full()
        .items_center()
        .gap(px(6.))
        .px(px(24.))
        .py(px(28.))
        .text_center()
        .child(div().flex().items_center().justify_center().size(px(52.)).mb(px(6.)).rounded_full().bg(theme::accent_tint()).child(icon(
            ic,
            px(24.),
            theme::accent(),
        )))
        .when(!title.is_empty(), |d| d.child(popover_title(title)))
        .when(!text.is_empty(), |d| d.child(help_text(text).max_w(px(440.))))
}
