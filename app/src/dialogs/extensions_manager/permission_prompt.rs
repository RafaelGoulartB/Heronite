//! The question an extension raises at run time for an optional permission
//! (`ctx.requestPermission`): who asks (the host's "Extension · <name>"
//! badge, which no script can draw), what it would allow and how risky that
//! is, and Allow / Not now. The extension's worker thread waits for the
//! answer; closing the dialog any other way is "not now".

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::library_host::PermissionRequest;
use heronite_ext::RiskLevel;
use heronite_i18n::tr;

use crate::dialogs::DialogEvent;
use crate::pages::settings::extensions::risk_pill;
use crate::services::extensions::Reply;
use crate::theme;
use crate::ui::controls::{button, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::{meta_text, paragraph};
use crate::ui::hui::host_badge;

pub struct PermissionPromptDialog {
    ext_name: String,
    req: PermissionRequest,
    reply: Reply<bool>,
    console_list: crate::console::list::ListNav,
}

impl EventEmitter<DialogEvent> for PermissionPromptDialog {}

impl PermissionPromptDialog {
    pub fn new(ext_name: String, req: PermissionRequest, reply: Reply<bool>) -> Self {
        Self { ext_name, req, reply, console_list: Default::default() }
    }

    fn answer(&mut self, allowed: bool, cx: &mut Context<Self>) {
        self.reply.send(allowed);
        cx.emit(DialogEvent::Close);
    }

    fn title(&self) -> String {
        tr!("{extension} asks for a permission", extension = self.ext_name.clone())
    }

    fn console_rows(&self) -> Vec<crate::console::list::Row> {
        use crate::console::list::Row;
        vec![Row::action("allow", tr!("Allow")), Row::action("deny", tr!("Not now"))]
    }
}

impl Render for PermissionPromptDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            let rows = self.console_rows();
            let message = format!("{}\n{}", tr!("It would like to:"), self.req.title);
            let title = self.title();
            return crate::console::list::simple_dialog(&mut self.console_list, "console-ext-permission", title, &message, None, &rows);
        }
        let high = self.req.risk == RiskLevel::High;
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().flex().child(host_badge(&self.ext_name)))
            .child(paragraph(tr!("It would like to:")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .p(px(12.))
                    .rounded(px(12.))
                    .bg(if high { Hsla { a: 0.08, ..theme::warning().into() } } else { theme::ink_a(0.04) })
                    .children(risk_pill(self.req.risk))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(14.))
                            .font_weight(theme::W_500)
                            .text_color(theme::text_primary())
                            .child(self.req.title.clone()),
                    ),
            )
            .child(meta_text(tr!("You can take this permission back in the extension's settings.")));
        let footer = div()
            .flex()
            .gap(px(10.))
            .child(
                button("ext-permission-deny", ButtonKind::Glass, tr!("Not now"))
                    .on_click(cx.listener(|this, _, _, cx| this.answer(false, cx))),
            )
            .child(
                button("ext-permission-allow", ButtonKind::Primary, tr!("Allow"))
                    .on_click(cx.listener(|this, _, _, cx| this.answer(true, cx))),
            );
        let entity = cx.entity().downgrade();
        dialog(
            DialogProps { id: "ext-permission".into(), title: self.title().into(), width: 520., height: None },
            body.into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                entity.update(cx, |this, cx| this.answer(false, cx)).ok();
            },
        )
        .into_any_element()
    }
}

impl crate::console::PadTarget for PermissionPromptDialog {
    fn on_pad(&mut self, pad: crate::console::Pad, _: &mut Window, cx: &mut Context<Self>) -> bool {
        use crate::console::list::Outcome;
        let rows = self.console_rows();
        match self.console_list.on_pad(pad, &rows) {
            Outcome::Activate(id) => self.answer(id.as_ref() == "allow", cx),
            Outcome::Ignored => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, _: &App) -> Vec<crate::console::Hint> {
        use crate::console::{hint, Btn};
        vec![hint(Btn::A, tr!("Select")), hint(Btn::B, tr!("Not now"))]
    }
}
