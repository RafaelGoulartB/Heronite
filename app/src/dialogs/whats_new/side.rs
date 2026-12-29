use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_update::{ReleaseNotes, Version, REPO_PAGE};

use super::{Load, WhatsNewDialog, SHORT};
use crate::icons::Icon;
use crate::services::update;
use crate::theme;
use crate::ui::controls::{button_sm, ButtonKind};
use crate::ui::heading::group_label;
use crate::ui::{icon, tooltip, with_scrollbar};

const WIDE: f32 = 248.;
const NARROW: f32 = 216.;
/// Only the numbers, for a window with no room for more.
const RAIL: f32 = 74.;

thread_local! {
    static APP_ICON: Arc<Image> = Arc::new(Image::from_bytes(ImageFormat::Png, crate::system::app_icon::PNG.to_vec()));
}

fn is_rail(vw: f32) -> bool {
    vw < 760.
}

pub(super) fn width(vw: f32) -> f32 {
    match vw {
        w if is_rail(w) => RAIL,
        w if w < 1000. => NARROW,
        _ => WIDE,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    /// Not installed yet.
    Available,
    /// Came with the last update.
    New,
    Earlier,
    /// By major version, when nothing is known of the last update.
    Major(u64),
}

impl Group {
    fn of(version: &Version, current: &Version, from: Option<&Version>) -> Self {
        match from {
            _ if version > current => Group::Available,
            Some(from) if version > from => Group::New,
            Some(_) => Group::Earlier,
            None => Group::Major(version.major),
        }
    }

    fn label(self, from: Option<&Version>) -> String {
        match (self, from) {
            (Group::Available, _) => tr!("Newer versions").into(),
            (Group::New, Some(from)) => tr!("New since {version}", version = from),
            (Group::New | Group::Earlier, _) => tr!("Earlier").into(),
            (Group::Major(n), _) => tr!("Version {n}", n),
        }
    }
}

fn app_icon(size: f32) -> impl IntoElement {
    img(ImageSource::Image(APP_ICON.with(Arc::clone))).size(px(size)).flex_none()
}

impl WhatsNewDialog {
    /// Keeps the picked version in sight in the list.
    pub(super) fn reveal_selected(&self) {
        let Some(shown) = &self.shown else { return };
        let (mut index, mut last) = (0, None);
        for r in &self.history.releases {
            let group = self.group_of(r);
            if last != Some(group) {
                last = Some(group);
                index += 1;
            }
            if r.version == shown.notes.version {
                break;
            }
            index += 1;
        }
        self.list.scroll_to_item(index);
    }

    fn group_of(&self, r: &ReleaseNotes) -> Group {
        Version::parse(&r.version).map_or(Group::Earlier, |v| Group::of(&v, &self.current, self.from.as_ref()))
    }

    pub(super) fn side(&self, vw: f32, vh: f32, cx: &mut Context<Self>) -> Div {
        let rail = is_rail(vw);
        let mut items = Vec::new();
        let mut last = None;
        for r in &self.history.releases {
            let group = self.group_of(r);
            if last != Some(group) {
                items.push(match rail {
                    true => {
                        div().flex_none().h(px(1.)).my(px(6.)).when(last.is_some(), |d| d.bg(theme::row_separator())).into_any_element()
                    }
                    false => group_label(group.label(self.from.as_ref())).flex_none().px(px(10.)).pt(px(12.)).pb(px(6.)).into_any_element(),
                });
                last = Some(group);
            }
            items.push(self.version_row(r, matches!(group, Group::New | Group::Available), rail, cx));
        }
        let list = div()
            .id("whatsnew-versions")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.list)
            .px(px(if rail { 10. } else { 12. }))
            .pb(px(14.))
            .children(items)
            .children(self.list_state(rail, cx));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width(vw)))
            .h_full()
            .rounded_l(px(theme::r_sheet()))
            .bg(theme::recess_a(0.14))
            .border_r_1()
            .border_color(theme::row_separator())
            .child(self.head(rail, vh < SHORT, cx))
            .child(with_scrollbar(div().flex().flex_col().flex_1().min_h_0().child(list), "whatsnew-versions-bar", &self.list, 2., 8.))
    }

    /// The version running and the request for a star, always in sight.
    fn head(&self, rail: bool, short: bool, cx: &mut Context<Self>) -> Div {
        let base = div().flex().flex_none().flex_col().items_center().text_center().border_b_1().border_color(theme::row_separator());
        if rail {
            return base.gap(px(8.)).pt(px(16.)).pb(px(10.)).child(app_icon(32.)).child(self.star(true, cx));
        }
        let from = match &self.from {
            Some(from) => tr!("Updated from {version}", version = from),
            None => tr!("Installed version").into(),
        };
        base.px(px(18.))
            .pt(px(if short { 14. } else { 22. }))
            .pb(px(14.))
            .rounded_tl(px(theme::r_sheet()))
            .bg(linear_gradient(180., linear_color_stop(theme::accent_alpha(0.12), 0.), linear_color_stop(theme::accent_alpha(0.), 1.)))
            .when(!short, |d| d.child(app_icon(56.)).child(div().h(px(10.))))
            .child(
                div()
                    .font_family(theme::font_heading())
                    .text_size(px(18.))
                    .line_height(px(24.))
                    .font_weight(theme::W_BOLD)
                    .text_color(theme::text_primary())
                    .child(format!("Heronite {}", self.current)),
            )
            .child(div().text_size(px(13.)).line_height(px(18.)).text_color(theme::text_muted()).child(from))
            .child(div().w_full().mt(px(12.)).mb(px(8.)).child(self.star(false, cx)))
            .child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_muted()).child(if self.starred {
                tr!("Thank you!")
            } else {
                tr!("A star helps more people find it.")
            }))
    }

    fn star(&self, rail: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        // Whether the star was given, only GitHub knows.
        let label = if self.starred { tr!("Opened in your browser") } else { tr!("Star on GitHub") };
        div()
            .id("whatsnew-star")
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .min_h(px(theme::BUTTON_H))
            .px(px(10.))
            .py(px(4.))
            .map(theme::control_corners)
            .bg(theme::brand_gold())
            .text_size(px(13.))
            .line_height(px(17.))
            .font_weight(theme::W_BOLD)
            .text_color(theme::brand_gold_text())
            .cursor_pointer()
            .hover(|s| s.opacity(0.9))
            .child(icon(if self.starred { Icon::Check } else { Icon::Star }, px(16.), theme::brand_gold_text()))
            .map(|d| match rail {
                true => d.w(px(48.)).tooltip(tooltip(label)),
                false => d.w_full().child(div().min_w_0().child(label)),
            })
            .on_click(cx.listener(|this, _, _, cx| {
                update::open_page(REPO_PAGE);
                this.starred = true;
                cx.notify();
            }))
    }

    fn version_row(&self, r: &ReleaseNotes, new: bool, rail: bool, cx: &mut Context<Self>) -> AnyElement {
        let active = self.shown.as_ref().is_some_and(|s| s.notes.version == r.version);
        let ink = if active { theme::readable(theme::accent()) } else { theme::nav_text().into() };
        let date = heronite_data::text::format_timestamp(&r.published_at, heronite_data::text::DateLocale::current());
        let version = r.version.clone();
        let row = div()
            .id(SharedString::from(format!("whatsnew-{version}")))
            .relative()
            .flex()
            .flex_none()
            .rounded(px(10.))
            .cursor_pointer()
            .hover(|s| s.bg(theme::ink_a(0.05)))
            .text_size(px(14.))
            .line_height(px(19.))
            .text_color(ink)
            .when(active, |d| d.font_weight(theme::W_BOLD))
            .on_click(cx.listener({
                let version = version.clone();
                move |this, _, _, cx| this.select(&version, cx)
            }));
        if rail {
            return row
                .justify_center()
                .py(px(8.))
                .when(active, |d| d.bg(theme::accent_tint()))
                .child(version.clone())
                .tooltip(tooltip(format!("{version} \u{b7} {date}")))
                .into_any_element();
        }
        let size = if active { 12. } else { 8. };
        let dot = if active || new { theme::accent().into() } else { theme::ink_a(0.32) };
        row.flex_col()
            .pl(px(30.))
            .pr(px(10.))
            .py(px(6.))
            // The line all the dots are on.
            .child(div().absolute().left(px(12.)).top_0().bottom_0().w(px(2.)).bg(theme::ink_a(0.1)))
            .child(div().absolute().left(px(13. - size / 2.)).top(px(15.5 - size / 2.)).size(px(size)).rounded_full().bg(dot))
            .child(version)
            .when(!date.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(theme::text_muted())
                        .child(date),
                )
            })
            .into_any_element()
    }

    /// Under the list: the others are on their way, or could not come.
    fn list_state(&self, rail: bool, cx: &mut Context<Self>) -> Option<Div> {
        let base = div()
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .px(px(if rail { 0. } else { 10. }))
            .py(px(14.))
            .text_center()
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(theme::text_muted());
        // A list kept from another day serves as well; without any, the body says it.
        match self.load {
            Load::Failed if self.history.releases.len() == 1 => {}
            Load::Reading if self.history.releases.len() == 1 && !rail => return Some(base.child(tr!("Loading\u{2026}"))),
            _ => return None,
        }
        let retry = cx.listener(|this, _, _, cx| this.retry(cx));
        let text = tr!("Connect to the internet to see older versions.");
        Some(if rail {
            base.child(
                div()
                    .id("whatsnew-retry")
                    .p(px(8.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::ink_a(0.05)))
                    .child(icon(Icon::WifiOff, px(18.), theme::text_muted()))
                    .tooltip(tooltip(text))
                    .on_click(retry),
            )
        } else {
            base.child(icon(Icon::WifiOff, px(20.), theme::text_dim()))
                .child(text)
                .child(button_sm("whatsnew-retry", ButtonKind::Glass, tr!("Try again")).on_click(retry))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Group, Version};

    #[test]
    fn versions_are_grouped_by_the_last_update_else_by_their_first_number() {
        let v = |s| Version::parse(s).unwrap();
        let (current, from) = (v("2.5.0"), v("2.3.0"));
        let of = |s, from| Group::of(&v(s), &current, from);
        assert_eq!(of("2.6.0", Some(&from)), Group::Available);
        assert_eq!(of("2.5.0", Some(&from)), Group::New);
        assert_eq!(of("2.4.0", Some(&from)), Group::New);
        assert_eq!(of("2.3.0", Some(&from)), Group::Earlier);
        assert_eq!(of("2.5.0", None), Group::Major(2));
        assert_eq!(of("1.0.0", None), Group::Major(1));
    }
}
