//! The desktop page: the list on the left, and what is common to its views.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_recomp::{console_name, Installed};

use super::{RecompsPage, View};
use crate::icons::Icon;
use crate::pages::side_nav::{self, Dot, Mark};
use crate::pages::{Page, PageEvent};
use crate::services::recomps::{Job, JobState};
use crate::theme;
use crate::ui::controls::{card_box, icon_button_sm, ButtonKind};
use crate::ui::icon;

pub(super) const LIST_SCROLL: &str = "page-recomps";
pub(super) const DETAIL_SCROLL: &str = "page-recomp";

/// What a running download does now ("Downloading · 43%").
pub(super) fn activity(job: &Job) -> String {
    use heronite_recomp::Progress as P;
    let JobState::Running { progress, .. } = &job.state else { return String::new() };
    match progress {
        Some(P::Downloading { .. }) => match job.fraction() {
            Some(f) => tr!("Downloading \u{b7} {percent}%", percent = (f * 100.).round() as u32),
            None => tr!("Downloading\u{2026}").into(),
        },
        Some(P::Unpacking) => tr!("Unpacking\u{2026}").into(),
        Some(P::Registering) => tr!("Adding it to your library\u{2026}").into(),
        _ => tr!("Starting\u{2026}").into(),
    }
}

/// Two letters that tell a recomp apart in the list.
fn letters(name: &str) -> SharedString {
    let words = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    let two: String = words.take(2).filter_map(|w| w.chars().next()).collect();
    two.to_uppercase().into()
}

