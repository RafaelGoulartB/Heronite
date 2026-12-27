use std::f32::consts::PI;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::header::Menu;
use super::view_options::MENU_W;
use super::{CollectionMode, CollectionView};
use crate::console::motion::mix;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;
use heronite_i18n::tr;

const SLIDE: SpringConfig = SpringConfig::new(520., 40., 1.);
/// Critically damped turn of the chevron (about 150ms).
const TURN: SpringConfig = SpringConfig::new(900., 60., 1.);

const TRACK_PAD: f32 = 3.;
const SEG_GAP: f32 = 2.;
const SEG_H: f32 = 26.;
const SEG_PAD: f32 = 11.;
const NAME_PAD: f32 = 8.;
const ICON: f32 = 15.;
const ICON_GAP: f32 = 6.;
const LABEL: f32 = 12.5;
pub(super) const CARET: f32 = 12.;
pub(super) const CARET_SLOT: f32 = 16.;
pub(super) const CARET_EXTRA: f32 = CARET_SLOT - SEG_PAD + 8.;

const MODES: [CollectionMode; 3] = [CollectionMode::Focus, CollectionMode::Grid, CollectionMode::List];

pub(super) fn mode_label(mode: CollectionMode) -> (Icon, &'static str) {
    match mode {
        CollectionMode::Focus => (Icon::ViewSidebar, tr!("Focus")),
        CollectionMode::Grid => (Icon::GridView, tr!("Grid")),
        CollectionMode::List => (Icon::ViewList, tr!("List")),
    }
}

fn index(mode: CollectionMode) -> usize {
    MODES.iter().position(|m| *m == mode).unwrap()
}

struct Mode {
    kind: CollectionMode,
    ic: Icon,
    label: &'static str,
    base: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Contents {
    IconAndName,
    Name,
    Icon,
}

impl Mode {
    fn new(kind: CollectionMode, window: &Window) -> Self {
        let (ic, label) = mode_label(kind);
        let base = SEG_PAD + ICON + ICON_GAP + text_width(label, LABEL, window) + SEG_PAD;
        Self { kind, ic, label, base }
    }

