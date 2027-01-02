use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::art::CoverOrigin;
use heronite_data::console_theme::{
    CarouselStyle, HeroTitle, KeptFilters, Layout, TabBar, TabSpec, TileShape, TileSize, CAROUSEL_INSTALLED, SORT_SERIES_RELEASE,
};
use heronite_data::cover_family::CoverFamily;
use heronite_data::{CollectionGame, SortMode};
use heronite_i18n::{n_, tr};
use heronite_images::{Variant, REFLECTION_PART};

use super::super::super::CollectionView;
use super::super::hero::{fitted_title, played_time, HeroSize};
use super::super::tile;
use super::grid::{game_letter, jump_letter};
use crate::collection::data::played_ago;
use crate::collection::whole_cover;
use crate::console::kit::{self, u};
use crate::console::look::{self, case_size, CASE_FRAME, CASE_STRIP};
use crate::console::motion;
use crate::console::order::main_sort;
use crate::console::pointer::{self, Clickable};
use crate::console::{hint, Btn, Hint, Pad};
use crate::icons::Icon;
use crate::theme;

/// The pills by id (what `KeptFilters::carousel` keeps), and the order they show in.
const FILTERS: [&str; 4] = [n_!("All"), n_!("Installed"), n_!("Favourites"), n_!("Playing")];
const ORDER: [usize; 4] = [CAROUSEL_INSTALLED, 0, 2, 3];

fn letter_sort(spec: &TabSpec, kept: &KeptFilters) -> Option<usize> {
    if kept.series_in(spec) {
        Some(SORT_SERIES_RELEASE)
    } else {
        (main_sort(spec) == SortMode::Title).then_some(0)
    }
}

/// Where pill `id` shows in the row.
fn place_of(id: usize) -> usize {
    ORDER.iter().position(|&x| x == id).unwrap_or(0)
}

pub(crate) fn pill_for(show: usize, favourites: bool) -> Option<usize> {
    match (show, favourites) {
        (0, false) => Some(0),
        (1, false) => Some(1),
        (0, true) => Some(2),
        _ => None,
    }
}

pub(crate) fn show_for(pill: usize) -> Option<(usize, bool)> {
    match pill {
        0 => Some((0, false)),
        1 => Some((1, false)),
        2 => Some((0, true)),
        _ => None,
    }
}

/// Covers drawn on each side of the middle one.
const REACH: usize = 5;
/// How the covers move when the focus does: a touch under critical damping.
const TURN: SpringConfig = SpringConfig::new(280., 31., 1.);

const SCALE: [f32; 6] = [1., 0.8, 0.66, 0.56, 0.48, 0.42];
const OPACITY: [f32; 6] = [1., 0.94, 0.74, 0.48, 0.2, 0.];
const SHADE: [f32; 6] = [0., 0.3, 0.44, 0.54, 0.6, 0.64];
/// Space between two covers, in widths of the middle one.
const GAP: f32 = 0.08;
const OFFSET: [f32; 6] = {
    let mut o = [0.; 6];
    let mut i = 1;
    while i < 6 {
        o[i] = o[i - 1] + (SCALE[i - 1] + SCALE[i]) / 2. + GAP;
        i += 1;
    }
    o
};
const ANCHOR: f32 = 0.78;

/// The arc (`carouselStyle: arc`): a cover flow.
const ARC_REACH: usize = 11;
const ARC_SCALE: [f32; 12] = [1., 0.74, 0.6, 0.52, 0.47, 0.43, 0.4, 0.38, 0.36, 0.345, 0.33, 0.32];
const ARC_WIDTH: [f32; 12] = [1., 0.7, 0.42, 0.26, 0.18, 0.14, 0.12, 0.105, 0.095, 0.085, 0.08, 0.075];
const ARC_OPACITY: [f32; 12] = [1., 1., 1., 1., 1., 1., 1., 1., 1., 0.9, 0.6, 0.];
const ARC_SHADE: [f32; 12] = [0., 0.06, 0.12, 0.18, 0.23, 0.28, 0.32, 0.36, 0.4, 0.44, 0.48, 0.52];
const ARC_TUCK: f32 = 0.01;
/// The centre of each place: every cover right beside the nearer one.
const ARC_OFFSET: [f32; 12] = {
    let mut o = [0.; 12];
    let mut i = 1;
    while i < 12 {
        o[i] = o[i - 1] + (ARC_WIDTH[i - 1] + ARC_WIDTH[i]) / 2. - ARC_TUCK;
        i += 1;
    }
    o
};
const ARC_ANCHOR: f32 = 0.26;
const ARC_MAX_W: f32 = 0.19;
const ARC_EDGE: f32 = 0.34;
/// Opacity of the arc's reflections: a glossy floor.
const ARC_FLOOR: f32 = 0.62;
/// The title plate under the arc's focused cover, design px.
const PLATE_H: f32 = 62.;
const PLATE_GAP: f32 = 14.;
const FLOOR: f32 = 0.3;
const FLOOR_ROOM: f32 = 0.14;
/// Design px the filters take above the covers.
const PILLS_H: f32 = 58.;
const NAME_H: f32 = 40.;
const LOGO_H: f32 = 72.;
const FACTS_H: f32 = 46.;
const PLACE_H: f32 = 30.;
const INFO_GAP: f32 = 10.;
const INFO_PAD: f32 = 16.;
/// The fan out of the covers, and how long a jump's letter shows.
const FAN_MS: u64 = 640;
const LETTER_MS: u64 = 950;
/// Width of the line that shows the place in the list, design px.
const TRACK: f32 = 180.;
const SLIDE: f32 = 26.;
const PLACE_FROM: f32 = 0.35;

