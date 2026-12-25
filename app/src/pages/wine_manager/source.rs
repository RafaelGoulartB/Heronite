use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_wine::{CheckMode, WineVersionInfo};

use super::render::{open_path, question, Place};
use super::WineManagerPage;
use crate::icons::Icon;
use crate::pages::{caption_button, empty_row, icon_action, side_nav, tag_pill};
use crate::theme;
use crate::ui::controls::{button_sm, card, card_box, icon_button_sm, ButtonKind};
use crate::ui::fields;
use crate::ui::icon;

/// Versions listed before "Show all", with the ones installed on top.
const FIRST: usize = 8;
/// With fewer versions there is nothing to search.
const SEARCH_FROM: usize = 6;

impl WineManagerPage {
    pub(super) fn render_source_header(&self, cx: &mut Context<Self>) -> Div {
        let source = &self.source;
        let checking = self.checking();
        let page = format!("https://github.com/{}", source.github());
        let github =
            icon_button_sm("wine-source-github", ButtonKind::Glass, Icon::OpenInNew, "GitHub", true, move |_, _, _| open_path(&page));
        let refresh = icon_button_sm(
            "wine-refresh",
            ButtonKind::Glass,
            Icon::Refresh,
            if checking { tr!("Checking\u{2026}") } else { tr!("Refresh") },
            !checking && !self.offline,
            cx.listener(|this, _, _, cx| {
                let active = this.source.clone();
                this.check(&active, CheckMode::Manual);
                cx.notify();
            }),
        );
        let remove = source.is_custom().then(|| {
            let kind = source.kind().to_owned();
            icon_action("wine-source-rm", Icon::DeleteOutline, true).tooltip(crate::ui::tooltip(tr!("Remove source"))).on_click(
                cx.listener(move |this, _, _, cx| {
                    let asked = this.add_source.confirm_remove.take().is_some();
                    this.add_source.confirm_remove = (!asked).then(|| kind.clone());
                    // The question is on top of the versions.
                    this.scroll_to_top(cx);
                    cx.notify();
                }),
            )
        });
        let tags = source.is_custom().then(|| tag_pill(tr!("Custom")).into_any_element());
        let actions = div().flex().items_center().gap(px(8.)).child(github).child(refresh).children(remove);
        side_nav::header(
            self.mark_of(source.kind()),
            source.kind().to_owned(),
            tags,
            source.explanation(),
            Some(actions.into_any_element()),
        )
    }

    /// The versions of the source on screen: the recommended one and the
    /// installed ones first, then the rest by date.
    pub(super) fn render_source(&self, cx: &mut Context<Self>) -> Div {
        let all = self.releases.iter().filter(|r| r.kind == self.source.kind() && r.downloadable()).count();
        let search = (all >= SEARCH_FROM || !self.query.is_empty()).then(|| div().w(px(240.)).child(fields::search_box(&self.search)));
        div()
            .flex()
            .flex_col()
            .children(self.render_remove_source(cx))
            .children(self.render_limited())
            .child(caption_button(tr!("Versions"), div().children(search)))
            .child(self.render_versions(cx))
    }

    fn render_versions(&self, cx: &mut Context<Self>) -> Div {
        let (first, rest) = self.versions();
        if first.is_empty() && rest.is_empty() {
            let text = if !self.loaded || self.checking() {
                tr!("Fetching releases...")
            } else if !self.query.is_empty() {
                tr!("No Wine versions match your search.")
            } else {
                tr!("No versions yet: refresh to look for them.")
            };
            return card([empty_row(text).into_any_element()]);
        }
        let total = first.len() + rest.len();
        let room = if self.show_all || !self.query.is_empty() { rest.len() } else { FIRST.saturating_sub(first.len()) };
        // One more row is not worth a "Show all".
        let folded = if rest.len() <= room + 1 { 0 } else { rest.len() - room };
        let shown = rest.len() - folded;
        let mut rows: Vec<AnyElement> =
            first.iter().chain(rest.iter().take(shown)).map(|r| self.render_build(r, Place::Source, cx)).collect();
        let foldable = self.query.is_empty() && self.show_all && total > FIRST + 1;
        if folded > 0 || foldable {
            let label = if folded > 0 { tr!("Show all {n}", n = total) } else { tr!("Show less").to_string() };
            rows.push(
                div()
                    .id("wine-show-all")
                    .flex()
                    .items_center()
                    .justify_center()
                    .min_h(px(44.))
                    .text_size(px(13.))
                    .text_color(theme::accent())
                    .cursor_pointer()
                    .hover(|s| s.text_color(theme::text_bright()))
                    .child(label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_all = !this.show_all;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        card(rows)
    }

    /// The versions of the source on screen that match the search: the ones
    /// that matter (recommended, installed, being installed), then the rest.
    fn versions(&self) -> (Vec<&WineVersionInfo>, Vec<&WineVersionInfo>) {
        let kind = self.source.kind();
        let recommended = self.recommended(kind).map(|r| r.version.as_str());
        let first = |r: &WineVersionInfo| recommended == Some(r.version.as_str()) || r.installed() || self.job(&r.version).is_some();
        let (mut first, rest): (Vec<_>, Vec<_>) = self
            .releases
            .iter()
            .filter(|r| r.kind == kind && r.downloadable())
            .filter(|r| self.query.is_empty() || r.version.to_lowercase().contains(&self.query))
            .partition(|r| first(r));
        first.sort_by_key(|r| recommended != Some(r.version.as_str()));
        (first, rest)
    }

    fn render_limited(&self) -> Option<Div> {
        let time = super::local_time(self.limited_until()?);
        Some(
            card_box()
                .mt(px(14.))
                .flex_row()
                .items_center()
                .gap(px(12.))
                .py(px(12.))
                .child(icon(Icon::Warning, px(18.), theme::warning()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .child(tr!("GitHub's limit for checking releases was reached. Try again after {time}.", time)),
                ),
        )
    }

    fn render_remove_source(&self, cx: &mut Context<Self>) -> Option<Div> {
        let kind = self.source.kind();
        if self.add_source.confirm_remove.as_deref() != Some(kind) {
            return None;
        }
        let target = kind.to_owned();
        Some(
            question(
                tr!("Remove {name}?", name = kind),
                tr!("Builds already installed stay on disk."),
                button_sm("wine-source-rm-no", ButtonKind::Glass, tr!("Keep it")).on_click(cx.listener(|this, _, _, cx| {
                    this.add_source.confirm_remove = None;
                    cx.notify();
                })),
                button_sm("wine-source-rm-yes", ButtonKind::Danger, tr!("Remove"))
                    .on_click(cx.listener(move |this, _, _, cx| this.remove_custom_source(target.clone(), cx))),
            )
            .mt(px(14.))
            .mb_0(),
        )
    }
}