    /// Preserve all three names as long as possible. Older theme slots
    /// may only have room for the icons.
    fn fit(modes: &mut [Self; 3], slot: f32) -> Contents {
        let room = slot - CARET_EXTRA - 2. * TRACK_PAD - (MODES.len() - 1) as f32 * SEG_GAP;
        let full = modes.iter().map(|m| m.base).sum::<f32>();
        if full <= room {
            return Contents::IconAndName;
        }
        let saved = ICON + ICON_GAP + 2. * (SEG_PAD - NAME_PAD);
        if full - MODES.len() as f32 * saved <= room {
            for mode in modes {
                mode.base -= saved;
            }
            return Contents::Name;
        }
        for mode in modes {
            mode.base = (room / MODES.len() as f32).clamp(24., 2. * SEG_PAD + ICON);
        }
        Contents::Icon
    }
}

/// Each position along the spring shares one chevron's worth of space
/// between adjacent segments, so the rest of the header stays still.
struct Track {
    weights: [f32; 3],
    widths: [f32; 3],
    left: f32,
    width: f32,
}

impl Track {
    fn at(bases: [f32; 3], position: f32) -> Self {
        let position = position.clamp(0., (MODES.len() - 1) as f32);
        let weights = std::array::from_fn(|i| (1. - (position - i as f32).abs()).max(0.));
        let widths = std::array::from_fn(|i| bases[i] + CARET_EXTRA * weights[i]);
        let (mut left, mut width) = (0., 0.);
        let mut x = TRACK_PAD;
        for (w, a) in widths.into_iter().zip(weights) {
            left += x * a;
            width += w * a;
            x += w + SEG_GAP;
        }
        Self { weights, widths, left, width }
    }
}

/// How wide `text` is at `size`, in the body's font.
pub(super) fn text_width(text: &'static str, size: f32, window: &Window) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: font(theme::font_body()),
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(SharedString::new_static(text), px(size), &[run], None);
    f32::from(line.width).ceil() + 1.
}

impl CollectionView {
    pub(super) fn view_mode_controls(&mut self, slot: Option<f32>, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let active = self.ui.mode;
        let open = self.open_menu == Some(Menu::Display);
        let mut modes = MODES.map(|kind| Mode::new(kind, window));
        let contents = Mode::fit(&mut modes, slot.unwrap_or_else(|| self.mode_switch_room(window)));
        let at = index(active);
        let menu = open.then(|| {
            let area = crate::ui::content_size(window);
            let max_h = (f32::from(area.height) - SEG_H - 2. * TRACK_PAD - 24.).max(160.);
            let w = MENU_W.min(f32::from(area.width) - 16.).max(280.);
            let panel = self.view_options_panel(w, max_h, window, cx);
            let menu = drop_in("view-options-in", div().relative().child(panel));
            // Align with the right edge of the active segment. Near a window
            // edge, move the panel inward instead of shrinking its controls.
            let right = modes[at + 1..].iter().fold(TRACK_PAD, |x, m| x + m.base + SEG_GAP);
            let panel = anchored().anchor(Anchor::TopRight).snap_to_window_with_margin(px(8.)).child(div().occlude().child(menu));
            deferred(div().absolute().top(px(SEG_H + 2. * TRACK_PAD + 6.)).right(px(right)).child(panel)).with_priority(10)
        });

        let clicks = MODES.map(|m| cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_view_mode(m, cx)));
        let track = div()
            .id("view-mode")
            .relative()
            .flex()
            .items_center()
            .gap(px(SEG_GAP))
            .p(px(TRACK_PAD))
            .map(theme::control_corners)
            .bg(theme::ink_a(0.06))
            .capture_any_mouse_down(cx.listener(move |this, _, _, _| this.grid.menu_press = open));
        let bases = modes.each_ref().map(|m| m.base);
        let build = move |track: Stateful<Div>, position: f32| {
            let layout = Track::at(bases, position);
            let pill = div()
                .absolute()
                .top(px(TRACK_PAD))
                .left(px(layout.left))
                .w(px(layout.width))
                .h(px(SEG_H))
                .map(theme::control_corners)
                .bg(theme::solid_pill());
            let mut track = track.child(pill);
            for (i, (mode, click)) in modes.iter().zip(clicks).enumerate() {
                let segment = mode_segment(mode, layout.weights[i], layout.widths[i], contents, active == mode.kind, open).on_click(click);
                track = track.child(segment);
            }
            track
        };
        let switch = if theme::animations() {
            track.with_spring("view-mode-slide", SpringAnimation::new(SLIDE).to(at as f32).with_epsilon(0.002), build).into_any_element()
        } else {
            build(track, at as f32).into_any_element()
        };
        div().relative().flex_none().when(slot.is_none(), |d| d.mr(px(6.)).child(self.mode_switch_watch(cx))).child(switch).children(menu)
    }

    fn pick_view_mode(&mut self, mode: CollectionMode, cx: &mut Context<Self>) {
        self.menu_open = None;
        let open = self.open_menu == Some(Menu::Display);
        if self.ui.mode == mode {
            self.open_menu = (!open).then_some(Menu::Display);
            cx.notify();
            return;
        }
        // An open panel stays anchored to the new view with its own options.
        if !open {
            self.open_menu = None;
        }
        self.set_mode(mode, cx);
    }
}

/// A menu's chevron: down, and turned up while the menu is `open`.
pub(super) fn turning_caret(id: &'static str, open: bool, fg: Hsla) -> AnyElement {
    let caret = icon(Icon::ExpandMore, px(CARET), fg);
    if !theme::animations() {
        return caret.with_transformation(Transformation::rotate(radians(if open { PI } else { 0. }))).into_any_element();
    }
    caret
        .with_spring(id, SpringAnimation::new(TURN).to(open).with_epsilon(0.002), |svg, phase| {
            svg.with_transformation(Transformation::rotate(radians(PI * phase.0)))
        })
        .into_any_element()
}

/// A menu's `panel`, fading in as it drops 6px into place.
pub(super) fn drop_in(id: &'static str, panel: Div) -> AnyElement {
    if !theme::animations() {
        return panel.into_any_element();
    }
    panel
        .with_animation(id, Animation::new(Duration::from_millis(180)).with_easing(ease_out_quint()), |el, t| {
            el.opacity(t).top(px(-6. * (1. - t)))
        })
        .into_any_element()
}

