//! Look of console mode (proposal "2 · Console", `o2-kit.jpg`): big type,
//! one focused row at a time drawn as a light pill, On / Off pills,
//! `‹ value ›` choices, coloured controller glyphs and a hint bar.
//!
//! Every size goes through [`u`], which scales the 1280×800 design to the
//! window height ([`set_scale`] runs once per frame), so a TV reads like the
//! mock-up.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::pointer::Clickable;
use super::{look, motion};
use super::{Btn, Hint, Pad};
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;
use heronite_data::console_theme::{Glyphs, Headings, Layout};
use heronite_i18n::tr;

static SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0
/// The window's width in design px (see [`vw`]).
static VW: AtomicU32 = AtomicU32::new(0x44a0_0000); // 1280.0

thread_local! {
    /// Focus pills drawn this frame (keeps their animation ids apart).
    static PILLS: Cell<u32> = const { Cell::new(0) };
}

/// Scales the design to the window: `height / 800`, at most 2. Runs once at
/// the start of every console frame. It goes below 1 so the design always
/// fits: a screen whose scale leaves fewer than 800 px of height (SteamOS'
/// Game Mode on a 1920×1200 handheld) would else cut off its bottom.
pub fn set_scale(window: &Window) {
    let size = crate::ui::content_size(window);
    let scale = (f32::from(size.height) / 800.).clamp(0.5, 2.) * look::scale();
    SCALE.store(scale.to_bits(), Ordering::Relaxed);
    VW.store((f32::from(size.width) / scale).to_bits(), Ordering::Relaxed);
    PILLS.with(|c| c.set(0));
}

/// The window's width in design px this frame. [`u`] follows the window's
/// height, so a narrow or 4:3 window has fewer design px across than the
/// 1280 of the design (1730×1280: about 1080): what sits side by side must
/// check it, not assume the design's width.
pub fn vw() -> f32 {
    f32::from_bits(VW.load(Ordering::Relaxed))
}

/// About how wide a line of `chars` characters of text `size` is, design px
/// (an average glyph; for fitting rows before they are laid out).
pub fn text_w(chars: usize, size: f32) -> f32 {
    chars as f32 * size * 0.56
}

/// The items `first..last` of a row of items `widths` wide (with `gap`
/// between them) that fit in `room`, always holding `active`: from the start
/// while it shows, else ending a little after `active`.
pub fn fit_row(widths: &[f32], gap: f32, active: usize, room: f32) -> (usize, usize) {
    let n = widths.len();
    if n == 0 {
        return (0, 0);
    }
    let active = active.min(n - 1);
    let span = |a: usize, b: usize| widths[a..b].iter().sum::<f32>() + gap * (b - a).saturating_sub(1) as f32;
    // From the start as far as it goes.
    let mut last = 0;
    while last < n && span(0, last + 1) <= room {
        last += 1;
    }
    if active < last {
        return (0, last.max(1));
    }
    // Else the active one and the next (when it fits), as many before as fit.
    let end = if active + 2 <= n && span(active, active + 2) <= room { active + 2 } else { active + 1 };
    let mut first = active;
    while first > 0 && span(first - 1, end) <= room {
        first -= 1;
    }
    (first, end)
}

/// Sets the scale directly, for windows whose height is not the display's
/// (the in-game overlay's panel and notices).
pub fn set_scale_value(scale: f32) {
    SCALE.store(scale.clamp(1., 2.).to_bits(), Ordering::Relaxed);
    PILLS.with(|c| c.set(0));
}

pub fn scale() -> f32 {
    f32::from_bits(SCALE.load(Ordering::Relaxed))
}

/// A design size (px at 1280×800) for this window.
pub fn u(v: f32) -> Pixels {
    px(v * scale())
}

/// A light console theme is on (dark text over washed-out art): the surfaces
/// and tints below flip their ink.
pub fn light() -> bool {
    look::light()
}

/// [`ink`] on a console that is `light` or not.
fn ink_on(light: bool, a: f32) -> Hsla {
    if light {
        let mut c = rgb(look::INK);
        c.a = a;
        c.into()
    } else {
        theme::white_a(a)
    }
}

/// [`veil`] on a console that is `light` or not.
fn veil_on(light: bool, a: f32) -> Hsla {
    if light {
        let mut c = theme::console_bg();
        c.a = a;
        c.into()
    } else {
        theme::black_a(a)
    }
}

/// Ink of the console at alpha `a`: white on a dark console, near black on a
/// light one. Faint fills, borders, dividers and idle text of the surfaces;
/// what sits on a picture with its own dark gradient keeps `white()`.
pub fn ink(a: f32) -> Hsla {
    ink_on(light(), a)
}

/// Text a step above the primary one on a picture or tile that is washed
/// like the console (white on a dark console, the text colour on a light one).
/// Unlike [`theme::text_bright`] it never follows the desktop's scheme.
pub fn strong() -> Hsla {
    if light() {
        theme::text_primary().into()
    } else {
        white()
    }
}

/// Text on a fill of colour `bg` (a badge, the On pill): the focus text, or
/// near-black when the console is light and `bg` is too bright for white.
pub fn on_fill(bg: Rgba) -> Rgba {
    if light() && 0.2126 * bg.r + 0.7152 * bg.g + 0.0722 * bg.b > 0.6 {
        rgb(look::INK)
    } else {
        theme::console_on_focus()
    }
}

/// A status or score colour as text or icon on the console: darkened on a
/// light one, where the pale colours would vanish.
pub fn tint(c: Rgba) -> Rgba {
    if light() {
        motion::mix(c, rgb(look::INK), 0.4)
    } else {
        c
    }
}

/// A backing behind small controls (the hint bar, keys): black at `a` on a
/// dark console, white on a light one.
pub fn shade(a: f32) -> Hsla {
    if light() {
        theme::white_a((a * 1.6).min(1.))
    } else {
        theme::black_a(a)
    }
}

/// A recess in a panel (a text field, a picture's backing): black at `a` on
/// a dark console, a faint ink on a light one.
pub fn well(a: f32) -> Hsla {
    if light() {
        ink_on(true, a * 0.2)
    } else {
        theme::black_a(a)
    }
}