#[derive(Default)]
pub(crate) struct Nav {
    filter: usize,
    index: usize,
    pills: bool,
    from: f32,
    /// LT / RT jumps so far (each shows its letter).
    jumps: u64,
    /// When the covers fanned out last (`None`: they fan out on the next frame).
    shown: Option<Instant>,
    /// A press ended the fan: the covers are in place.
    fan_done: bool,
}

impl Nav {
    pub(crate) fn from_kept(k: &KeptFilters) -> Self {
        Self { filter: if k.carousel < FILTERS.len() { k.carousel } else { CAROUSEL_INSTALLED }, ..Self::default() }
    }

    /// The pill (its id in `FILTERS`).
    pub(crate) fn filter(&self) -> usize {
        self.filter
    }

    fn on_pills(&self, n: usize, loaded: bool) -> bool {
        self.pills || (n == 0 && loaded)
    }

    fn fan_progress(&self, elapsed: Duration) -> f32 {
        if self.fan_done {
            return 1.;
        }
        let t = (elapsed.as_secs_f32() * 1000. / FAN_MS as f32).clamp(0., 1.);
        1. - (1. - t).powi(5)
    }

    fn end_fan(&mut self) {
        self.fan_done = true;
    }

    /// A new filter, the focus on `index`; the covers fan out again.
    fn set_filter(&mut self, filter: usize, index: usize) {
        self.filter = filter;
        self.index = index;
        self.from = 0.;
        self.shown = None;
        self.fan_done = false;
    }
}

/// `table` between its entries for a (fractional) distance `a` from the middle.
fn at<const N: usize>(table: &[f32; N], a: f32) -> f32 {
    let a = a.clamp(0., (N - 1) as f32);
    let i = (a.floor() as usize).min(N - 2);
    table[i] + (table[i + 1] - table[i]) * (a - i as f32)
}

/// The pose of a cover `d` places from the middle.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Pose {
    /// Its height, in heights of the middle cover.
    scale: f32,
    width: f32,
    /// In widths of the middle cover, with the side of `d`.
    offset: f32,
    opacity: f32,
    shade: f32,
}

fn pose(d: f32, style: CarouselStyle) -> Pose {
    let a = d.abs();
    match style {
        CarouselStyle::Flat => {
            let scale = at(&SCALE, a);
            Pose { scale, width: scale, offset: at(&OFFSET, a) * d.signum(), opacity: at(&OPACITY, a), shade: at(&SHADE, a) }
        }
        CarouselStyle::Arc => {
            let a = a.min(ARC_REACH as f32);
            Pose {
                scale: at(&ARC_SCALE, a),
                width: at(&ARC_WIDTH, a),
                offset: at(&ARC_OFFSET, a) * d.signum(),
                opacity: at(&ARC_OPACITY, a),
                shade: at(&ARC_SHADE, a),
            }
        }
    }
}

fn reach_and_anchor(style: CarouselStyle) -> (usize, f32) {
    match style {
        CarouselStyle::Flat => (REACH, ANCHOR),
        CarouselStyle::Arc => (ARC_REACH, ARC_ANCHOR),
    }
}

fn title_plate(id: SharedString, name: impl Into<SharedString>, index: usize, n: usize, from: f32, w: f32) -> Div {
    let text = div()
        .relative()
        .flex()
        .flex_col()
        .items_center()
        .gap(u(1.))
        .child(
            div()
                .max_w(u(w - 40.))
                .truncate()
                .font_family(kit::heading_font())
                .font_weight(theme::W_500)
                .text_size(u(22.))
                .line_height(u(27.))
                .text_color(rgb(0x2a2d31))
                .child(name.into()),
        )
        .child(div().text_size(u(13.5)).line_height(u(17.)).text_color(rgb(0x4a4f57)).child(tr!(
            "{index} of {total}",
            index = index + 1,
            total = n
        )));
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(u(PLATE_H))
        .w(u(w))
        .px(u(20.))
        .rounded(u(10.))
        .bg(linear_gradient(180., linear_color_stop(rgb(0xf4f5f7), 0.), linear_color_stop(rgb(0xb4b8be), 0.55)))
        .border_1()
        .border_color(rgba(0xffffffb3))
        .shadow(kit::shadow(0.45, 6., 18.))
        .child(motion::reveal(id, text, motion::NAME_HOLD, motion::NAME_FADE, SLIDE * 0.6 * from, 0.))
}

fn cover_size(shape: TileShape, size: TileSize, aspect: f32, max_w: f32, max_h: f32) -> (f32, f32) {
    let base = match size {
        TileSize::Small => 190.,
        TileSize::Medium => 230.,
        TileSize::Large => 270.,
        TileSize::Huge => 300.,
    };
    let (mut w, ratio): (f32, f32) = match shape {
        TileShape::Portrait => (base, aspect),
        TileShape::Square => (base, 1.),
        TileShape::Landscape => (base * 1.7, 9. / 16.),
    };
    w = w.min(max_w).min(max_h / ratio).max(1.);
    (w, w * ratio)
}

fn turn<E: IntoElement + 'static>(id: impl Into<ElementId>, el: E, target: f32, build: impl FnOnce(E, f32) -> E + 'static) -> AnyElement {
    if !motion::on() {
        return build(el, target).into_any_element();
    }
    el.with_spring(id, SpringAnimation::new(TURN).to(target).with_epsilon(0.003), build).into_any_element()
}

