//! The recomps RecompLauncher and Quiver Launcher installed, to bring into the Collection.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::format_playtime_minutes;
use heronite_i18n::{tr, trn};
use heronite_recomp::import::{launcher_name, Found};
use heronite_recomp::Source;

use super::{RecompsPage, View};
use crate::icons::Icon;
use crate::pages::side_nav;
use crate::theme;
use crate::ui::controls::{button_sm, caption, card, card_box, icon_button_sm, toggle_row, ButtonKind};
use crate::ui::fields::meta_text;
use crate::ui::heading::empty_state;
use crate::ui::icon;

/// "RecompLauncher, Quiver Launcher": who installed `found`.
pub(super) fn launchers<'a>(found: impl Iterator<Item = &'a Found> + Clone) -> String {
    let has = |source: Source| found.clone().any(|f| f.launcher == source);
    Source::ALL.into_iter().filter(|s| has(*s)).map(launcher_name).collect::<Vec<_>>().join(", ")
}

impl RecompsPage {
    /// The found ones that are not switched off, by key.
    fn picked(&self, cx: &App) -> Vec<String> {
        self.svc.read(cx).found().iter().map(Found::key).filter(|k| !self.not_imported.contains(k)).collect()
    }

    pub(super) fn render_import_header(&self, cx: &mut Context<Self>) -> Div {
        let svc = self.svc.read(cx);
        let (n, busy) = (self.picked(cx).len(), svc.importing());
        let import = (!svc.found().is_empty()).then(|| {
            let label = if busy { tr!("Importing\u{2026}").to_string() } else { trn!(n, "Import {n} recomp", "Import {n} recomps") };
            let run = cx.listener(|this, _: &ClickEvent, _, cx| {
                let keys = this.picked(cx);
                this.svc.update(cx, |s, cx| s.import(&keys, cx));
            });
            icon_button_sm("recomps-import", ButtonKind::Primary, Icon::Download, label, n > 0 && !busy, run).into_any_element()
        });
        let lead = tr!("The ones you installed with another launcher. They stay in the folders they are in, with your saves and your copies of the games.");
        side_nav::header(Icon::FolderOpen, tr!("Import recomps"), [], lead, import)
    }

    pub(super) fn render_import(&self, cx: &mut Context<Self>) -> Div {
        let svc = self.svc.read(cx);
        if svc.catalog().is_none() {
            return self.render_reading();
        }
        let found = svc.found().to_vec();
        if found.is_empty() {
            let text = tr!("RecompLauncher and Quiver Launcher have no other recomps installed on this computer.");
            return empty_state(Icon::Check, tr!("Nothing to import"), text).mt(px(24.));
        }
        let lists = Source::ALL.into_iter().filter_map(|source| {
            let rows: Vec<AnyElement> = found.iter().filter(|f| f.launcher == source).map(|f| self.found_row(f, cx)).collect();
            (!rows.is_empty()).then(|| div().child(caption(launcher_name(source))).child(card(rows)))
        });
        let lists: Vec<Div> = lists.collect();
        let note = tr!("The other launcher can go on updating them, and Heronite follows. The first time you update one here, Heronite takes its folder over.");
        div().flex().flex_col().children(lists).child(div().mt(px(8.)).mx(px(6.)).child(meta_text(note)))
    }

    fn found_row(&self, found: &Found, cx: &mut Context<Self>) -> AnyElement {
        let key = found.key();
        let on = !self.not_imported.contains(&key);
        let played = Some(found.minutes()).filter(|m| *m > 0).map(|m| tr!("{time} played", time = format_playtime_minutes(m)));
        let folder = found.folder().display().to_string();
        let line = [Some(found.version().to_string()).filter(|v| !v.is_empty()), played, Some(folder)];
        let line = line.into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} ");
        toggle_row(SharedString::from(format!("recomps-found-{key}")), found.recomp.name.clone(), Some(&line), on)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.not_imported.remove(&key) {
                    this.not_imported.insert(key.clone());
                }
                cx.notify();
            }))
            .into_any_element()
    }

    /// Asks once about the recomps other launchers have.
    pub(super) fn render_offer(&self, cx: &mut Context<Self>) -> Option<Div> {
        let svc = self.svc.read(cx);
        let n = svc.offered().count();
        if n == 0 {
            return None;
        }
        let from: Vec<Found> = svc.offered().cloned().collect();
        let line =
            tr!("Installed with {launcher}. Bring them into your Collection, with their play time.", launcher = launchers(from.iter()));
        let text = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(220.))
            .gap(px(2.))
            .child(div().text_size(px(14.)).child(trn!(n, "{n} recomp to import", "{n} recomps to import")))
            .child(div().text_size(px(12.5)).text_color(theme::text_muted()).child(line));
        let later = button_sm("recomps-offer-later", ButtonKind::Ghost, tr!("Not now"))
            .on_click(cx.listener(|this, _, _, cx| this.svc.update(cx, |s, cx| s.leave_offered(cx))));
        let choose = button_sm("recomps-offer-choose", ButtonKind::Glass, tr!("Choose\u{2026}"))
            .on_click(cx.listener(|this, _, _, cx| this.go(View::Import, cx)));
        Some(
            card_box()
                .mt(px(10.))
                .py(px(12.))
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(12.))
                .child(icon(Icon::FolderOpen, px(20.), theme::accent()))
                .child(text)
                .child(div().flex().flex_none().gap(px(8.)).child(later).child(choose)),
        )
    }

    /// The options' line on them.
    pub(super) fn render_import_option(&self, cx: &mut Context<Self>) -> Div {
        let n = self.svc.read(cx).found().len();
        let line = match n {
            0 => tr!("None found on this computer").to_string(),
            _ => trn!(n, "{n} recomp to import", "{n} recomps to import"),
        };
        let open = icon_button_sm(
            "recomps-open-import",
            ButtonKind::Glass,
            Icon::FolderOpen,
            tr!("Import\u{2026}"),
            n > 0,
            cx.listener(|this, _, _, cx| this.go(View::Import, cx)),
        );
        let label = tr!("Recomps of RecompLauncher and Quiver Launcher");
        div().child(caption(tr!("Other launchers"))).child(card([crate::ui::controls::row(label, Some(&line), open).into_any_element()]))
    }
}