/// A dim over content (behind modals and menus): black at `a` on a dark
/// console, the background colour (a wash) on a light one.
pub fn dim(a: f32) -> Hsla {
    if light() {
        veil_on(true, a * 0.8)
    } else {
        theme::black_a(a)
    }
}

/// The console's background colour at alpha `a` on a light console, washing
/// out what is behind it; `black_a` on a dark one.
pub fn veil(a: f32) -> Hsla {
    veil_on(light(), a)
}

/// Soft drop shadow (`y` and `blur` in design px).
pub fn shadow(alpha: f32, y: f32, blur: f32) -> Vec<BoxShadow> {
    let color = if light() { ink_on(true, alpha * 0.4) } else { theme::black_a(alpha) };
    vec![BoxShadow { color, offset: point(px(0.), u(y)), blur_radius: u(blur), spread_radius: px(0.), inset: false }]
}

/// Letter-spaced small caps title ("HERONITE", "SETTINGS").
pub fn wordmark(text: &str) -> Div {
    let spaced: String = text.chars().flat_map(|c| [c, '\u{2009}']).collect();
    div()
        .font_family(heading_font())
        .font_weight(theme::W_BOLD)
        .text_size(u(14.))
        .text_color(theme::text_muted())
        .child(spaced.trim_end().to_string())
}

/// Small caps kicker above a title ("GAME SETTINGS").
pub fn kicker(text: &str) -> Div {
    div().text_size(u(12.)).font_weight(theme::W_BOLD).text_color(theme::text_muted()).child(text.to_uppercase())
}

/// Rubik title.
pub fn title(text: impl Into<SharedString>, size: f32) -> Div {
    div()
        .font_family(heading_font())
        .font_weight(theme::W_BOLD)
        .text_size(u(size))
        .line_height(u(size * 1.15))
        .text_color(theme::text_primary())
        .child(text.into())
}

pub fn body_text(text: impl Into<SharedString>) -> Div {
    div().text_size(u(15.)).line_height(u(23.)).text_color(theme::text_muted()).child(text.into())
}

/// Which of the four face buttons, by position on the pad.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Face {
    South,
    East,
    West,
    North,
}