fn filter_pills(tab: usize, filter: usize, focused: bool) -> AnyElement {
    let row = div().flex_none().flex().justify_center().gap(u(6.)).pt(u(6.)).children(ORDER.iter().enumerate().map(|(j, &id)| {
        let label = FILTERS[id];
        let (on, current) = (focused && id == filter, id == filter);
        // A click: ↑ to the pills, then ← → to this one.
        let mut pads = if focused { Vec::new() } else { vec![Pad::Up] };
        pads.extend(pointer::along(place_of(filter), j, Pad::Left, Pad::Right));
        kit::row_base(on)
            .on_pads(pads)
            .min_h(u(36.))
            .px(u(18.))
            .when(!on && current, |d| d.bg(kit::ink(0.14)).text_color(kit::strong()))
            .when(!current, |d| d.text_color(theme::text_muted()))
            .child(div().text_size(u(15.)).font_weight(if current { theme::W_BOLD } else { theme::W_REGULAR }).child(tr(label)))
    }));
    motion::spring(SharedString::from(format!("cr-pills-{tab}")), row, motion::SOFT, focused, |d, k| d.opacity(0.62 + 0.38 * k))
}

fn bar_pills(filter: usize, focused: bool, room: Option<f32>) -> Div {
    let at = place_of(filter);
    let (first, last) = room.map_or((0, ORDER.len()), |w| {
        let widths = ORDER.map(|id| kit::text_w(tr(FILTERS[id]).chars().count(), 14.5) + 30.);
        kit::fit_row(&widths, 4., at, w - 84.)
    });
    let row = div()
        .flex()
        .items_center()
        .gap(u(4.))
        .child(kit::glyph(Btn::LB).mr(u(10.)).on_pads([Pad::LB]))
        .children(ORDER.iter().enumerate().take(last).skip(first).map(|(j, &id)| {
            let on = id == filter;
            let label = tr(FILTERS[id]);
            let pill = div().relative().on_pads(pointer::along(at, j, Pad::LB, Pad::RB));
            motion::spring(SharedString::from(format!("cr-bar-pill-{id}")), pill, motion::SOFT, on, move |d, k| {
                let k = k.clamp(0., 1.);
                let fill: Hsla = theme::console_focus().into();
                let gap = u(3.5);
                d.child(div().absolute().inset_0().rounded_full().bg(Hsla { a: fill.a * k, ..fill }))
                    .when(on && focused, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(-gap)
                                .bottom(-gap)
                                .left(-gap)
                                .right(-gap)
                                .rounded_full()
                                .border(u(2.))
                                .border_color(Hsla { a: 0.85, ..fill }),
                        )
                    })
                    .child(
                        div()
                            .relative()
                            .px(u(15.))
                            .py(u(5.))
                            .text_size(u(14.5))
                            .font_weight(if on { theme::W_BOLD } else { theme::W_REGULAR })
                            .text_color(motion::mix(theme::text_muted(), theme::console_on_focus(), k))
                            .whitespace_nowrap()
                            .child(label),
                    )
            })
        }))
        .child(kit::glyph(Btn::RB).ml(u(10.)).on_pads([Pad::RB]));
    div().absolute().inset_0().flex().items_center().justify_center().child(row)
}

/// One fact under the name: a small label over its value.
fn fact(label: &str, value: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(u(3.))
        .child(div().text_size(u(10.)).font_weight(theme::W_BOLD).text_color(theme::text_muted()).child(label.to_uppercase()))
        .child(value.h(u(21.)).flex().items_center().gap(u(7.)).text_size(u(15.5)).font_weight(theme::W_BOLD).text_color(kit::strong()))
}

/// A thin bar between two facts.
fn divider() -> Div {
    div().flex_none().w(px(1.)).h(u(28.)).mx(u(22.)).bg(kit::ink(0.2))
}

fn place(tab: usize, letter: Option<char>, index: usize, n: usize) -> Div {
    let k = kit::scale();
    let mark = (TRACK / n as f32).clamp(12., 44.);
    let at = if n > 1 { index as f32 / (n - 1) as f32 } else { 0. };
    let line = div().relative().flex_none().w(u(TRACK)).h(u(4.)).rounded_full().bg(kit::ink(0.14)).child(turn(
        SharedString::from(format!("cr-place-{tab}")),
        div().absolute().top_0().h_full().w(u(mark)).rounded_full().bg(kit::strong()),
        at,
        move |el, at| el.left(px((TRACK - mark) * k * at)),
    ));
    // Both sides as wide, so the line stays in the middle.
    let side = |w: f32| div().flex_none().w(u(w)).whitespace_nowrap();
    div()
        .flex()
        .items_center()
        .gap(u(14.))
        .text_size(u(13.5))
        .child(
            side(96.)
                .flex()
                .justify_end()
                .font_weight(theme::W_BOLD)
                .text_color(theme::text_muted())
                .children(letter.map(|c| c.to_string())),
        )
        .child(line)
        .child(side(96.).text_color(theme::text_dim()).child(tr!("{index} of {total}", index = index + 1, total = n)))
}

