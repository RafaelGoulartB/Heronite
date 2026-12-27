//! Live extension widgets above and below the desktop's main content.
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::manifest::WidgetTarget;
use heronite_ext::Manifest;
use heronite_i18n::tr;

use super::theme_layout::Contents;
use super::{CollectionView, ThemeShell};
use crate::icons::Icon;
use crate::theme;
use crate::ui::hui::widgets::{widget_view, WidgetShown};
use crate::ui::hui::{cached_manifests, contribution_slot, slots, Contribution};
use crate::ui::{icon, scroll_of, tooltip, with_scrollbar};

#[derive(Default)]
pub(super) struct DesktopRegions {
    pub toolbar: Option<AnyElement>,
    pub footer: Option<AnyElement>,
}

/// Limit the entire stack per edge, regardless of the number of extensions.
/// Leave at least 320 logical px for the header and page on short displays.
fn bar_limit(height: f32) -> Option<f32> {
    let limit = (height * 0.15).min((height - 320.) / 2.).min(144.).floor();
    (limit >= 32.).then_some(limit)
}

fn place_bar(auto: bool, contents: Option<&Contents>, id: &str) -> bool {
    auto || contents.is_some_and(|placed| placed.has(id))
}

impl CollectionView {
    pub(super) fn desktop_regions(&self, vh: f32, cx: &mut App) -> DesktopRegions {
        self.build_regions(vh, None, cx)
    }

    pub(super) fn theme_regions(&self, shell: &ThemeShell, vh: f32, cx: &mut App) -> DesktopRegions {
        self.build_regions(vh, Some(shell), cx)
    }

    fn build_regions(&self, vh: f32, shell: Option<&ThemeShell>, cx: &mut App) -> DesktopRegions {
        // The place to disable an extension stays free of extension controls.
        if self.page == crate::pages::Page::Settings {
            return DesktopRegions::default();
        }
        let Some(limit) = bar_limit(vh) else { return DesktopRegions::default() };
        let manifests = cached_manifests();
        if manifests.is_empty() {
            return DesktopRegions::default();
        }
        // Honor the pack's choice on other pages and during shell fallback too.
        let auto = match shell {
            Some(shell) => shell.drawn.theme.extensions.auto_place,
            None => theme::pack::active().is_none_or(|theme| theme.extensions.auto_place),
        };
        let mut region = |target, id| {
            if !place_bar(auto, shell.map(|s| &s.contents), id) {
                return None;
            }
            render_region(target, &manifests, limit, cx)
        };
        let toolbar = region(WidgetTarget::Toolbar, "ext.region.toolbar");
        let footer = region(WidgetTarget::Footer, "ext.region.footer");
        if toolbar.is_some() || footer.is_some() {
            crate::ui::hui::pictures::sync_library(self.lib.as_ref(), &self.art, cx);
        }
        DesktopRegions { toolbar, footer }
    }
}

impl DesktopRegions {
    /// A shell that names the toolbar places it itself, even after the header.
    pub(super) fn with_header(&mut self, header: Div, contents: &Contents) -> AnyElement {
        if !contents.has("ext.region.toolbar") {
            if let Some(toolbar) = self.toolbar.take() {
                return div().flex().flex_col().flex_none().w_full().child(header).child(toolbar).into_any_element();
            }
        }
        header.into_any_element()
    }

    /// Only unclaimed bars remain, e.g. the toolbar of a shell that lays
    /// out the header's individual pieces.
    pub(super) fn around_shell(self, body: AnyElement) -> AnyElement {
        if self.toolbar.is_none() && self.footer.is_none() {
            return body;
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .children(self.toolbar)
            .child(div().flex().flex_col().flex_1().min_h_0().child(body))
            .children(self.footer)
            .into_any_element()
    }
}

fn render_region(target: WidgetTarget, manifests: &[Arc<Manifest>], limit: f32, cx: &mut App) -> Option<AnyElement> {
    let mut items = Vec::new();
    let mut slot = "";
    for m in manifests {
        for w in m.contributes.widgets.iter().filter(|w| w.targets.contains(&target)) {
            let (place, id) = contribution_slot(Contribution::Widget(target), &m.id, &w.id);
            slot = place;
            items.push((id, (m, w)));
        }
    }
    if items.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    for (id, (m, widget)) in slots::filter_and_order(slot, items) {
        let Some(surface) = widget.surface.as_deref() else { continue };
        let WidgetShown::Live { body, actions } = widget_view(&m.id, &widget.id, surface, target, None, cx) else { continue };
        let owner = tr!("Extension · {name}", name = &m.name);
        let tip = match &widget.label {
            Some(label) if *label != m.name => format!("{owner} · {label}"),
            _ => owner,
        };
        // Center the attribution and actions on a single line. In a tall
        // scrollable widget, keep both beside its first line.
        let edge = || div().flex().items_center().flex_none().max_h(px(36.));
        let source = edge().id("source").child(icon(Icon::Extension, px(15.), theme::text_muted())).tooltip(tooltip(tip.clone()));
        let row = div()
            .id(SharedString::from(id))
            .role(Role::Group)
            .aria_label(tip)
            .flex()
            .items_stretch()
            .w_full()
            .min_w_0()
            .flex_none()
            .gap(px(8.))
            .px(px(12.))
            .py(px(5.))
            .child(source)
            .child(div().flex().flex_col().justify_center().flex_1().min_w_0().child(body))
            .when(!actions.is_empty(), |row| row.child(edge().gap(px(8.)).children(actions)));
        rows.push(row);
    }
    if rows.is_empty() {
        return None;
    }
    let toolbar = target == WidgetTarget::Toolbar;
    let scrollbar = if toolbar { "ext-toolbar-scroll" } else { "ext-footer-scroll" };
    let scroll = scroll_of(slot, cx);
    let list = div()
        .id(slot)
        .role(if toolbar { Role::Toolbar } else { Role::Footer })
        .aria_label(if toolbar { tr!("Desktop toolbar") } else { tr!("Desktop footer") })
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .max_h(px(limit - 1.)) // one more pixel for the separator
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .children(rows);
    let area = div()
        .w_full()
        .min_w_0()
        .flex_none()
        .bg(theme::glass_fill())
        .border_color(theme::row_separator())
        .when(toolbar, |d| d.border_b_1())
        .when(!toolbar, |d| d.border_t_1())
        .child(list);
    Some(with_scrollbar(area, scrollbar, &scroll, 3., 3.).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::{bar_limit, place_bar, Contents};

    #[test]
    fn explicit_only_placement_never_adds_a_bar_to_a_page_without_the_slot() {
        let toolbar = "ext.region.toolbar";
        let shell = Contents { widgets: vec![toolbar.into()], images: vec![] };
        assert!(!place_bar(false, None, toolbar));
        assert!(place_bar(true, None, toolbar));
        assert!(place_bar(false, Some(&shell), toolbar));
        assert!(!place_bar(false, Some(&shell), "ext.region.footer"));
    }

    #[test]
    fn both_desktop_bars_leave_room_for_the_page_and_header() {
        assert_eq!(bar_limit(320.), None);
        assert_eq!(bar_limit(383.), None);
        assert_eq!(bar_limit(384.), Some(32.));
        assert_eq!(bar_limit(800.), Some(120.));
        assert_eq!(bar_limit(2160.), Some(144.));
        for h in 384..2200 {
            let h = h as f32;
            assert!(h - 2. * bar_limit(h).unwrap() >= 320.);
        }
    }
}