fn mode_segment(mode: &Mode, a: f32, w: f32, contents: Contents, active: bool, open: bool) -> Stateful<Div> {
    let pad = match contents {
        Contents::IconAndName => SEG_PAD,
        Contents::Name => NAME_PAD,
        Contents::Icon => (mode.base - ICON) / 2.,
    };
    let fg: Hsla = mix(theme::ink_a(0.68), theme::on_solid_pill(), a).into();
    let caret = turning_caret("view-mode-caret", active && open, fg);
    let hover: Hsla = if active { Hsla { a: 0.08, ..theme::on_solid_pill().into() } } else { theme::ink_a(0.08) };
    div()
        .id(("view-segment", index(mode.kind)))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .w(px(w))
        .h(px(SEG_H))
        .pl(px(pad))
        .map(theme::control_corners)
        .overflow_hidden()
        .cursor_pointer()
        .text_size(px(LABEL))
        .text_color(fg)
        .whitespace_nowrap()
        .hover(move |s| s.bg(hover))
        .when(active && !open, |d| d.tooltip(crate::ui::tooltip(tr!("View options"))))
        .when(!active && contents == Contents::Icon, |d| d.tooltip(crate::ui::tooltip(mode.label)))
        .when(contents != Contents::Name, |d| d.child(icon(mode.ic, px(ICON), fg)))
        .when(contents != Contents::Icon, |d| {
            d.child(div().flex_none().when(contents == Contents::IconAndName, |label| label.ml(px(ICON_GAP))).child(mode.label))
        })
        .child(div().flex().flex_none().justify_end().items_center().w(px(CARET_SLOT * a)).overflow_hidden().opacity(a).child(caret))
}

#[cfg(test)]
mod tests {
    use super::{index, CollectionMode, Contents, Icon, Mode, Track, CARET_EXTRA, ICON, MODES, SEG_GAP, TRACK_PAD};
    use CollectionMode::{Focus, Grid, List};

    #[test]
    fn highlight_and_caret_land_on_each_segment_even_with_different_label_widths() {
        let bases = [155., 76., 67.];
        for (i, m) in [Focus, Grid, List].into_iter().enumerate() {
            let track = Track::at(bases, index(m) as f32);
            let before = bases[..i].iter().sum::<f32>() + SEG_GAP * i as f32;
            assert_eq!(track.left, TRACK_PAD + before);
            assert_eq!(track.width, bases[i] + CARET_EXTRA);
            assert_eq!(track.weights[i], 1.);
            assert_eq!(track.widths[i], track.width);
        }
    }

    #[test]
    fn spring_never_pushes_the_neighbours_or_leaves_the_track() {
        let bases = [82., 72., 64.];
        let width = bases.into_iter().sum::<f32>() + CARET_EXTRA;
        for n in -4..=36 {
            let track = Track::at(bases, n as f32 / 16.);
            assert_eq!(track.weights.into_iter().sum::<f32>(), 1.);
            assert_eq!(track.widths.into_iter().sum::<f32>(), width);
            assert!(track.left >= TRACK_PAD);
            assert!(track.left + track.width <= TRACK_PAD + width + SEG_GAP * 2.);
        }
    }

    #[test]
    fn preserve_names_on_small_windows_and_keep_the_three_icons_in_tiny_theme_slots() {
        let make = || MODES.map(|kind| Mode { kind, label: "Test", ic: Icon::ViewList, base: 80. });
        assert_eq!(Mode::fit(&mut make(), 300.), Contents::IconAndName);
        let mut modes = make();
        assert_eq!(Mode::fit(&mut modes, 200.), Contents::Name);
        assert!(modes.iter().map(|m| m.base).sum::<f32>() + CARET_EXTRA + 2. * (TRACK_PAD + SEG_GAP) <= 200.);
        let mut modes = make();
        assert_eq!(Mode::fit(&mut modes, 120.), Contents::Icon);
        for i in 0..3 {
            let track = Track::at(modes.each_ref().map(|m| m.base), i as f32);
            assert!(track.widths.iter().all(|w| *w >= ICON));
            assert!(track.widths.into_iter().sum::<f32>() + 2. * (TRACK_PAD + SEG_GAP) <= 120.);
        }
    }
}