/// The letter of a jump, large over the covers; it fades away.
fn letter_flash(id: SharedString, letter: char) -> AnyElement {
    let card = div()
        .flex()
        .items_center()
        .justify_center()
        .size(u(128.))
        .rounded(u(30.))
        .bg(kit::shade(0.55))
        .border_1()
        .border_color(kit::ink(0.12))
        .shadow(kit::shadow(0.4, 12., 40.))
        .font_family(kit::heading_font())
        .font_weight(theme::W_BOLD)
        .text_size(u(68.))
        .text_color(kit::strong())
        .child(letter.to_string());
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(card)
        .with_animation(id, Animation::new(Duration::from_millis(LETTER_MS)), |d, t| {
            // In quickly, a moment still, then out.
            let o = if t < 0.12 { t / 0.12 } else { 1. - ((t - 0.12) / 0.88).powi(3) };
            d.opacity(o)
        })
        .into_any_element()
}

impl CollectionView {
    pub(super) fn carousel_pills_in_bar(&self) -> bool {
        let theme = look::theme();
        theme.tabs.len() < 2 && theme.interface.tab_bar != TabBar::Title && theme.layouts.carousel_style == CarouselStyle::Flat
    }

    pub(super) fn carousel_bar_pills(&self, tab: usize, room: Option<f32>) -> Div {
        let nav = self.console.tab_navs.get(tab).map(|n| &n.carousel);
        let filter = nav.map_or(CAROUSEL_INSTALLED, |n| n.filter.min(FILTERS.len() - 1));
        bar_pills(filter, nav.is_some_and(|n| n.pills), room)
    }

    fn carousel_facts(&self, g: &CollectionGame) -> Div {
        let dash = || "\u{2014}".to_string();
        let played = played_time(g).unwrap_or_else(dash);
        let last = self.console_last_played(g).as_deref().and_then(played_ago).unwrap_or_else(|| tr!("Never").to_string());
        let mut row = div()
            .flex()
            .items_center()
            .child(fact(tr!("Playtime"), div().child(played)))
            .child(divider())
            .child(fact(tr!("Last played"), div().child(last)))
            .child(divider())
            .child(fact(tr!("Platform"), div().child(self.console_origin(g))));
        if let Some((name, colour)) = self.console_status(g) {
            let dot = div().flex_none().size(u(8.)).rounded_full().bg(kit::tint(colour));
            row = row.child(divider()).child(fact(tr!("Status"), div().child(dot).child(name)));
        }
        row
    }