/// What a hint glyph draws.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mark {
    /// A letter on a round button.
    Letter(&'static str, Face),
    /// A PlayStation symbol (cross, circle, square, triangle) on a round button.
    Shape(Face),
    /// A keycap with a label.
    Cap(&'static str),
    /// A keycap with the menu icon.
    Menu,
    Pair(&'static str, &'static str),
    Arrows,
    /// One arrow: ◀ (`false`) or ▶ (`true`).
    Arrow(bool),
}

/// The button a hint stands for, by position: A confirms (south, or east when
/// the controller confirms with it), B goes back.
pub(crate) fn face(btn: Btn, swap_ab: bool) -> Option<Face> {
    Some(match (btn, swap_ab) {
        (Btn::A, false) | (Btn::B, true) => Face::South,
        (Btn::B, false) | (Btn::A, true) => Face::East,
        (Btn::X, _) => Face::West,
        (Btn::Y, _) => Face::North,
        _ => return None,
    })
}

/// What `btn` looks like in `style` (`Auto` is resolved by the caller).
pub(crate) fn mark(style: Glyphs, btn: Btn, swap_ab: bool) -> Mark {
    if let Some(f) = face(btn, swap_ab) {
        return match style {
            Glyphs::PlayStation => Mark::Shape(f),
            // The labels follow the positions: Nintendo's south button is B.
            Glyphs::Nintendo => Mark::Letter(["B", "A", "Y", "X"][f as usize], f),
            _ => Mark::Letter(["A", "B", "X", "Y"][f as usize], f),
        };
    }
    // Xbox, Steam Deck and Auto (resolved before) share the names; the others differ.
    let names = |xbox: [&'static str; 3], ps: [&'static str; 3], nin: [&'static str; 3]| match style {
        Glyphs::PlayStation => ps,
        Glyphs::Nintendo => nin,
        Glyphs::Deck => ["L1", "R1", "L2"],
        _ => xbox,
    };
    let [lb, rb, lt] = names(["LB", "RB", "LT"], ["L1", "R1", "L2"], ["L", "R", "ZL"]);
    match btn {
        Btn::LB => Mark::Cap(lb),
        Btn::RB => Mark::Cap(rb),
        Btn::Bumpers => Mark::Pair(lb, rb),
        Btn::LT => Mark::Cap(lt),
        Btn::Start => match style {
            Glyphs::PlayStation => Mark::Cap("Options"),
            Glyphs::Nintendo => Mark::Cap("+"),
            _ => Mark::Menu,
        },
        Btn::LeftRight => Mark::Arrows,
        Btn::Left => Mark::Arrow(false),
        Btn::Right => Mark::Arrow(true),
        _ => unreachable!("face buttons are handled above"),
    }
}

/// Controller glyph in the style the controller's options ask for (`Auto`
/// follows the connected controller): Xbox coloured letters, PlayStation symbols,
/// Nintendo and Steam Deck letters, or the keyboard keys.
pub fn glyph(btn: Btn) -> Div {
    let style = look::glyphs();
    if style == Glyphs::Keyboard {
        return key_glyph(btn);
    }
    draw(mark(style, btn, look::confirm_east()))
}

fn draw(m: Mark) -> Div {
    match m {
        Mark::Letter(text, _) => match letter_colour(text).filter(|_| look::theme().controls.colour_glyphs) {
            Some(fill) => colour_letter_button(text, fill),
            None => letter_button(text),
        },
        Mark::Shape(f) => shape_button(f),
        Mark::Cap(label) => key_cap(label),
        Mark::Menu => icon_disc(Icon::Menu),
        Mark::Pair(a, b) => div().flex().gap(u(4.)).child(key_cap(a)).child(key_cap(b)),
        // Icons: the fonts have no ◀ ▶, and the fallback draws them as emoji.
        Mark::Arrows => div().flex().gap(u(4.)).child(icon_disc(Icon::ChevronLeft)).child(icon_disc(Icon::ChevronRight)),
        Mark::Arrow(right) => icon_disc(if right { Icon::ChevronRight } else { Icon::ChevronLeft }),
    }
}

/// The glyphs are monochrome: a disc of the strong ink with its mark cut
/// out in the opposite one (light on a dark console, dark on a light one).
fn glyph_ink() -> (Hsla, Hsla) {
    let mark: Hsla = if light() { white() } else { rgb(0x121419).into() };
    (strong(), mark)
}

/// The round base of a face button.
fn round_button() -> Div {
    div().relative().flex().flex_none().items_center().justify_center().size(u(20.)).rounded_full()
}

/// A face button by its letter (Xbox, Nintendo, Steam Deck).
fn letter_button(text: &str) -> Div {
    let (fill, mark) = glyph_ink();
    round_button().bg(fill).text_size(u(11.)).font_weight(theme::W_BOLD).text_color(mark).child(text.to_string())
}

/// The classic colour of a face button by its letter (`controls.colourGlyphs`):
/// A green, B red, X blue, Y yellow.
pub(crate) fn letter_colour(text: &str) -> Option<Rgba> {
    Some(match text {
        "A" => rgb(0x5dc21e),
        "B" => rgb(0xe2342c),
        "X" => rgb(0x1c7ce8),
        "Y" => rgb(0xf5c400),
        _ => return None,
    })
}

/// [`letter_button`] on its classic colour, the letter white.
fn colour_letter_button(text: &str, fill: Rgba) -> Div {
    round_button()
        .bg(fill)
        .shadow(vec![BoxShadow {
            color: theme::black_a(0.35),
            offset: point(px(0.), u(1.)),
            blur_radius: u(2.),
            spread_radius: px(0.),
            inset: false,
        }])
        .text_size(u(11.))
        .font_weight(theme::W_BOLD)
        .text_color(white())
        .child(text.to_string())
}

/// A disc holding an icon (Menu, ◀ ▶).
fn icon_disc(ic: Icon) -> Div {
    let (fill, mark) = glyph_ink();
    round_button().bg(fill).child(icon(ic, u(14.), mark))
}

/// PlayStation colours of the symbols.
pub(crate) fn shape_color(f: Face) -> Rgba {
    match f {
        Face::South => rgb(0x7aa8ff),
        Face::East => rgb(0xff6f7d),
        Face::West => rgb(0xf4a3d4),
        Face::North => rgb(0x5fe0b4),
    }
}

/// A PlayStation button. The symbols are drawn: the fonts have no ✕ ○ □ △,
/// and the fallback draws emoji.
fn shape_button(f: Face) -> Div {
    let (fill, color) = glyph_ink();
    round_button()
        .bg(fill)
        .child(canvas(|_, _, _| (), move |bounds, _, window, _| paint_shape(bounds, f, color, window)).absolute().inset_0())
}

pub(crate) fn paint_shape(bounds: Bounds<Pixels>, f: Face, color: Hsla, window: &mut Window) {
    let w = f32::from(bounds.size.width);
    let c = bounds.center();
    let at = |dx: f32, dy: f32| point(c.x + px(dx * w), c.y + px(dy * w));
    let stroke = |points: &[Point<Pixels>], closed: bool, window: &mut Window| {
        let mut b = PathBuilder::stroke(px(w * 0.1));
        for (i, p) in points.iter().enumerate() {
            if i == 0 {
                b.move_to(*p);
            } else {
                b.line_to(*p);
            }
        }
        if closed {
            b.line_to(points[0]);
        }
        if let Ok(path) = b.build() {
            window.paint_path(path, color);
        }
    };
    match f {
        Face::South => {
            stroke(&[at(-0.19, -0.19), at(0.19, 0.19)], false, window);
            stroke(&[at(0.19, -0.19), at(-0.19, 0.19)], false, window);
        }
        Face::East => {
            let ring: Vec<_> = (0..32)
                .map(|i| {
                    let a = i as f32 / 32. * std::f32::consts::TAU;
                    at(0.25 * a.cos(), 0.25 * a.sin())
                })
                .collect();
            stroke(&ring, true, window);
        }
        Face::West => stroke(&[at(-0.2, -0.2), at(0.2, -0.2), at(0.2, 0.2), at(-0.2, 0.2)], true, window),
        Face::North => stroke(&[at(0., -0.27), at(0.25, 0.17), at(-0.25, 0.17)], true, window),
    }
}

/// [`glyph`] for the keyboard: the key `console::input::pad_from_key` turns
/// into that button.
pub fn key_glyph(btn: Btn) -> Div {
    match btn {
        Btn::A => key_cap("Enter"),
        Btn::B => key_cap("Esc"),
        Btn::X => key_cap("X"),
        Btn::Y => key_cap("Y"),
        Btn::LB => key_cap("Q"),
        Btn::RB => key_cap("E"),
        Btn::Bumpers => draw(Mark::Pair("Q", "E")),
        Btn::Start => key_cap("M"),
        // No key for these: the pad's own look.
        Btn::LT | Btn::LeftRight | Btn::Left | Btn::Right => draw(mark(Glyphs::Xbox, btn, false)),
    }
}

/// A keycap with a label: a thin outline of the strong ink.
fn key_cap(label: &str) -> Div {
    let ink = strong();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(u(20.))
        .min_w(u(26.))
        .px(u(5.))
        .rounded(u(6.))
        .border(px(1.5))
        .border_color(Hsla { a: 0.75, ..ink })
        .text_size(u(9.5))
        .font_weight(theme::W_BOLD)
        .text_color(ink)
        .child(label.to_string())
}

/// The press a click on a hint for `btn` makes (a pair: the second one).
pub fn btn_pad(btn: Btn) -> Pad {
    match btn {
        Btn::A => Pad::A,
        Btn::B => Pad::B,
        Btn::X => Pad::X,
        Btn::Y => Pad::Y,
        Btn::LB => Pad::LB,
        Btn::RB | Btn::Bumpers => Pad::RB,
        Btn::LT => Pad::LT,
        Btn::Start => Pad::Start,
        Btn::LeftRight | Btn::Right => Pad::Right,
        Btn::Left => Pad::Left,
    }
}

/// [`glyph`] (or [`key_glyph`] with `keys`) that presses its button when
/// clicked; each half of a pair (LB RB, ◀ ▶) presses its own.
pub fn clickable_glyph(btn: Btn, keys: bool) -> Div {
    let one = |b: Btn| if keys { key_glyph(b) } else { glyph(b) };
    match btn {
        Btn::Bumpers => div().flex().gap(u(4.)).child(one(Btn::LB).on_pads([Pad::LB])).child(one(Btn::RB).on_pads([Pad::RB])),
        Btn::LeftRight => div()
            .flex()
            .gap(u(4.))
            .child(icon_disc(Icon::ChevronLeft).on_pads([Pad::Left]))
            .child(icon_disc(Icon::ChevronRight).on_pads([Pad::Right])),
        b => one(b),
    }
}

/// One hint: its glyph and label; a click presses the button.
pub fn hint_item(h: &Hint, keys: bool, size: f32, gap: f32) -> Div {
    hint_row(h, keys, size, gap, true)
}

/// [`hint_item`]; `live` false draws it without taking clicks.
fn hint_row(h: &Hint, keys: bool, size: f32, gap: f32, live: bool) -> Div {
    let row = div().flex().items_center().gap(u(gap)).text_size(u(size)).text_color(theme::text_primary());
    // The label, with its second line under it when it has one.
    let label = match &h.sub {
        None => div().child(h.label.clone()),
        Some(sub) => div()
            .flex()
            .flex_col()
            .child(div().line_height(u(size * 1.15)).child(h.label.clone()))
            .child(div().text_size(u(size * 0.72)).line_height(u(size * 0.9)).text_color(theme::text_dim()).child(sub.clone())),
    };
    if !live {
        return row.child(if keys { key_glyph(h.btn) } else { glyph(h.btn) }).child(label);
    }
    row.child(clickable_glyph(h.btn, keys)).child(label).on_pads([btn_pad(h.btn)])
}

/// Footer with the button hints of the current screen (a click on one
/// presses its button). It takes the clicks it gets, so nothing under it
/// sees them. No surface of its own: it sits on what is under it (the
/// caller shades that, [`hint_shade`]), the system hints (menu, tabs) on the
/// left and the actions on the right, the confirm button last.
pub fn hint_bar(hints: &[Hint]) -> Div {
    hint_bar_with(hints, true)
}

/// Whether a hint is a system one (the left of the bar): the menu and the tabs.
fn system_hint(btn: Btn) -> bool {
    matches!(btn, Btn::Start | Btn::Bumpers | Btn::LB | Btn::RB | Btn::LT)
}

/// The order of the actions on the right: ◀ ▶, Y, X, B, then A at the end.
fn action_rank(btn: Btn) -> u8 {
    match btn {
        Btn::LeftRight | Btn::Left | Btn::Right => 0,
        Btn::Y => 1,
        Btn::X => 2,
        Btn::B => 3,
        Btn::A => 4,
        _ => 5,
    }
}

/// [`hint_bar`]; `live` false draws it without taking any click (a bar
/// faded out over the screen).
pub fn hint_bar_with(hints: &[Hint], live: bool) -> Div {
    hint_bar_at(hints, live, 46.)
}

/// [`hint_bar_with`] `side` design px from the window's edges (a layout
/// lining it up with its own edge).
pub fn hint_bar_at(hints: &[Hint], live: bool, side: f32) -> Div {
    let keys = look::glyphs() == Glyphs::Keyboard;
    let row = |h: &Hint| hint_row(h, keys, 13.5, 9., live);
    let mut actions: Vec<&Hint> = hints.iter().filter(|h| !system_hint(h.btn)).collect();
    actions.sort_by_key(|h| action_rank(h.btn));
    let bar = div().flex().flex_none().items_center().gap(u(30.)).h(u(60.)).px(u(side));
    let bar = if live { bar.eats_clicks() } else { bar };
    bar.children(hints.iter().filter(|h| system_hint(h.btn)).map(row)).child(div().flex_1()).children(actions.into_iter().map(row))
}

/// The order of the actions down the hint panel: A, B, X, Y, then ◀ ▶.
fn panel_rank(btn: Btn) -> u8 {
    match btn {
        Btn::A => 0,
        Btn::B => 1,
        Btn::X => 2,
        Btn::Y => 3,
        Btn::LeftRight | Btn::Left | Btn::Right => 4,
        _ => 5,
    }
}

/// The hints as a small rounded box in the bottom-left corner
/// (`controls.hintStyle: panel`): the actions one per row (A first), the
/// system ones (menu, tabs) on a compact line under them. Placed absolutely,
/// over the screen; it takes no room from it.
pub fn hint_panel(hints: &[Hint]) -> Div {
    hint_panel_at(hints, true, 46.)
}

/// [`hint_panel`]; `live` false takes no click (a panel faded out), `side`
/// its distance from the window's left edge, design px.
pub fn hint_panel_at(hints: &[Hint], live: bool, side: f32) -> Div {
    let layer = div().absolute().left(u(side)).bottom(u(28.));
    if hints.is_empty() {
        return layer;
    }
    let keys = look::glyphs() == Glyphs::Keyboard;
    let mut actions: Vec<&Hint> = hints.iter().filter(|h| !system_hint(h.btn)).collect();
    actions.sort_by_key(|h| panel_rank(h.btn));
    let system: Vec<&Hint> = hints.iter().filter(|h| system_hint(h.btn)).collect();
    let both = !actions.is_empty() && !system.is_empty();
    let mut fill = theme::console_sidebar();
    fill.a = if light() { 0.9 } else { 0.84 };
    let panel = div()
        .flex()
        .flex_col()
        .gap(u(9.))
        .min_w(u(170.))
        .px(u(18.))
        .py(u(14.))
        .rounded(u(14.))
        .bg(fill)
        .border_1()
        .border_color(ink(0.1))
        .shadow(shadow(0.35, 6., 20.))
        .children(actions.into_iter().map(|h| hint_row(h, keys, 14.5, 11., live)))
        .when(both, |d| d.child(div().h(px(1.)).my(u(2.)).bg(ink(0.1))))
        .when(!system.is_empty(), |d| {
            d.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(u(14.))
                    .opacity(0.8)
                    .children(system.into_iter().map(|h| hint_row(h, keys, 11.5, 7., live))),
            )
        });
    let panel = if live { panel.eats_clicks() } else { panel };
    layer.child(panel)
}

