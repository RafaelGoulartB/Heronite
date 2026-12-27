use std::f32::consts::PI;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::header::Menu;
use super::view_options::MENU_W;
use super::CollectionView;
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
const ICON: f32 = 15.;
const ICON_GAP: f32 = 6.;
const LABEL: f32 = 12.5;
pub(super) const CARET: f32 = 12.;
pub(super) const CARET_SLOT: f32 = 16.;
pub(super) const CARET_EXTRA: f32 = CARET_SLOT - SEG_PAD + 8.;
/// Room of the header's buttons after the switch.
const RIGHT_OF_SWITCH: f32 = 84.;

struct Mode {
    id: &'static str,
    ic: Icon,
    label: &'static str,
    base: f32,
}

impl Mode {
    fn new(id: &'static str, ic: Icon, label: &'static str, window: &Window) -> Self {
        let base = SEG_PAD + ICON + ICON_GAP + text_width(label, LABEL, window) + SEG_PAD;
        Self { id, ic, label, base }
    }

    /// Width when `a` of the chevron shows (0 = inactive, 1 = active).
    fn width(&self, a: f32) -> f32 {
        self.base + CARET_EXTRA * a.max(0.)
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
    pub(super) fn view_mode_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let grid = self.ui.grid_view;
        let open = self.open_menu == Some(Menu::Display);
        let focus = Mode::new("view-focus", Icon::ViewSidebar, tr!("Focus"), window);
        let grid_mode = Mode::new("view-grid", Icon::GridView, tr!("Grid"), window);
        // The menu lines up with the right edge of the active mode.
        let menu_right = if grid { TRACK_PAD } else { TRACK_PAD + grid_mode.base + SEG_GAP };
        let area = crate::ui::content_size(window);
        let max_h = (f32::from(area.height) - SEG_H - 2. * TRACK_PAD - 24.).max(160.);
        // A narrow window: the menu keeps to its left edge.
        let w = MENU_W.min(f32::from(area.width) - menu_right - RIGHT_OF_SWITCH - 8.).max(280.);
        let menu = open.then(|| self.view_options(w, max_h, window, cx));

        let on_focus = cx.listener(|this, _: &ClickEvent, _, cx| this.pick_view_mode(false, cx));
        let on_grid = cx.listener(|this, _: &ClickEvent, _, cx| this.pick_view_mode(true, cx));
        let press = Rc::new(cx.listener(|this, _: &MouseDownEvent, _, _| this.grid.menu_press = this.open_menu == Some(Menu::Display)));

        let track = div()
            .id("view-mode")
            .relative()
            .flex()
            .items_center()
            .gap(px(SEG_GAP))
            .p(px(TRACK_PAD))
            .map(theme::control_corners)
            .bg(theme::ink_a(0.06));
        // `t`: 0 = Focus, 1 = Grid; past either end while it overshoots.
        let build = move |track: Stateful<Div>, t: f32| {
            let (a_focus, a_grid) = ((1. - t).max(0.), t.max(0.));
            let (w_focus, w_grid) = (focus.width(a_focus), grid_mode.width(a_grid));
            let pill = div()
                .absolute()
                .top(px(TRACK_PAD))
                .left(px(TRACK_PAD + t * (w_focus + SEG_GAP)))
                .w(px(w_focus + (w_grid - w_focus) * t))
                .h(px(SEG_H))
                .map(theme::control_corners)
                .bg(theme::solid_pill());
            let segment = |mode: &Mode, a: f32, w: f32, active: bool| {
                let press = press.clone();
                mode_segment(mode, a, w, active, open).capture_any_mouse_down(move |e, w, cx| press(e, w, cx))
            };
            track
                .child(pill)
                .child(segment(&focus, a_focus, w_focus, !grid).on_click(on_focus))
                .child(segment(&grid_mode, a_grid, w_grid, grid).on_click(on_grid))
        };
        let switch = if theme::animations() {
            track
                .with_spring("view-mode-slide", SpringAnimation::new(SLIDE).to(grid).with_epsilon(0.002), move |el, phase| {
                    build(el, phase.0)
                })
                .into_any_element()
        } else {
            build(track, if grid { 1. } else { 0. }).into_any_element()
        };

        div().relative().flex_none().mr(px(6.)).child(switch).children(menu.map(|menu| {
            deferred(div().absolute().top(px(SEG_H + 2. * TRACK_PAD + 6.)).right(px(menu_right)).occlude().child(menu)).with_priority(10)
        }))
    }

    fn pick_view_mode(&mut self, grid: bool, cx: &mut Context<Self>) {
        let open = self.open_menu == Some(Menu::Display);
        if self.ui.grid_view == grid {
            self.open_menu = if open { None } else { Some(Menu::Display) };
            cx.notify();
            return;
        }
        // An open menu stays, with the other view's options.
        self.set_grid_view(grid, cx);
    }

    /// The active mode's options, fading in as they drop 6px into place.
    fn view_options(&mut self, w: f32, max_h: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let panel = div().relative().child(self.view_options_panel(w, max_h, window, cx));
        drop_in("view-options-in", panel)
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

fn mode_segment(mode: &Mode, a: f32, w: f32, active: bool, open: bool) -> Stateful<Div> {
    let a = a.clamp(0., 1.);
    let fg: Hsla = mix(theme::ink_a(0.68), theme::on_solid_pill(), a).into();
    let turn = active && open;
    let caret = turning_caret("view-mode-caret", turn, fg);
    let hover: Hsla = if active { Hsla { a: 0.08, ..theme::on_solid_pill().into() } } else { theme::ink_a(0.08) };
    div()
        .id(mode.id)
        .flex()
        .flex_none()
        .items_center()
        .w(px(w))
        .h(px(SEG_H))
        .pl(px(SEG_PAD))
        .map(theme::control_corners)
        .overflow_hidden()
        .cursor_pointer()
        .text_size(px(LABEL))
        .text_color(fg)
        .whitespace_nowrap()
        .hover(move |s| s.bg(hover))
        .when(active && !open, |d| d.tooltip(crate::ui::tooltip(tr!("View options"))))
        .child(icon(mode.ic, px(ICON), fg))
        .child(div().flex_none().ml(px(ICON_GAP)).child(mode.label))
        .child(div().flex().flex_none().justify_end().items_center().w(px(CARET_SLOT * a)).overflow_hidden().opacity(a).child(caret))
}
