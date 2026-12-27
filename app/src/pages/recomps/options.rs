//! Where recomps are installed, and the catalogues they come from.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_recomp::Source;

use super::RecompsPage;
use crate::icons::Icon;
use crate::pages::side_nav;
use crate::theme;
use crate::ui::controls::{caption, card, icon_button_sm, row_lead, ButtonKind};
use crate::ui::fields::meta_text;
use crate::ui::{icon, open_external};

fn site(source: Source) -> &'static str {
    match source {
        Source::RecompLauncher => "https://recomplauncher.com",
        Source::Quiver => "https://quiverlauncher.com",
    }
}

impl RecompsPage {
    pub(super) fn render_options_header(&self, _cx: &mut Context<Self>) -> Div {
        side_nav::header(Icon::Tune, tr!("Options"), [], tr!("Where recomps are installed, and where Heronite finds them."), None)
    }

    pub(super) fn render_options(&self, cx: &mut Context<Self>) -> Div {
        let svc = self.svc.read(cx);
        let rows = Source::ALL.map(|source| {
            let count = svc.catalog().map_or(0, |c| c.recomps.iter().filter(|r| r.refs.iter().any(|x| x.source == source)).count());
            let problem = svc.problems().iter().find(|(s, _)| *s == source).map(|(_, why)| why.clone());
            let line = problem.clone().unwrap_or_else(|| trn!(count, "{n} recomp", "{n} recomps"));
            let (ic, color) = match problem {
                Some(_) => (Icon::Warning, theme::danger_text()),
                None => (Icon::Check, theme::success()),
            };
            let open = icon_button_sm(
                SharedString::from(format!("recomps-site-{}", source.name())),
                ButtonKind::Glass,
                Icon::OpenInNew,
                tr!("Open website"),
                true,
                move |_, _, _| open_external(site(source)),
            );
            row_lead(icon(ic, px(18.), color), source.name(), Some(&line), open).into_any_element()
        });
        let note = tr!("Heronite reads both when you open this page, and every few hours while a recomp is installed, to find new versions. The catalogues are not told which ones you have.");
        div()
            .flex()
            .flex_col()
            .child(self.folder.clone())
            .child(caption(tr!("Catalogues")))
            .child(card(rows))
            .child(div().mt(px(8.)).mx(px(6.)).child(meta_text(note)))
            .child(self.render_import_option(cx))
    }
}