/// What a hint bar sits on: the bottom of the screen fading into the dark.
pub fn hint_shade() -> Background {
    linear_gradient(0., linear_color_stop(dim(0.62), 0.), linear_color_stop(dim(0.), 1.))
}

/// The light focus pill behind a row. It pops in (grows from a little
/// inset, fading up) when the focus arrives and on every press, so moving
/// and changing values both answer at once.
pub fn focus_pill(radius: f32) -> AnyElement {
    let n = PILLS.with(|c| {
        let n = c.get();
        c.set(n + 1);
        n
    });
    let edge = -2.;
    let pill = div()
        .absolute()
        .top(px(edge))
        .bottom(px(edge))
        .left(px(edge))
        .right(px(edge))
        .rounded(u(radius))
        .bg(theme::console_focus())
        .border_2()
        .border_color(theme::white_a(0.55))
        .shadow(shadow(0.45, 8., 24.));
    if !motion::on() {
        return pill.into_any_element();
    }
    let id = SharedString::from(format!("pill-{n}-{}", motion::press_epoch()));
    pill.with_animation(id, Animation::new(std::time::Duration::from_millis(200)).with_easing(ease_out_quint()), move |d, t| {
        let inset = px(edge) + u(4.) * (1. - t);
        d.opacity(0.55 + 0.45 * t).top(inset).bottom(inset).left(inset).right(inset)
    })
    .into_any_element()
}

