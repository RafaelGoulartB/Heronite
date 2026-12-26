use gpui_kit::component::input::TextareaState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::rich_text::{self, Mark};
use heronite_i18n::{tr, trc};

use super::{field_label, textarea_box};
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

/// Its id, icon, name and shortcut.
fn look(mark: Mark) -> (&'static str, Icon, &'static str, Option<&'static str>) {
    match mark {
        Mark::Bold => ("fmt-bold", Icon::FormatBold, tr!("Bold"), Some("Ctrl+B")),
        Mark::Italic => ("fmt-italic", Icon::FormatItalic, tr!("Italic"), Some("Ctrl+I")),
        Mark::Underline => ("fmt-underline", Icon::FormatUnderlined, trc!("text style", "Underline"), Some("Ctrl+U")),
        Mark::Strike => ("fmt-strike", Icon::Strikethrough, tr!("Strikethrough"), None),
        Mark::Heading => ("fmt-heading", Icon::Title, tr!("Heading"), None),
        Mark::List => ("fmt-list", Icon::FormatListBulleted, tr!("List"), None),
    }
}

fn mark_of(key: &Keystroke) -> Option<Mark> {
    let m = &key.modifiers;
    if !m.secondary() || m.shift || m.alt {
        return None;
    }
    Some(match key.key.as_str() {
        "b" => Mark::Bold,
        "i" => Mark::Italic,
        "u" => Mark::Underline,
        _ => return None,
    })
}

/// Puts `mark` on the text selected in `state`, or takes it off.
fn format(state: &Entity<TextareaState>, mark: Mark, window: &mut Window, cx: &mut App) {
    state.update(cx, |s, cx| {
        let (text, selected) = rich_text::toggle(&s.value(), s.selected_range(), mark);
        s.replace_all(text, window, cx);
        s.set_selected_range(selected, cx);
        s.focus(window, cx);
    });
}

/// A text box of `rows` rows under the buttons that format what is selected
/// in it (`heronite_data::rich_text`). `on_format` runs after one did.
pub fn formatted_field(
    label: impl Into<SharedString>,
    state: &Entity<TextareaState>,
    rows: usize,
    on_format: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> Div {
    let button = |mark: Mark| {
        let (id, glyph, name, keys) = look(mark);
        let tip = keys.map_or_else(|| name.to_owned(), |keys| format!("{name} ({keys})"));
        let (state, on_format) = (state.clone(), on_format.clone());
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(28.))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|s| s.bg(theme::ink_a(0.1)))
            .tooltip(crate::ui::tooltip(tip))
            // The box keeps the keyboard and what is selected in it.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(move |_, window, cx| {
                format(&state, mark, window, cx);
                on_format(window, cx);
            })
            .child(icon(glyph, px(17.), theme::text_muted()))
    };
    let buttons = div().flex().gap(px(2.)).children(Mark::ALL.map(button));
    let keys = state.clone();
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_x(px(8.))
                .mb(px(4.))
                .child(field_label(label).mb_0())
                .child(buttons),
        )
        .child(
            div()
                .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                    if let Some(mark) = mark_of(&ev.keystroke) {
                        format(&keys, mark, window, cx);
                        on_format(window, cx);
                        cx.stop_propagation();
                    }
                })
                .child(textarea_box(state, rows)),
        )
}
