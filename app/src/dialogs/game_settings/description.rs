//! The description's editor: a text box under the buttons that format it
//! (`heronite_data::rich_text`).

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::rich_text::{self, Mark};
use heronite_i18n::{tr, trc};

use super::GameSettingsDialog;
use crate::icons::Icon;
use crate::theme;
use crate::ui::fields::{field_label, textarea_box};
use crate::ui::icon;

const ROWS: usize = 8;

fn look(mark: Mark) -> (&'static str, Icon, &'static str, Option<&'static str>) {
    match mark {
        Mark::Bold => ("gs-fmt-bold", Icon::FormatBold, tr!("Bold"), Some("Ctrl+B")),
        Mark::Italic => ("gs-fmt-italic", Icon::FormatItalic, tr!("Italic"), Some("Ctrl+I")),
        Mark::Underline => ("gs-fmt-underline", Icon::FormatUnderlined, trc!("text style", "Underline"), Some("Ctrl+U")),
        Mark::Strike => ("gs-fmt-strike", Icon::Strikethrough, tr!("Strikethrough"), None),
        Mark::Heading => ("gs-fmt-heading", Icon::Title, tr!("Heading"), None),
        Mark::List => ("gs-fmt-list", Icon::FormatListBulleted, tr!("List"), None),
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

impl GameSettingsDialog {
    pub(super) fn description_field(&self, cx: &mut Context<Self>) -> Div {
        let button = |mark: Mark| {
            let (id, glyph, name, keys) = look(mark);
            let tip = keys.map_or_else(|| name.to_owned(), |keys| format!("{name} ({keys})"));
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
                .on_click(cx.listener(move |this, _, window, cx| this.format_description(mark, window, cx)))
                .child(icon(glyph, px(17.), theme::text_muted()))
        };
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
                    .child(field_label(tr!("Description")).mb_0())
                    .child(div().flex().gap(px(2.)).children(Mark::ALL.map(button))),
            )
            .child(
                div()
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        if let Some(mark) = mark_of(&ev.keystroke) {
                            this.format_description(mark, window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(textarea_box(&self.details.description, ROWS)),
            )
    }

    /// Puts `mark` on the text selected in the description, or takes it off.
    fn format_description(&mut self, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        self.details.description.update(cx, |s, cx| {
            let (text, selected) = rich_text::toggle(&s.value(), s.selected_range(), mark);
            s.replace_all(text, window, cx);
            s.set_selected_range(selected, cx);
            s.focus(window, cx);
        });
        self.schedule_save(cx);
        cx.notify();
    }
}