    /// The empty carousel: what the pill has none of, and LB / RB for the others.
    fn carousel_empty(&self, filter: usize) -> Div {
        let title = match filter {
            0 => tr!("No games yet"),
            CAROUSEL_INSTALLED => tr!("No installed games"),
            2 => tr!("No favourites yet"),
            _ => tr!("Nothing being played"),
        };
        let keys = look::glyphs() == heronite_data::console_theme::Glyphs::Keyboard;
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(u(14.))
            .child(crate::ui::icon(Icon::GridView, u(40.), theme::text_dim()))
            .child(kit::title(title, 24.))
            .when(look::theme().tabs.len() < 2, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(8.))
                        .text_size(u(14.))
                        .text_color(theme::text_muted())
                        .child(kit::clickable_glyph(Btn::Bumpers, keys))
                        .child(tr!("Another filter")),
                )
            })
    }

    fn pill_to_results(&mut self, pill: usize) {
        let theme = look::theme();
        if theme.tabs.iter().any(|t| t.layout == Layout::Grid) {
            return;
        }
        let Some((show, favourites)) = show_for(pill) else { return };
        let results = theme.tabs.len();
        let nav = &mut self.tab_nav(results).grid;
        let before = (nav.filters.show, nav.filters.favourites);
        if before == (show, favourites) {
            return;
        }
        (nav.filters.show, nav.filters.favourites) = (show, favourites);
        nav.index = 0;
        nav.restart = true;
        self.keep_grid_filters(results, before);
    }

    pub(super) fn move_carousel_pill(&mut self, tab: usize, spec: &TabSpec, pill: usize) {
        let (filter, index) = {
            let nav = &self.tab_nav(tab).carousel;
            (nav.filter.min(FILTERS.len() - 1), nav.index)
        };
        if filter == pill {
            return;
        }
        let all = self.carousel_keys(spec, filter);
        let keep = all.get(index.min(all.len().saturating_sub(1))).cloned();
        let at = keep.and_then(|k| self.carousel_keys(spec, pill).iter().position(|x| *x == k)).unwrap_or(0);
        self.tab_nav(tab).carousel.set_filter(pill, at);
    }

    /// The games of the tab that pass pill `filter`.
    fn carousel_keys(&self, spec: &TabSpec, filter: usize) -> Arc<[SharedString]> {
        // Running games can change independently of the library.
        match filter {
            0 => self.main_row(spec),
            3 => self.carousel_games(spec, filter).into(),
            _ => self.cached_row(spec, filter, || self.carousel_games(spec, filter)),
        }
    }

    fn carousel_games(&self, spec: &TabSpec, filter: usize) -> Vec<SharedString> {
        let Some(lib) = self.lib.as_ref() else { return Vec::new() };
        let playing = |g: &CollectionGame| {
            self.playing.contains_key(&g.app_name)
                || lib.statuses.iter().any(|s| s.id == g.status_id && matches!(s.slug.as_str(), "playing" | "endless"))
        };
        // Every copy, then each game once by a copy the pill keeps.
        let games = self.console_copies(spec.source.as_str());
        let picked: Vec<&CollectionGame> = games
            .iter()
            .map(|g| g.as_ref())
            .filter(|g| match filter {
                1 => g.installed,
                2 => g.favourite,
                3 => playing(g),
                _ => true,
            })
            .collect();
        super::ordered_row(spec, self.collapse_copies(lib, picked), &self.console.kept_filters, &self.organize())
    }

    /// Use the same initials for the rail and LT/RT, looking up the tab's order once.
    fn carousel_letter(&self, key: &SharedString, sort: usize) -> char {
        self.lib.as_ref().and_then(|l| l.get(key)).map_or('#', |g| game_letter(g, sort))
    }

    fn carousel_floor(&mut self, key: &SharedString, family: CoverFamily, pw: u32, ph: u32, priority: i32) -> Option<ImageSource> {
        let id: SharedString = format!("cr:{key}:{}:{pw}x{ph}", family.id()).into();
        let art = &self.art;
        self.images.get_or_request(&id, || art.family(family, key, key), pw, ph, Variant::Reflection, priority).map(ImageSource::Render)
    }

    pub(super) fn render_carousel(&mut self, tab: usize, spec: &TabSpec, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = look::theme();
        let filter = self.tab_nav(tab).carousel.filter.min(FILTERS.len() - 1);
        let all = self.carousel_keys(spec, filter);
        let n = all.len();
        let loaded = self.lib.is_some();
        let initials = letter_sort(spec, &self.console.kept_filters);
        let tab_nav = self.tab_nav(tab);
        if let Some(i) = tab_nav.sorted_position(&all, tab_nav.carousel.index) {
            tab_nav.carousel.index = i;
        }
        let nav = &mut tab_nav.carousel;
        if initials.is_none() {
            nav.jumps = 0;
        }
        nav.index = nav.index.min(n.saturating_sub(1));
        let shown = *nav.shown.get_or_insert_with(Instant::now);
        // Nothing to turn: the filters have the focus (worked out, not kept:
        // the list is empty for a moment while the library loads).
        let pills_focus = nav.on_pills(n, loaded);
        let (index, from, jumps) = (nav.index, nav.from, nav.jumps);
        // How far the covers have fanned out (1: in place); a press ends it.
        let fan_k = if motion::on() && !motion::reduced() { nav.fan_progress(shown.elapsed()) } else { 1. };
        if fan_k < 1. {
            window.request_animation_frame();
        }
        let focused = all.get(index).cloned();
        self.console_focus_game(focused.clone(), cx);

        // In the top bar with a single tab, else a row above the covers.
        let style = theme.layouts.carousel_style;
        let arc = style == CarouselStyle::Arc;
        let in_bar = self.carousel_pills_in_bar();
        let pills = (!in_bar && (!arc || pills_focus)).then(|| filter_pills(tab, filter, pills_focus));
        let pills_h = if in_bar || arc { 0. } else { PILLS_H };
        let Some(focused) = focused else {
            let empty = motion::fade_in(SharedString::from(format!("cr-empty-{tab}-{filter}")), self.carousel_empty(filter), 260);
            return div()
                .flex()
                .flex_col()
                .size_full()
                .children(pills)
                .child(div().flex_1().flex().items_center().justify_center().pb(u(60.)).child(empty))
                .into_any_element();
        };

        let k = kit::scale();
        let viewport = crate::ui::content_size(window);
        let (vw, dpr) = (f32::from(viewport.width), window.scale_factor());
        let info_h = if arc {
            PLATE_GAP + PLATE_H + INFO_PAD
        } else {
            (if theme.hero.title == HeroTitle::Logo { LOGO_H } else { NAME_H })
                + if theme.hero.facts { FACTS_H + INFO_GAP } else { 0. }
                + INFO_GAP
                + PLACE_H
                + INFO_PAD
        };
        let room = (super::body_height(window, self.hints_visible()) - pills_h - info_h) / (1. + FLOOR_ROOM);
        let max_w = vw / k * if arc { ARC_MAX_W } else { 0.42 };
        let (cw, ch) = cover_size(theme.tiles.shape, theme.tiles.size, self.cover_aspect, max_w, room);
        let (reach, anchor) = reach_and_anchor(style);
        let (cwp, chp) = (cw * k, ch * k);
        let whole = theme.tiles.whole_covers();
        let radius = look::tile_radius() * k;
        let grey = theme.tiles.grey_uninstalled;
        let reflect = theme.layouts.carousel_reflect;
        let centre = vw / 2.;
        // The arc's covers in cases (`tiles.header`): a frame of the focus
        // colour with the store's name on its strip.
        let case = arc && theme.tiles.header;
        // The art's corners: those of the cover, or of the art inside its case.
        let art_r = if case { 2. * k } else { radius };
        let accent: Hsla = theme::console_focus().into();

        // Far covers first, so the near ones paint over them.
        let mut order: Vec<usize> = (index.saturating_sub(reach)..=(index + reach).min(n - 1)).collect();
        order.sort_by_key(|i| std::cmp::Reverse(i.abs_diff(index)));
        let mut stage = div().relative().flex_none().w_full().h(px(chp * (1. + FLOOR_ROOM)));
        for i in order {
            let key = all[i].clone();
            let Some(g) = self.lib.as_ref().and_then(|l| l.get(&key)).cloned() else { continue };
            let near = i.abs_diff(index);
            let priority = if near == 0 { 200 } else { 90 - 10 * near as i32 };
            let d = i as f32 - index as f32;
            let p = pose(d, style);
            let x = centre + p.offset * cwp * fan_k;
            let half = p.width * cwp / 2.;
            let art = |this: &mut Self| this.console_shaped_art(&key, theme.tiles.shape, cw, ch, priority, window);
            let pick = if p.opacity > 0. && x + half > 0. && x - half < vw { art(self) } else { self.preload_cover(art) };
            let src = pick.src;
            // Fit before turning: the case and its reflection keep the same proportions as the box.
            let (face_w, face_h) = whole_cover::frame_size(src.as_ref(), cwp, chp, whole);
            let floor = if reflect && (arc || near <= 3) && src.is_some() {
                let family = if pick.origin == CoverOrigin::Tall { CoverFamily::Tall } else { theme.tiles.shape.family() };
                let (pw, ph) = ((face_w * dpr).round().max(1.) as u32, (face_h * dpr).round().max(1.) as u32);
                self.carousel_floor(&key, family, pw, ph, priority - 30)
            } else {
                None
            };
            let fitted_case = whole && case && src.is_some();
            let (face_w, face_h) = if fitted_case { case_size(face_w / face_h, cwp, chp) } else { (face_w, face_h) };
            // The arc marks the focus by its size and its plate.
            let ring = i == index && !pills_focus && !arc;
            let store = case.then(|| self.console_origin(&g).to_uppercase());
            let grey = grey && !g.installed;
            let title = g.title.clone();
            let categories = self.console_categories(&key);
            let copies = self.console_copies_corner(&key);
            // A click: ↓ from the pills, ← → to the cover; A on the focused one.
            let mut pads = if pills_focus { vec![Pad::Down] } else { Vec::new() };
            pads.extend(pointer::along(index, i, Pad::Left, Pad::Right));
            let pads = if pills_focus { pads } else { pointer::focus_or_activate(pads) };
            let cover = turn(SharedString::from(format!("cr-{tab}-{key}")), div().absolute().on_pads(pads), d, move |el, d| {
                let p = pose(d, style);
                let (w, h) = (face_w * p.width, face_h * p.scale);
                let top = (chp - h) * anchor;
                let near = (1. - d.abs()).clamp(0., 1.);
                // The arc squeezes the art of a turned cover rather than crop it.
                let fit = if arc {
                    ObjectFit::Fill
                } else if whole {
                    ObjectFit::Contain
                } else {
                    ObjectFit::Cover
                };
                // Turned away from the light: the side cover's outer edge darkens.
                let edge = (arc && d.abs() > 0.01).then(|| {
                    let dark = Hsla { h: 0., s: 0., l: 0., a: ARC_EDGE * d.abs().min(1.) };
                    let clear = Hsla { a: 0., ..dark };
                    let angle = if d > 0. { 90. } else { 270. };
                    div().absolute().inset_0().rounded(px(art_r)).bg(linear_gradient(
                        angle,
                        linear_color_stop(clear, 0.15),
                        linear_color_stop(dark, 1.),
                    ))
                });
                let face = div()
                    .relative()
                    .size_full()
                    .rounded(px(radius))
                    .overflow_hidden()
                    .bg(kit::ink(0.08))
                    .shadow(kit::shadow(0.4 + 0.2 * near, 10. + 12. * near, 24. + 24. * near))
                    .child(match src {
                        Some(s) => img(s).size_full().rounded(px(art_r)).object_fit(fit).grayscale(grey).into_any_element(),
                        None => div()
                            .size_full()
                            .flex()
                            .items_end()
                            .p(px(12. * k * p.scale))
                            .text_size(px(16. * k * p.scale))
                            .font_weight(theme::W_BOLD)
                            .text_color(theme::text_primary())
                            .child(title)
                            .into_any_element(),
                    })
                    .children(categories.as_ref().and_then(|(style, list)| {
                        crate::collection::category_badges::overlay(*style, list, tile::category_area(face_w / k, k * p.scale, dpr), false)
                    }))
                    .children(copies.map(|c| tile::copies_corner_at(c, k * p.scale)))
                    .children(edge)
                    // A case darkens as a whole, below.
                    .when(p.shade > 0.005 && !case, |f| f.child(div().absolute().inset_0().rounded(px(radius)).bg(kit::dim(p.shade))));
                // In its case: the art inside a frame of the focus colour, the
                // store's name on the strip along its top.
                let face = match store {
                    Some(name) => {
                        let strip = h * CASE_STRIP;
                        let frame = if fitted_case { h * CASE_FRAME } else { (h * CASE_FRAME).max(1.5) };
                        let side = if fitted_case { face_h * CASE_FRAME * p.width } else { frame };
                        // The strip in the focus colour, the frame below it deeper.
                        let deep = Hsla { l: accent.l * 0.7, ..accent };
                        let label = (w > 70. * k).then(|| {
                            div()
                                .absolute()
                                .top_0()
                                .left(px(frame * 2.))
                                .right(px(frame * 2.))
                                .h(px(strip))
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .text_size(px((strip * 0.56).max(6.)))
                                .font_weight(theme::W_BOLD)
                                .text_color(Hsla { h: 0., s: 0., l: 1., a: 0.94 })
                                .child(div().truncate().child(name))
                        });
                        div()
                            .relative()
                            .size_full()
                            .pt(px(strip))
                            .px(px(side))
                            .pb(px(frame))
                            .rounded(px(radius.max(3. * k)))
                            .bg(linear_gradient(180., linear_color_stop(accent, CASE_STRIP), linear_color_stop(deep, CASE_STRIP + 0.08)))
                            .shadow(kit::shadow(0.4 + 0.2 * near, 10. + 12. * near, 24. + 24. * near))
                            .children(label)
                            .child(face.rounded(px(2. * k)).shadow(Vec::new()))
                            .when(p.shade > 0.005, |f| {
                                f.child(div().absolute().inset_0().rounded(px(radius.max(3. * k))).bg(kit::dim(p.shade)))
                            })
                    }
                    None => face,
                };
                // A thin ring a little way out from the cover.
                let gap = 6. * k;
                let ring_colour: Hsla = theme::console_focus().into();
                // The fan: each cover slides out from behind the middle one
                // (in this same element, so its turn is never cut short).
                el.left(px(centre - w / 2. + p.offset * cwp * fan_k))
                    .top(px(top))
                    .w(px(w))
                    .h(px(h))
                    .opacity(p.opacity * fan_k)
                    .when_some(floor, |el, f| {
                        // The arc's floor is glossy: the reflection right under
                        // the cover, stronger.
                        let (gap, strength) = if arc { (3. * k, ARC_FLOOR) } else { (8. * k, FLOOR) };
                        el.child(
                            img(f)
                                .absolute()
                                .left_0()
                                .top(px(h + gap))
                                .w(px(w))
                                .h(px(h * REFLECTION_PART))
                                .object_fit(ObjectFit::Fill)
                                .rounded(px(radius))
                                .opacity(strength * (1. - p.shade)),
                        )
                    })
                    .child(face)
                    .when(ring && near > 0.01, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(-gap))
                                .left(px(-gap))
                                .right(px(-gap))
                                .bottom(px(-gap))
                                .rounded(px(radius + gap))
                                .border(px(2.5 * k))
                                .border_color(Hsla { a: near, ..ring_colour }),
                        )
                    })
            });
            stage = stage.child(cover);
        }
        let letter = initials.map(|sort| self.carousel_letter(&focused, sort));
        if let Some(letter) = letter.filter(|_| jumps > 0 && motion::on()) {
            let flash = letter_flash(SharedString::from(format!("cr-letter-{tab}-{jumps}")), letter);
            stage = stage.child(div().absolute().top_0().left_0().right_0().h(px(chp)).child(flash));
        }

        let g = self.lib.as_ref().and_then(|l| l.get(&focused)).cloned();
        // The arc: a title plate instead of the caption.
        let plate = g.as_ref().filter(|_| arc).map(|g| {
            let id = SharedString::from(format!("cr-plate-{tab}-{}", g.key));
            div().flex_none().pt(u(PLATE_GAP)).flex().justify_center().child(title_plate(
                id,
                g.title.clone(),
                index,
                n,
                from,
                (cw * 1.8).clamp(300., 680.),
            ))
        });
        let info = g.filter(|_| !arc).map(|g| {
            let logo = theme.hero.title == HeroTitle::Logo;
            let name = if logo {
                self.console_name(&g, HeroSize { title: 32., logo: (420., LOGO_H), max_w: 880., overview: 0 }, window)
            } else {
                let size = fitted_title(32., g.title.chars().count());
                kit::title(g.title.clone(), size).max_w(u(880.)).truncate().into_any_element()
            };
            let key = g.key.clone();
            let row = |h: f32| div().flex_none().h(u(h)).flex().items_center().justify_center();
            let id = |part: &str| SharedString::from(format!("cr-{part}-{tab}-{key}"));
            let name = motion::reveal(id("name"), div().relative().child(name), motion::NAME_HOLD, motion::NAME_FADE, SLIDE * from, 0.);
            let facts = theme.hero.facts.then(|| {
                row(FACTS_H).child(motion::reveal(
                    id("facts"),
                    div().relative().child(self.carousel_facts(&g)),
                    motion::REST_HOLD,
                    motion::REST_FADE,
                    0.,
                    0.,
                ))
            });
            let place = motion::reveal(
                id("place"),
                div().relative().child(place(tab, letter, index, n)),
                motion::REST_HOLD,
                motion::REST_FADE,
                0.,
                PLACE_FROM,
            );
            div()
                .relative()
                .flex()
                .flex_col()
                .items_center()
                .gap(u(INFO_GAP))
                .child(row(if logo { LOGO_H } else { NAME_H }).child(name))
                .children(facts)
                .child(row(PLACE_H).child(place))
        });
        let body = div().flex_1().min_h_0().flex().flex_col().justify_center().pb(u(INFO_PAD)).child(stage).children(info).children(plate);
        if arc {
            // The glossy dark floor the covers stand on (from a little above
            // their bottoms).
            let clear = Hsla { h: 0., s: 0., l: 0., a: 0. };
            let floor = div().absolute().bottom_0().left_0().right_0().h(relative(0.5)).bg(linear_gradient(
                180.,
                linear_color_stop(clear, 0.),
                linear_color_stop(Hsla { a: 0.55, ..clear }, 0.7),
            ));
            // The pills, while they have the focus, over the top of the arc.
            return div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .child(floor)
                .child(body)
                .children(pills.map(|p| div().absolute().top_0().left_0().right_0().child(p)))
                .into_any_element();
        }
        div().flex().flex_col().size_full().children(pills).child(body).into_any_element()
    }

    pub(super) fn carousel_pad(&mut self, tab: usize, spec: &TabSpec, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let theme = look::theme();
        let filter = self.tab_nav(tab).carousel.filter.min(FILTERS.len() - 1);
        let all = self.carousel_keys(spec, filter);
        let n = all.len();
        let loaded = self.lib.is_some();
        let (i, pills) = {
            let nav = &self.tab_nav(tab).carousel;
            (nav.index.min(n.saturating_sub(1)), nav.on_pills(n, loaded))
        };
        // A new filter: the focused game stays when it passes it.
        let next_filter = match pad {
            Pad::Left | Pad::Right if pills => {
                Some(ORDER[(place_of(filter) as isize + pad.dir()).clamp(0, ORDER.len() as isize - 1) as usize])
            }
            // With a single tab the bumpers have nothing else to do.
            Pad::LB | Pad::RB if theme.tabs.len() < 2 => Some(ORDER[super::step(place_of(filter), ORDER.len(), pad.dir(), true)]),
            _ => None,
        };
        if let Some(next) = next_filter {
            if next != filter {
                self.move_carousel_pill(tab, spec, next);
                self.keep_console_filters(|k| k.carousel = next);
                self.pill_to_results(next);
            }
            return true;
        }
        if pills {
            return match pad {
                Pad::Down | Pad::A | Pad::B => {
                    self.tab_nav(tab).carousel.pills = false;
                    true
                }
                _ => false,
            };
        }
        let letters = letter_sort(spec, &self.console.kept_filters)
            .filter(|_| matches!(pad, Pad::LT | Pad::RT))
            .map(|sort| all.iter().map(|key| self.carousel_letter(key, sort)).collect::<Vec<_>>());
        let nav = &mut self.tab_nav(tab).carousel;
        let to = match pad {
            Pad::Left | Pad::Right => super::step(i, n, pad.dir(), theme.nav.wrap),
            Pad::LT | Pad::RT => {
                if let Some(letters) = letters {
                    let j = jump_letter(&letters, i, pad == Pad::RT);
                    if j != i {
                        nav.jumps += 1;
                    }
                    j
                } else {
                    // Time and activity orders have no runs of letters. Page like Wheel.
                    super::step(i, n, 10 * pad.dir(), false)
                }
            }
            Pad::Up => {
                nav.pills = true;
                return true;
            }
            Pad::A | Pad::X => {
                if let Some(k) = all.get(i) {
                    self.console_activate(k.clone(), pad, window, cx);
                }
                return true;
            }
            Pad::Y => {
                self.open_console_filters(window, cx);
                return true;
            }
            _ => return false,
        };
        if to != i {
            nav.from = if to > i { 1. } else { -1. };
            nav.index = to;
            nav.end_fan();
        }
        true
    }

    pub(super) fn carousel_hints(&self, tab: usize, spec: &TabSpec) -> Vec<Hint> {
        if self.console.tab_navs.get(tab).is_some_and(|n| n.carousel.pills) {
            let mut h = vec![hint(Btn::LeftRight, tr!("Filter")), hint(Btn::B, tr!("Back"))];
            h.extend(self.console_tab_hints());
            return h;
        }
        let mut h = self.console_cover_hints();
        h.insert(0, hint(Btn::LeftRight, tr!("Move")));
        if letter_sort(spec, &self.console.kept_filters).is_some() {
            h.insert(h.len() - self.console_tab_hints().len(), hint(Btn::LT, tr!("Letter")));
        }
        if look::theme().tabs.len() < 2 {
            h.insert(h.len() - 1, hint(Btn::Bumpers, tr!("Filter")));
        }
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // `gpui_kit::*` above brings gpui's own `test` macro.
    use core::prelude::v1::test;

    #[test]
    fn only_alphabetical_carousels_offer_letter_jumps() {
        let mut tab = TabSpec::new("Browse", Layout::Carousel, "installed");
        let mut kept = KeptFilters::default();
        assert_eq!(letter_sort(&tab, &kept), Some(0));
        tab.sort = Some(SortMode::RecentActivity);
        assert_eq!(letter_sort(&tab, &kept), None);
        kept.set_series_in(&tab, true);
        assert_eq!(letter_sort(&tab, &kept), Some(SORT_SERIES_RELEASE));
    }

    #[test]
    fn whole_art_keeps_its_aspect_inside_an_arc_case() {
        for aspect in [2. / 3., 1., 1.4, 16. / 9.] {
            let (w, h) = case_size(aspect, 230., 345.);
            assert!(w <= 230.001 && h <= 345.001);
            let inner = (w - 2. * h * CASE_FRAME) / (h * (1. - CASE_STRIP - CASE_FRAME));
            assert!((inner - aspect).abs() < 0.001);
        }
    }

    #[test]
    fn only_a_loaded_empty_list_puts_the_focus_on_the_filters() {
        let nav = Nav::default();
        assert!(!nav.on_pills(0, false));
        assert!(nav.on_pills(0, true));
        assert!(!nav.on_pills(5, true));
        assert!(Nav { pills: true, ..Nav::default() }.on_pills(5, true));
    }

    #[test]
    fn a_press_ends_the_fan() {
        let mut nav = Nav::default();
        nav.set_filter(0, 0);
        assert_eq!(nav.fan_progress(Duration::ZERO), 0.);
        let half = nav.fan_progress(Duration::from_millis(FAN_MS / 2));
        assert!(half > 0.5 && half < 1.);
        assert_eq!(nav.fan_progress(Duration::from_millis(FAN_MS * 2)), 1.);
        nav.end_fan();
        assert_eq!(nav.fan_progress(Duration::ZERO), 1.);
        nav.set_filter(1, 0);
        assert_eq!(nav.fan_progress(Duration::ZERO), 0.);
    }

    #[test]
    fn installed_comes_first() {
        assert_eq!(ORDER.iter().map(|&id| FILTERS[id]).collect::<Vec<_>>(), ["Installed", "All", "Favourites", "Playing"]);
        for id in 0..FILTERS.len() {
            assert_eq!(ORDER[place_of(id)], id);
        }
    }
}