impl RecompsPage {
    pub(super) fn render_desktop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let nav = self.render_nav(window, cx);
        let recomp = match &self.view {
            View::Recomp(key) => {
                let found = self.find(key, cx);
                // Gone from the catalogues, or a key of an earlier list.
                if found.is_none() && self.svc.read(cx).catalog().is_some() && self.gone(key, cx).is_none() {
                    self.view = View::Browse;
                }
                found
            }
            _ => None,
        };
        let (scroll, header, body) = match (&self.view, recomp) {
            (View::Recomp(_), Some(r)) => (DETAIL_SCROLL, self.render_recomp_header(&r, cx), self.render_recomp(&r, window, cx)),
            (View::Recomp(key), None) => match self.gone(key, cx) {
                Some(i) => (DETAIL_SCROLL, self.render_gone_header(&i, cx), self.render_gone(&i, cx)),
                None => (DETAIL_SCROLL, self.render_browse_header(cx), self.render_reading()),
            },
            (View::Options, _) => (DETAIL_SCROLL, self.render_options_header(cx), self.render_options(cx)),
            (View::Import, _) => (DETAIL_SCROLL, self.render_import_header(cx), self.render_import(cx)),
            (View::Browse, _) => (LIST_SCROLL, self.render_browse_header(cx), self.render_browse(window, cx)),
        };
        side_nav::sheet(scroll, Some(nav), header, window, cx, body)
    }

    /// The installed recomp `key` names, for one the catalogues no longer have.
    fn gone(&self, key: &str, cx: &App) -> Option<Installed> {
        self.svc.read(cx).installed().iter().find(|i| i.from.key() == key).cloned()
    }

    /// The catalogues are being read, for the first time or again.
    pub(super) fn render_reading(&self) -> Div {
        crate::ui::heading::empty_state(
            Icon::DeveloperBoard,
            tr!("Reading the catalogues\u{2026}"),
            tr!("The first time takes a few seconds."),
        )
        .mt(px(24.))
    }

    fn render_nav(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let rail = side_nav::compact(window);
        let svc = self.svc.read(cx);
        let count = svc.catalog().map(|c| c.recomps.len());
        let line = count.map_or_else(|| tr!("From the community catalogues").to_string(), |n| trn!(n, "{n} recomp", "{n} recomps"));
        let installed = svc.installed().to_vec();
        let state = |i: &Installed| {
            let recomp = svc.catalog().and_then(|c| c.find(&i.from));
            let job = recomp.and_then(|r| svc.job_of(r)).filter(|j| j.running());
            match job {
                Some(job) => (Dot::Busy, activity(job)),
                None if i.broken => (Dot::Broken, tr!("Files not found").to_string()),
                None if svc.update_of(&i.app_name).is_some() => (Dot::Attention, tr!("Update available").to_string()),
                None => (Dot::On, recomp.map_or_else(|| i.version.clone(), |r| console_name(&r.console).to_string())),
            }
        };
        let rows: Vec<(Installed, Dot, String)> = installed
            .into_iter()
            .map(|i| {
                let (dot, line) = state(&i);
                (i, dot, line)
            })
            .collect();
        // One that is not installed was opened from there.
        let browsing = match &self.view {
            View::Browse => true,
            View::Recomp(key) => self.gone(key, cx).is_none() && self.find(key, cx).is_none_or(|r| svc.installed_of(&r).is_none()),
            View::Options | View::Import => false,
        };
        let mut selected = browsing.then_some(0);
        let mut items = vec![side_nav::item(rail, "recomps-browse", Icon::TravelExplore, tr!("Browse"), line, None, browsing)
            .on_click(cx.listener(|this, _, _, cx| this.go(View::Browse, cx)))
            .into_any_element()];
        if !rail && !rows.is_empty() {
            items.push(side_nav::group(tr!("Installed"), Some(rows.len())).into_any_element());
        }
        for (i, dot, line) in rows {
            let key = i.from.key();
            let active = match &self.view {
                View::Recomp(k) => *k == key || self.find(k, cx).is_some_and(|r| r.is(&i.from)),
                _ => false,
            };
            if active {
                selected = Some(items.len());
            }
            items.push(
                side_nav::item(
                    rail,
                    SharedString::from(format!("recomps-nav-{}", i.app_name)),
                    Mark::Letters(letters(&i.name)),
                    i.name.clone(),
                    line,
                    dot,
                    active,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.go(View::Recomp(key.clone()), cx)))
                .into_any_element(),
            );
        }
        let options = matches!(self.view, View::Options | View::Import);
        if options {
            selected = Some(items.len());
        }
        let problem = (!self.svc.read(cx).problems().is_empty()).then_some(Dot::Attention);
        items.push(
            div()
                .flex_none()
                .mt(px(4.))
                .child(
                    side_nav::item(
                        rail,
                        "recomps-options",
                        Icon::Tune,
                        tr!("Options"),
                        tr!("Install folder and catalogues"),
                        problem,
                        options,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.go(View::Options, cx))),
                )
                .into_any_element(),
        );
        let emulators =
            side_nav::link(rail, "recomps-emulators", Page::Emulators.icon(), Page::Emulators.title(), tr!("Emulators and ROM folders"))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PageEvent::Navigate(Page::Emulators))));
        let heading = side_nav::heading(Page::Recomps.icon(), Page::Recomps.title(), None);
        side_nav::nav("recomps-nav", heading, items, selected, Some(emulators.into_any_element()), window, cx)
    }

    /// The new versions there are, and the button that installs them all.
    pub(super) fn render_updates(&self, cx: &mut Context<Self>) -> Option<Div> {
        let svc = self.svc.read(cx);
        let n = svc.update_count();
        if n == 0 {
            return None;
        }
        let names: Vec<&str> = svc.installed().iter().filter(|i| svc.update_of(&i.app_name).is_some()).map(|i| i.name.as_str()).collect();
        let busy = svc.running().any(|j| j.updates);
        let text = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .py(px(12.))
            .child(div().text_size(px(14.)).child(trn!(n, "{n} update available", "{n} updates available")))
            .child(div().text_size(px(12.5)).truncate().text_color(theme::text_muted()).child(names.join(", ")));
        let update = icon_button_sm(
            "recomps-update-all",
            ButtonKind::Primary,
            Icon::Download,
            if n == 1 { tr!("Update") } else { tr!("Update all") },
            !busy,
            cx.listener(|this, _, _, cx| this.update_all(cx)),
        );
        Some(
            card_box()
                .mt(px(10.))
                .flex_row()
                .items_center()
                .gap(px(12.))
                .child(icon(Icon::Update, px(20.), theme::accent()))
                .child(text)
                .child(update),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::letters;

    #[test]
    fn a_recomp_is_told_apart_by_two_letters() {
        assert_eq!(letters("Ship of Harkinian"), "SO");
        assert_eq!(letters("\u{27}Splosion Man"), "SM");
        assert_eq!(letters("reblue"), "R");
    }
}
