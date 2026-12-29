use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::EpicInstallDialog;
use crate::dialogs::install_form::{console, render};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{caption, card, card_box, checkbox};
use crate::ui::fields::meta_text;
use crate::ui::icon;

impl Render for EpicInstallDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return console::render(self, cx);
        }
        let mut body = div().flex().flex_col().gap(px(14.));

        if let Some((header, detail)) = self.third_party_notice() {
            let mut notice = div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(theme::W_BOLD)
                        .text_color(theme::text_primary())
                        .child(tr!("This game is managed by a third-party application")),
                )
                .child(div().text_size(px(14.)).text_color(theme::text_primary()).child(header));
            if !detail.is_empty() {
                notice = notice.child(meta_text(detail));
            }
            body = body.child(
                card_box()
                    .flex_row()
                    .gap(px(12.))
                    .p(px(14.))
                    .child(icon(
                        if self.third_party.as_ref().is_some_and(Result::is_ok) { Icon::Check } else { Icon::Warning },
                        px(20.),
                        theme::text_primary(),
                    ))
                    .child(notice.flex_1().min_w_0()),
            );
        } else if self.form.importing {
            body = body.child(render::import_card(self, cx));
        } else {
            body = body.child(render::install_card(self, Vec::new(), cx));

            if !self.sdl.is_empty() || !self.form.dlcs.is_empty() {
                body = body.child(caption(tr!("Components to install")));
            }
            if !self.sdl.is_empty() {
                let mut rows: Vec<AnyElement> = Vec::new();
                for (i, (sdl, on)) in self.sdl.iter().enumerate() {
                    let checked = sdl.required || *on;
                    let row = checkbox(SharedString::from(format!("epic-sdl-{i}")), checked, sdl.name.clone());
                    rows.push(
                        if sdl.required {
                            row.opacity(0.7).cursor_not_allowed()
                        } else {
                            row.on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(e) = this.sdl.get_mut(i) {
                                    e.1 = !e.1;
                                }
                                cx.notify();
                            }))
                        }
                        .into_any_element(),
                    );
                }
                body = body.child(card(rows));
            }
            body = body.children(render::dlc_list(self, cx));
        }
        render::install_dialog(self, body, cx)
    }
}