/// Base of a focusable row: transparent, or the light pill when focused.
pub fn row_base(focused: bool) -> Div {
    let d = div()
        .relative()
        .flex()
        .items_center()
        .gap(u(16.))
        .min_h(u(56.))
        .px(u(22.))
        .rounded(u(14.))
        .border_2()
        .border_color(transparent_black());
    if focused {
        d.text_color(theme::console_on_focus()).child(focus_pill(14.))
    } else {
        d.text_color(theme::text_primary())
    }
}

/// "On" (green) / "Off" (grey) pill.
pub fn toggle_pill(on: bool, focused: bool) -> Div {
    let d = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .min_w(u(64.))
        .px(u(10.))
        .h(u(30.))
        .rounded_full()
        .text_size(u(14.))
        .font_weight(theme::W_BOLD);
    if on {
        d.bg(theme::console_on())
            .text_color(on_fill(theme::console_on()))
            .when(focused, |d| d.border_2().border_color(theme::console_on_focus()))
            .child(tr!("On"))
    } else {
        d.bg(if focused {
            if light() {
                theme::white_a(0.16)
            } else {
                theme::black_a(0.12)
            }
        } else {
            ink(0.1)
        })
        .text_color(if focused { theme::console_on_focus() } else { theme::text_muted() })
        .child(tr!("Off"))
    }
}

/// `‹ value ›` (arrows dimmed at the ends).
pub fn choice(value: impl Into<SharedString>, focused: bool, can_left: bool, can_right: bool) -> Div {
    choice_sized(value, focused, can_left, can_right, 150.)
}

/// [`choice`] whose value takes at least `min_w` design px (narrow for short
/// values, so the label keeps its room).
pub fn choice_sized(value: impl Into<SharedString>, focused: bool, can_left: bool, can_right: bool, min_w: f32) -> Div {
    choice_clickable(value, focused, can_left, can_right, min_w, Vec::new(), Vec::new())
}

