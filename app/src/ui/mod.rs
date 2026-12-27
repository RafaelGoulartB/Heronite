pub mod achievements;
pub mod colour_picker;
pub mod controls;
pub mod dialog;
pub mod dlc;
pub mod dropdown;
pub mod fields;
pub mod find;
pub mod flip;
pub mod game_actions;
pub mod glass;
pub mod heading;
pub mod hidden_parts;
pub mod hui;
pub mod input_widget;
pub mod lsfg;
pub mod ludusavi;
pub mod release_notes;
pub mod replaced_pages;
mod scrollbar;
pub mod slider;
pub mod video;
mod window_area;
pub mod window_controls;

pub use scrollbar::{horizontal_scrollbar, scroll_of, scrollbar_draggable, with_scrollbar, NoDragView, SHEET_BAR_INSET};
pub use window_area::{content_bounds, content_size, init_window_chrome};
pub(crate) use window_area::{input_context_menu_open, InputContextMenuOverlay};

use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::icons::Icon;
use crate::theme;

/// Opens `target` (a web page, a `steam://` link) with the desktop's handler, without waiting.
pub fn open_external(target: &str) {
    if let Err(e) = heronite_platform::shell::open(target) {
        log::warn!("opening {target}: {e}");
    }
}

/// Where an add-on's code is, as a link: "Source code on github.com" over the repository (`owner/repo`), the whole address on hover; it opens in the browser.
pub fn source_link(id: impl Into<ElementId>, url: &str) -> Stateful<Div> {
    let target = url.to_owned();
    let ink = theme::readable(theme::accent());
    let (host, repo) = repo_name(url);
    div()
        .id(id)
        .flex()
        .flex_col()
        .min_w_0()
        .text_size(px(12.))
        .line_height(px(16.))
        .cursor_pointer()
        .hover(|s| s.opacity(0.8))
        .on_click(move |_, _, _| open_external(&target))
        .child(div().text_color(theme::text_dim()).child(heronite_i18n::tr!("Source code on {host}", host)))
        .child(div().flex().items_center().gap(px(4.)).min_w_0().child(div().min_w_0().truncate().text_color(ink).child(repo)).child(icon(
            Icon::OpenInNew,
            px(12.),
            ink,
        )))
        .tooltip(tooltip(url.to_owned()))
}

/// The host and the repository (`owner/repo`) of the address of a repository or of a page in it (GitLab's groups nest: everything before its `/-/`).
pub fn repo_name(url: &str) -> (String, String) {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let mut parts = rest.split('/').filter(|p| !p.is_empty());
    let host = parts.next().unwrap_or_default().trim_start_matches("www.").to_owned();
    let path: Vec<&str> = parts.collect();
    let keep = if host == "gitlab.com" { path.iter().position(|p| *p == "-").unwrap_or(path.len()) } else { path.len().min(2) };
    (host, path[..keep].join("/"))
}

/// Monochrome icon tinted with `color` (the desktop theme's own drawing of it when the theme being drawn brings one).
pub fn icon(icon: Icon, size: Pixels, color: impl Into<Hsla>) -> Svg {
    svg().path(theme::icon_path(icon)).size(size).flex_none().text_color(color.into())
}

/// Empty header tool button: 32×32, radius 10, no fill until hovered or `active` (ink .08).
pub fn tool_button_base(id: impl Into<ElementId>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(theme::TOOL_BTN)
        .rounded(px(theme::r_item()))
        .cursor_pointer()
        .when(active, |d| d.bg(theme::ink_a(0.08)))
        .hover(|s| s.bg(theme::ink_a(0.08)))
}

/// Header tool button: [`tool_button_base`] with an icon at .55 ink (bright while `active`).
pub fn tool_button(id: impl Into<ElementId>, ic: Icon, active: bool) -> Stateful<Div> {
    let color = if active { theme::text_bright() } else { theme::tool_icon() };
    tool_button_base(id, active).child(icon(ic, theme::TOOL_ICON, color))
}

/// Round translucent button used in the focus panel (tools 36px, footer 42px).
pub fn round_button(id: impl Into<ElementId>, ic: Icon, diameter: f32, bg_alpha: f32) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(diameter))
        .map(theme::control_corners)
        .cursor_pointer()
        .bg(theme::round_fill(bg_alpha))
        .hover(|s| s.bg(theme::round_fill_hover()))
        .child(icon(ic, px(diameter * 0.52), theme::round_icon()))
}

/// Pill chip (`.collectionFocus__chip`).
pub fn chip(text: impl Into<SharedString>) -> Div {
    div()
        .px(px(6.72))
        .py(px(1.92))
        .rounded(px(4.))
        .bg(theme::focus_chip_fill())
        .text_color(theme::text_bright())
        .text_size(px(12.))
        .line_height(px(16.2))
        .child(text.into())
}

/// Hover text for `.tooltip(..)` of a stateful element: a small glass box, 320px wide at most, shown after GPUI's hover delay.
pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

/// [`tooltip`] with a title over the text, for a label that needs a sentence or two to be understood.
pub fn tooltip_titled(
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let (title, text) = (title.into(), text.into());
    move |_, cx| cx.new(|_| TitledTip(title.clone(), text.clone())).into()
}

/// The box [`tooltip_titled`] shows, for a view that draws it itself.
pub fn titled_tip_box(title: SharedString, text: SharedString) -> Div {
    glass::glass_menu_surface(theme::R_ITEM)
        .flex()
        .flex_col()
        .gap(px(3.))
        .w(px(320.))
        .px(px(12.))
        .py(px(10.))
        .child(div().text_size(px(13.)).font_weight(theme::W_500).text_color(theme::text_primary()).child(title))
        .child(div().text_size(px(12.5)).line_height(px(17.)).text_color(theme::text_muted()).child(text))
}

struct TitledTip(SharedString, SharedString);

impl Render for TitledTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        titled_tip_box(self.0.clone(), self.1.clone())
    }
}

/// `path` with the home folder written `~` (not on Windows, where `~` means nothing).
pub fn tilde(path: &std::path::Path, home: &str) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if !cfg!(windows) && !home.is_empty() && home != "/" => {
            if rest.as_os_str().is_empty() {
                "~".to_string()
            } else {
                format!("~/{}", rest.to_string_lossy())
            }
        }
        _ => path.to_string_lossy().into_owned(),
    }
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        glass::glass_menu_surface(theme::R_ITEM)
            .max_w(px(320.))
            .px(px(10.))
            .py(px(7.))
            .text_size(px(12.5))
            .line_height(px(17.))
            .text_color(theme::text_primary())
            .child(self.0.clone())
    }
}

// Windows writes no `~`: the test has nothing to say there.
#[cfg(all(test, not(windows)))]
mod tests {
    use std::path::Path;

    use super::tilde;

    #[test]
    fn the_home_folder_is_written_tilde() {
        assert_eq!(tilde(Path::new("/home/u/Applications"), "/home/u"), "~/Applications");
        assert_eq!(tilde(Path::new("/home/u"), "/home/u"), "~");
        assert_eq!(tilde(Path::new("/home/user2/x"), "/home/u"), "/home/user2/x");
        assert_eq!(tilde(Path::new("/mnt/games"), ""), "/mnt/games");
        assert_eq!(tilde(Path::new("/mnt/games"), "/"), "/mnt/games");
    }
}
