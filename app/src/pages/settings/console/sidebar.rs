use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::{entries, Entry, SettingsPage, GROUPS};
use crate::console::kit::{self, u};
use crate::console::motion::Goal;
use crate::console::nav_column;
use crate::icons::Icon;
use crate::theme;

thread_local! {
    static ICON_IMAGE: Arc<Image> = Arc::new(Image::from_bytes(ImageFormat::Png, crate::system::app_icon::PNG.to_vec()));
}

/// The icon and name of a stop.
fn look(e: Entry) -> (Icon, SharedString) {
    match e {
        Entry::Search => (Icon::FaSearch, tr!("Search").into()),
        Entry::Sec(s) => (s.icon(), s.label().into()),
    }
}

/// The app's icon, name and version.
fn header() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(u(14.))
        .pl(u(10.))
        .pb(u(18.))
        .child(
            div()
                .flex_none()
                .size(u(42.))
                .rounded(u(10.))
                .overflow_hidden()
                .child(img(ICON_IMAGE.with(Arc::clone)).size_full().object_fit(ObjectFit::Contain)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .font_family(kit::heading_font())
                        .font_weight(theme::W_BOLD)
                        .text_size(u(22.))
                        .line_height(u(26.))
                        .text_color(theme::text_primary())
                        .child("Heronite"),
                )
                .child(
                    div()
                        .text_size(u(13.))
                        .text_color(theme::text_muted())
                        .truncate()
                        .child(tr!("Version {version}", version = env!("CARGO_PKG_VERSION"))),
                ),
        )
}

/// A group heading (not a stop).
fn heading(text: &str) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(u(10.))
        .px(u(16.))
        .pt(u(14.))
        .pb(u(4.))
        .child(kit::kicker(text))
        .child(div().flex_1().h(u(1.)).bg(kit::ink(0.12)))
}

pub(super) fn render(p: &mut SettingsPage) -> Div {
    let all = entries();
    let nav = p.console.nav.min(all.len() - 1);
    let focus = nav_column::Focus { at: nav, content: p.console.content, layer_open: p.console.layer.is_open() };
    let mut list =
        div().id("console-settings-side").flex().flex_col().gap(u(2.)).pb(u(20.)).overflow_y_scroll().track_scroll(p.console.side.handle());
    // The index of each stop among the list's children (the headings are
    // children too), for the scroll.
    let mut child = 0;
    let mut focus_child = 0;
    let mut group = None;
    for (i, (e, g)) in all.iter().enumerate() {
        if *g != group {
            if let Some(g) = g {
                list = list.child(heading(heronite_i18n::tr(GROUPS[*g].0)));
                child += 1;
            }
            group = *g;
        }
        if i == nav {
            focus_child = child;
        }
        let (ic, label) = look(*e);
        list = list.child(nav_column::stop(format!("settings-stop-{i}"), ic, label, 0, i, focus));
        child += 1;
    }
    if std::mem::take(&mut p.console.side_reveal) {
        p.console.side.go(Goal::Reveal { ix: focus_child, margin: 48. });
    }
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(u(nav_column::WIDTH))
        .h_full()
        .child(header())
        .child(div().flex().flex_col().flex_1().min_h_0().child(list.child(p.console.side.driver())))
}