/// [`choice_sized`] whose arrows send `left` / `right` when clicked
/// ([`pointer`](super::pointer); nothing when empty).
pub fn choice_clickable(
    value: impl Into<SharedString>,
    focused: bool,
    can_left: bool,
    can_right: bool,
    min_w: f32,
    left: Vec<Pad>,
    right: Vec<Pad>,
) -> Div {
    let color: Hsla = if focused { theme::console_on_focus().into() } else { theme::text_primary().into() };
    let arrow = |ic: Icon, on: bool, pads: Vec<Pad>| {
        // A little room around the glyph, so it is easy to hit.
        div().p(u(4.)).m(u(-4.)).child(icon(ic, u(18.), if on { color } else { Hsla { a: 0.25, ..color } })).on_pads(pads)
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(u(14.))
        .child(arrow(Icon::ChevronLeft, can_left, left))
        .child(
            div()
                .min_w(u(min_w))
                .max_w(u(360.))
                .flex()
                .justify_center()
                .truncate()
                .text_size(u(15.))
                .font_weight(theme::W_BOLD)
                .text_color(color)
                .child(value.into()),
        )
        .child(arrow(Icon::ChevronRight, can_right, right))
}

/// Headings inside a list of cards and the text of their actions ("Change",
/// "Open"): the theme's focus colour when it has a hue, else the app's
/// accent; darkened on a light console so it stays readable.
pub fn accent_ink() -> Rgba {
    let focus = theme::console_focus();
    let hsla: Hsla = focus.into();
    let base = if hsla.s > 0.3 && hsla.l > 0.25 && hsla.l < 0.85 { focus } else { theme::accent() };
    tint(base)
}

/// The fill of a card row (a settings row, a result): the theme's panel,
/// a little see-through so the background shows.
pub fn card_fill() -> Hsla {
    let mut c = theme::console_sidebar();
    c.a = if light() { 0.82 } else { 0.72 };
    c.into()
}

/// A thin bright ring around the focused card. It pops in (from a little
/// inset, fading up) when the focus arrives and on every press.
pub fn focus_ring(radius: f32) -> AnyElement {
    let n = PILLS.with(|c| {
        let n = c.get();
        c.set(n + 1);
        n
    });
    let edge = -1.;
    let mut glow: Hsla = theme::console_focus().into();
    glow.a = 0.16;
    let ring = div()
        .absolute()
        .top(px(edge))
        .bottom(px(edge))
        .left(px(edge))
        .right(px(edge))
        .rounded(u(radius))
        .border_2()
        .border_color(theme::console_focus())
        .shadow(vec![BoxShadow { color: glow, offset: point(px(0.), px(0.)), blur_radius: u(14.), spread_radius: px(0.), inset: false }]);
    if !motion::on() {
        return ring.into_any_element();
    }
    let id = SharedString::from(format!("ring-{n}-{}", motion::press_epoch()));
    ring.with_animation(id, Animation::new(std::time::Duration::from_millis(180)).with_easing(ease_out_quint()), move |d, t| {
        let inset = px(edge) + u(3.) * (1. - t);
        d.opacity(0.4 + 0.6 * t).top(inset).bottom(inset).left(inset).right(inset)
    })
    .into_any_element()
}

/// Base of a card row: a rounded panel, the thin [`focus_ring`] around it
/// when focused (the text keeps its colour).
pub fn card_base(focused: bool) -> Div {
    let d = div()
        .relative()
        .flex()
        .items_center()
        .gap(u(16.))
        .min_h(u(56.))
        .pl(u(20.))
        .pr(u(18.))
        .py(u(9.))
        .rounded(u(14.))
        .bg(card_fill())
        .text_color(theme::text_primary());
    if focused {
        d.child(focus_ring(14.))
    } else {
        d
    }
}

/// A sliding switch: the focus colour with its knob on the right when on,
/// a faint track with the knob on the left when off. `id` keeps its slide
/// apart from the other switches.
pub fn switch(id: impl Into<ElementId>, on: bool) -> AnyElement {
    let (w, h, knob, inset) = (44., 24., 18., 3.);
    let travel = w - knob - 2. * inset;
    let track = div().relative().flex_none().w(u(w)).h(u(h)).rounded_full();
    motion::spring(id, track, motion::SOFT, on, move |d, k| {
        let k = k.clamp(0., 1.);
        let off_fill: Rgba = ink(0.16).into();
        let fill = motion::mix(off_fill, theme::console_focus(), k);
        let knob_c = motion::mix(theme::text_primary(), theme::console_on_focus(), k);
        d.bg(fill).child(div().absolute().top(u(inset)).left(u(inset + travel * k)).size(u(knob)).rounded_full().bg(knob_c))
    })
}

/// A value in a soft rounded chip (a choice's current value, a number).
pub fn value_chip(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .max_w(u(340.))
        .truncate()
        .px(u(12.))
        .py(u(3.))
        .rounded(u(12.))
        .bg(ink(0.12))
        .text_size(u(14.))
        .font_weight(theme::W_BOLD)
        .text_color(theme::text_primary())
        .child(text.into())
}

/// `‹ chip ›`: a choice of a card row. The arrows dim at the ends and send
/// `left` / `right` when clicked (nothing when empty).
pub fn choice_chip(value: impl Into<SharedString>, can_left: bool, can_right: bool, left: Vec<Pad>, right: Vec<Pad>) -> Div {
    let color: Hsla = theme::text_muted().into();
    let arrow = |ic: Icon, on: bool, pads: Vec<Pad>| {
        div().p(u(4.)).m(u(-4.)).child(icon(ic, u(18.), if on { color } else { Hsla { a: color.a * 0.3, ..color } })).on_pads(pads)
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(u(8.))
        .child(arrow(Icon::ChevronLeft, can_left, left))
        .child(value_chip(value))
        .child(arrow(Icon::ChevronRight, can_right, right))
}

/// A text action at the end of a card row ("Change", "Open"), in [`accent_ink`].
pub fn text_action(text: impl Into<SharedString>) -> Div {
    div().flex_none().text_size(u(14.)).font_weight(theme::W_BOLD).text_color(accent_ink()).child(text.into())
}

/// Width of a column of settings cards (Settings' content, the console
/// config screens).
pub const SETTINGS_W: f32 = 1180.;

/// A column of settings cards: comfortably wide, filling the height it is
/// given, its rows fading out at the bottom instead of stopping on a cut.
/// Every full-screen console config screen draws its rows in one.
pub fn settings_column(body: impl IntoElement) -> Div {
    div().relative().w(u(SETTINGS_W)).max_w_full().flex().flex_col().flex_1().min_h_0().child(body).child(fade_bottom())
}

/// The fade at the bottom of a scrolling column, in the console's background.
pub fn fade_bottom() -> Div {
    let bg = theme::console_bg();
    div().absolute().left_0().right_0().bottom_0().h(u(28.)).bg(linear_gradient(
        0.,
        linear_color_stop(bg, 0.),
        linear_color_stop(Rgba { a: 0., ..bg }, 1.),
    ))
}

/// A heading between card rows, in [`accent_ink`].
pub fn card_heading(text: impl Into<SharedString>) -> Div {
    div().pt(u(22.)).pb(u(4.)).px(u(4.)).text_size(u(16.)).font_weight(theme::W_BOLD).text_color(accent_ink()).child(text.into())
}

/// The name of a tab, `color` and bold or regular.
fn tab_label(text: impl Into<SharedString>, size: f32, color: impl Into<Hsla>, bold: bool) -> Div {
    div()
        .text_size(u(size))
        .text_color(color)
        .font_weight(if bold { theme::W_BOLD } else { theme::W_REGULAR })
        .whitespace_nowrap()
        .child(text.into())
}

/// A tab name that fades from muted to [`strong`] as `k` (0..=1) rises.
fn tab_label_at(text: impl Into<SharedString>, size: f32, k: f32, on: bool) -> Div {
    tab_label(text, size, motion::mix(theme::text_muted(), strong(), k.clamp(0., 1.)), on)
}

/// Tabs switched with LB / RB; the active one is white and underlined
/// (the underline grows in from the centre while the old one shrinks).
/// When they do not fit across the window (with room for a title and the
/// clock beside them), only those around the active one show.
pub fn tabs(items: &[SharedString], active: usize) -> Div {
    tabs_within(items, active, vw() - 420.)
}

/// [`tabs`] in `room` design px.
pub fn tabs_within(items: &[SharedString], active: usize, room: f32) -> Div {
    let widths: Vec<f32> = items.iter().map(|t| text_w(t.chars().count(), 17.)).collect();
    let (first, last) = fit_row(&widths, 26., active, room - 80.);
    div()
        .flex()
        .items_center()
        .gap(u(26.))
        .child(glyph(Btn::LB).on_pads([Pad::LB]))
        .children(items.iter().enumerate().skip(first).take(last - first).map(|(i, t)| {
            let on = i == active;
            let label = t.clone();
            let id = SharedString::from(format!("tab-{label}"));
            let tab = div().flex().flex_col().items_center().gap(u(4.)).on_pads(tab_route(active, i));
            motion::spring(id, tab, motion::SOFT, on, move |d, k| {
                let k = k.clamp(0., 1.);
                d.child(tab_label_at(label, 17., k, on))
                    .child(div().h(u(3.)).w(u(28. * k)).rounded_full().bg(theme::console_focus()).opacity(k))
            })
        }))
        .child(glyph(Btn::RB).on_pads([Pad::RB]))
}

/// The presses a click on tab `to` makes from tab `from` (LB / RB).
fn tab_route(from: usize, to: usize) -> Vec<Pad> {
    super::pointer::along(from, to, Pad::LB, Pad::RB)
}

/// The tabs as names alone, larger, without LB / RB (`tab_bar: names`).
pub fn tab_names(items: &[SharedString], active: usize) -> Div {
    div().flex().items_center().gap(u(34.)).children(items.iter().enumerate().map(|(i, t)| {
        let on = i == active;
        let label = t.clone();
        let id = SharedString::from(format!("tab-name-{label}"));
        motion::spring(id, div().on_pads(tab_route(active, i)), motion::SOFT, on, move |d, k| d.child(tab_label_at(label, 22., k, on)))
    }))
}

/// The icon of a tab: by what it shows (its `source`), else by its layout.
pub fn tab_icon(source: &str, layout: Layout) -> Icon {
    let source = source.trim();
    let kind = source.split_once(':').map_or(source, |(k, _)| k);
    match kind {
        "all" => Icon::Collections,
        "installed" => Icon::Download,
        "not-installed" => Icon::CloudDownload,
        "favourites" => Icon::Favorite,
        "pc" => Icon::Tv,
        "emulated" | "platform" => Icon::SportsEsports,
        "status" => Icon::Flag,
        "category" => Icon::Label,
        "store" => Icon::Storefront,
        _ => match layout {
            Layout::Grid => Icon::GridView,
            Layout::Dashboard => Icon::Home,
            _ => Icon::Collections,
        },
    }
}

/// Spaced capitals ("A L L  G A M E S"): GPUI has no letter spacing, so the
/// letters get thin spaces between them.
pub fn spaced_caps(text: &str) -> String {
    let words: Vec<String> =
        text.split_whitespace().map(|w| w.to_uppercase().chars().map(String::from).collect::<Vec<_>>().join("\u{2009}")).collect();
    words.join("\u{2002}")
}

/// `text` as the theme writes headings: in [`spaced_caps`] when it asks for
/// them, as is otherwise.
pub fn heading_text(text: &str) -> String {
    if look::theme().interface.headings == Headings::Spaced {
        spaced_caps(text)
    } else {
        text.to_string()
    }
}

/// The tabs as a bar along the bottom: an icon and a name each, the current
/// one bright, the others dim, LB / RB at the ends.
pub fn tabs_bottom(items: &[(SharedString, Icon)], active: usize) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(u(40.))
        .h(u(56.))
        .px(u(46.))
        .border_t_1()
        .border_color(ink(0.08))
        .child(glyph(Btn::LB).on_pads([Pad::LB]))
        .children(items.iter().enumerate().map(|(i, (name, ic))| {
            let on = i == active;
            let (name, ic) = (name.clone(), *ic);
            let id = SharedString::from(format!("tab-bottom-{name}"));
            let tab = div().flex().items_center().gap(u(9.)).on_pads(tab_route(active, i));
            motion::spring(id, tab, motion::SOFT, on, move |d, k| {
                let k = k.clamp(0., 1.);
                d.opacity(0.4 + 0.6 * k).child(icon(ic, u(20.), theme::text_primary())).child(tab_label(
                    name,
                    17.,
                    theme::text_primary(),
                    on,
                ))
            })
        }))
        .child(glyph(Btn::RB).on_pads([Pad::RB]))
}

/// The current tab alone, big and centred, with LB / RB at its sides when
/// there are others, written as the theme writes headings.
pub fn tab_title(name: &str, ic: Icon, more: bool) -> Div {
    let text = heading_text(name);
    div()
        .flex()
        .items_center()
        .gap(u(18.))
        .when(more, |d| d.child(glyph(Btn::LB).on_pads([Pad::LB])))
        .child(
            div()
                .flex()
                .items_center()
                .gap(u(10.))
                .child(icon(ic, u(20.), theme::text_primary()))
                .child(tab_label(text, 20., theme::text_primary(), true).font_family(heading_font())),
        )
        .when(more, |d| d.child(glyph(Btn::RB).on_pads([Pad::RB])))
}

/// The current tab's name as a large page heading at the top left
/// (`tab_bar: heading`), written as the theme writes headings. It eases in
/// when the tab changes.
pub fn tab_heading(name: &str) -> Div {
    let text = heading_text(name);
    let id = SharedString::from(format!("tab-heading-{text}"));
    let heading = div()
        .relative()
        .font_family(heading_font())
        .font_weight(theme::W_REGULAR)
        .text_size(u(40.))
        .line_height(u(46.))
        .text_color(theme::text_primary())
        .whitespace_nowrap()
        .child(text);
    div().flex_none().child(motion::reveal(id, heading, 0, 220, -14., 0.))
}

/// "21:04" (or 12 h, with the date, or nothing: the console theme says).
pub fn clock() -> Div {
    div().text_size(u(16.)).text_color(theme::text_primary()).children(look::clock_text(chrono::Local::now()))
}

/// Title font of console mode: the console theme's while it is on, else the app's.
pub fn heading_font() -> SharedString {
    if super::active() {
        look::fonts().0.into()
    } else {
        theme::font_heading()
    }
}

/// Section caption inside a list ("Display", "Controls").
pub fn caption(text: impl Into<SharedString>) -> Div {
    div().pt(u(14.)).pb(u(4.)).px(u(22.)).text_size(u(13.)).font_weight(theme::W_BOLD).text_color(theme::text_dim()).child(text.into())
}

/// Status / info pill ("1 active", "Installed").
pub fn badge(text: impl Into<SharedString>, color: Rgba) -> Div {
    let c: Hsla = color.into();
    div()
        .flex_none()
        .px(u(10.))
        .py(u(3.))
        .rounded_full()
        .bg(c)
        .text_size(u(12.))
        .font_weight(theme::W_BOLD)
        .text_color(on_fill(color))
        .child(text.into())
}

/// Full-window dim behind an overlay (fades in).
pub fn scrim() -> AnyElement {
    motion::fade_in("scrim", div().absolute().inset_0().bg(dim(0.62)), 180)
}

/// A centred panel's entrance: fades in while rising into place.
pub fn panel_in(id: &'static str, panel: Div) -> AnyElement {
    motion::enter(id, panel.relative(), 260, 0., 18.)
}

/// Centred empty state.
pub fn empty(ic: Icon, title_text: impl Into<SharedString>, body: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(u(10.))
        .py(u(60.))
        .child(icon(ic, u(40.), theme::text_dim()))
        .child(title(title_text, 22.))
        .child(body_text(body))
}

/// Centred modal panel over a dim (sheets, console dialogs).
pub fn modal(heading: impl Into<SharedString>, width: f32, body: impl IntoElement) -> Div {
    // Nothing under the dim takes clicks; a click on the dim goes back.
    div().absolute().inset_0().occlude().on_pads([Pad::B]).child(scrim()).child(
        div().absolute().inset_0().flex().items_center().justify_center().pb(u(60.)).child(panel_in(
            "modal-panel",
            div()
                .w(u(width))
                .max_w(relative(0.94))
                .max_h(relative(0.86))
                .flex()
                .flex_col()
                .gap(u(14.))
                .p(u(26.))
                .rounded(u(24.))
                .bg(theme::console_sidebar())
                .border_1()
                .border_color(ink(0.1))
                .shadow(shadow(0.5, 18., 48.))
                .eats_clicks()
                .child(title(heading, 26.))
                .child(div().flex().flex_col().flex_1().min_h_0().gap(u(14.)).child(body)),
        )),
    )
}

/// Draws `child` over the whole window (inside its frame, `ui::content_bounds`),
/// whatever the caller's bounds (for overlays of views embedded in a smaller
/// area, like a settings panel).
pub fn window_layer(window: &Window, child: impl IntoElement) -> AnyElement {
    let area = crate::ui::content_bounds(window);
    deferred(anchored().position(area.origin).child(div().relative().w(area.size.width).h(area.size.height).occlude().child(child)))
        .with_priority(5)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    // Explicit imports: `use super::*` would bring in gpui's `test` macro and shadow `#[test]`.
    use super::{fit_row, mark, Face, Mark};
    use crate::console::Btn;
    use heronite_data::console_theme::Glyphs;

    #[test]
    fn a_row_that_fits_shows_whole_and_a_long_one_keeps_the_active_item() {
        let w = [100.; 8];
        // 8 × 100 + 7 × 10 = 870: all of it in 900.
        assert_eq!(fit_row(&w, 10., 7, 900.), (0, 8));
        // In 330: three from the start while the active one is among them.
        assert_eq!(fit_row(&w, 10., 1, 330.), (0, 3));
        // Further on: the active one, the next, and one before.
        assert_eq!(fit_row(&w, 10., 5, 330.), (4, 7));
        // The last one: as many before it as fit.
        assert_eq!(fit_row(&w, 10., 7, 330.), (5, 8));
        // Too narrow for even one: the active one alone.
        assert_eq!(fit_row(&w, 10., 4, 50.), (4, 5));
        assert_eq!(fit_row(&[], 10., 0, 50.), (0, 0));
    }

    #[test]
    fn each_controller_family_marks_its_buttons() {
        use Face::*;
        use Glyphs::*;
        use Mark::*;
        for (glyphs, btn, swapped, want) in [
            // Xbox and Deck name the buttons by letter.
            (Xbox, Btn::A, false, Letter("A", South)),
            (Deck, Btn::Y, false, Letter("Y", North)),
            (Xbox, Btn::Bumpers, false, Pair("LB", "RB")),
            (Deck, Btn::LB, false, Cap("L1")),
            (Deck, Btn::Start, false, Menu),
            // Nintendo's labels follow the positions: confirm is the south button, which it calls B.
            (Nintendo, Btn::A, false, Letter("B", South)),
            (Nintendo, Btn::B, false, Letter("A", East)),
            (Nintendo, Btn::X, false, Letter("Y", West)),
            (Nintendo, Btn::Y, false, Letter("X", North)),
            (Nintendo, Btn::LT, false, Cap("ZL")),
            (Nintendo, Btn::Start, false, Cap("+")),
            // PlayStation draws symbols and names L1 / R1.
            (PlayStation, Btn::A, false, Shape(South)),
            (PlayStation, Btn::B, false, Shape(East)),
            (PlayStation, Btn::RB, false, Cap("R1")),
            (PlayStation, Btn::Start, false, Cap("Options")),
            // Swapping A and B moves confirm to the east button; X and Y stay where they are.
            (Xbox, Btn::A, true, Letter("B", East)),
            (Xbox, Btn::B, true, Letter("A", South)),
            (Nintendo, Btn::A, true, Letter("A", East)),
            (PlayStation, Btn::A, true, Shape(East)),
            (Xbox, Btn::X, true, Letter("X", West)),
        ] {
            assert_eq!(mark(glyphs, btn, swapped), want, "{glyphs:?} {btn:?} swapped: {swapped}");
        }
    }
}
