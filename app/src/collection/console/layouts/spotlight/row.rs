use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::{Badges, TileShape, TileSize};
use heronite_i18n::tr;

use super::super::super::super::CollectionView;
use super::{Look, SIDE};
use crate::collection::whole_cover;
use crate::console::kit::{self, u};
use crate::console::look;
use crate::console::pointer::{self, Clickable};
use crate::console::Pad;
use crate::icons::Icon;
use crate::theme;

/// Side of an icon and of the focused one (square, medium covers), design px.
const ICON: f32 = 120.;
const ICON_ON: f32 = 148.;
const GAP: f32 = 16.;
/// Room above the icons (for the focus ring and its glow), design px.
const PAD: f32 = 12.;
/// The name beside the focused icon: its size, the space before it and its widest, design px.
const NAME: f32 = 17.;
const NAME_GAP: f32 = 14.;
const NAME_MAX: f32 = 560.;
/// Icons kept in sight before the focused one.
const LEAD: f32 = 2.;
/// The focus ring: how far out from the icon and how thick, design px.
const RING_GAP: f32 = 5.;
const RING: f32 = 2.5;

pub(super) fn icon_sizes(cover_aspect: f32) -> ((f32, f32), (f32, f32)) {
    let t = look::theme();
    let k = match t.tiles.size {
        TileSize::Small => 0.85,
        TileSize::Medium => 1.,
        TileSize::Large => 1.2,
        TileSize::Huge => 1.4,
    };
    let dims = |side: f32| match t.tiles.shape {
        TileShape::Square => (side, side),
        TileShape::Portrait => (side * 0.8, side * 0.8 * cover_aspect),
        TileShape::Landscape => (side * 1.6, side * 1.6 * 9. / 16.),
    };
    (dims(ICON * k), dims(ICON_ON * k))
}

pub(super) fn row_height(on: (f32, f32)) -> f32 {
    PAD + on.1 + PAD
}

/// Where an icon sits and how large, design px from the focused icon's place.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Place {
    x: f32,
    w: f32,
    h: f32,
    opacity: f32,
}

fn place(d: f32, off: (f32, f32), on: (f32, f32), lead: f32) -> Place {
    let k = d.abs().min(1.);
    let (w, h) = (on.0 + (off.0 - on.0) * k, on.1 + (off.1 - on.1) * k);
    let x = if d >= 1. {
        on.0 + GAP + (d - 1.) * (off.0 + GAP)
    } else if d >= 0. {
        d * (on.0 + GAP)
    } else {
        d * (off.0 + GAP)
    };
    let opacity = if d < -lead { (1. + d + lead).clamp(0., 1.).powf(1.5) } else { 1. };
    Place { x, w, h, opacity }
}

fn lead(pos: f32) -> f32 {
    pos.clamp(0., LEAD)
}

/// The "All games" icon: the grid of the library on a soft tile.
fn all_games(w: f32, h: f32, k: f32) -> Div {
    div()
        .size_full()
        .rounded(u(look::tile_radius()))
        .flex()
        .items_center()
        .justify_center()
        .bg(kit::ink(0.12))
        .border_1()
        .border_color(kit::ink(0.12))
        .child(crate::ui::icon(Icon::GridView, px(w.min(h) * k * 0.36), theme::text_primary()))
}

impl CollectionView {
    pub(super) fn spotlight_row(&mut self, found: &[SharedString], index: usize, look: &Look, to_row: &[Pad], window: &Window) -> Div {
        let k = kit::scale();
        let dpr = window.scale_factor();
        let (off, on) = (look.off, look.on);
        let lead = lead(look.pos);
        let anchor = SIDE + lead * (off.0 + GAP);
        let view = f32::from(crate::ui::content_size(window).width) / k;
        let theme = look::theme();
        let radius = look::tile_radius();
        let ring_colour: Hsla = theme::console_focus().into();
        let mut row = div().relative().flex_none().w_full().h(u(row_height(on)));
        let mut names = Vec::new();
        for i in 0..=found.len() {
            let d = i as f32 - look.pos;
            let p = place(d, off, on, lead);
            let x = anchor + p.x;
            if p.opacity <= 0.01 || x > view || x + p.w < 0. {
                continue;
            }
            let near = (1. - d.abs()).clamp(0., 1.);
            let (mut w, mut h) = (p.w, p.h);
            let face = match found.get(i) {
                Some(key) => {
                    // Above the covers of other screens still queued (a grid's
                    // are 50): the row on screen loads first, the focus nearest.
                    let priority = if i == index { 200 } else { 150 - 10 * (d.abs() as i32).min(8) };
                    // Requested once at the focused size; smaller, it is scaled.
                    let src = self.console_shaped_art(key, theme.tiles.shape, on.0, on.1, priority, window).src;
                    if theme.tiles.whole_covers() {
                        (w, h) = whole_cover::whole_box(src.as_ref(), w, h);
                    }
                    let g = self.lib.as_ref().and_then(|l| l.get(key));
                    let grey = theme.tiles.grey_uninstalled && g.is_some_and(|g| !g.installed);
                    let running = g.and_then(|g| {
                        if self.preparing.contains_key(&g.app_name) {
                            Some(tr!("Preparing"))
                        } else {
                            self.playing.contains_key(&g.app_name).then(|| tr!("Playing"))
                        }
                    });
                    let title = g.map_or(String::new(), |g| g.title.clone());
                    let categories = self.console_categories(key);
                    // The copies take the top-right, or go under "Playing" when a category style has it.
                    let corner_taken =
                        categories.as_ref().is_some_and(|(style, _)| crate::collection::category_badges::takes_top_right(*style));
                    let copies = Some(self.console_copy_count(key)).filter(|n| *n > 1);
                    let categories = categories.and_then(|(style, list)| {
                        crate::collection::category_badges::overlay(
                            style,
                            &list,
                            super::super::super::tile::category_area(w, k, dpr),
                            false,
                        )
                    });
                    // The picture carries its own corners: a clip is square.
                    div()
                        .relative()
                        .size_full()
                        .rounded(u(radius))
                        .bg(kit::ink(0.08))
                        .child(match src {
                            Some(s) => look::cover_image(s, theme.tiles.whole_covers())
                                .size_full()
                                .rounded(u(radius))
                                .grayscale(grey)
                                .into_any_element(),
                            // No picture: the name in the tile.
                            None => div()
                                .size_full()
                                .flex()
                                .items_end()
                                .p(u(8.))
                                .text_size(u(12.))
                                .line_height(u(15.))
                                .font_weight(theme::W_BOLD)
                                .text_color(theme::text_primary())
                                .overflow_hidden()
                                .child(div().line_clamp(4).child(title))
                                .into_any_element(),
                        })
                        .children(categories)
                        .children({
                            let running = running.filter(|_| theme.tiles.badges != Badges::Off);
                            let left_copies = copies.filter(|_| corner_taken);
                            (running.is_some() || left_copies.is_some()).then(|| {
                                div()
                                    .absolute()
                                    .top(u(6.))
                                    .left(u(6.))
                                    .flex()
                                    .flex_col()
                                    .items_start()
                                    .gap(u(4.))
                                    .children(running.map(|b| kit::badge(b, theme::console_btn_a())))
                                    .children(left_copies.map(super::super::super::tile::copies_badge))
                            })
                        })
                        .children(
                            copies
                                .filter(|_| !corner_taken)
                                .map(|n| super::super::super::tile::copies_badge(n).absolute().top(u(6.)).right(u(6.))),
                        )
                }
                None => all_games(p.w, p.h, k),
            };
            if d.abs() < 1. {
                names.push(name_label(self.spotlight_name(found, i), x, p, d, look));
            }
            let ring = near * look.ring;
            let mut pads = to_row.to_vec();
            pads.extend(pointer::along(index, i, Pad::Left, Pad::Right));
            let pads = if to_row.is_empty() { pointer::focus_or_activate(pads) } else { pads };
            let tile = div()
                .on_pads(pads)
                .absolute()
                .left(u(x + (p.w - w) / 2.))
                // Bring the focused box down to its name as the row glides.
                .top(u(PAD + (p.h - h) * (0.5 + 0.5 * near)))
                .w(u(w))
                .h(u(h))
                .opacity(p.opacity)
                .child(
                    div()
                        .size_full()
                        .rounded(u(radius))
                        .overflow_hidden()
                        .shadow(kit::shadow(0.35 + 0.25 * near, 6. + 8. * near, 14. + 18. * near))
                        .child(face),
                )
                .when(ring > 0.01, |d| {
                    // A thin ring a little way out, and a soft glow of the same colour.
                    d.child(
                        div()
                            .absolute()
                            .top(-u(RING_GAP))
                            .left(-u(RING_GAP))
                            .right(-u(RING_GAP))
                            .bottom(-u(RING_GAP))
                            .rounded(u(radius + RING_GAP))
                            .border(u(RING))
                            .border_color(Hsla { a: ring, ..ring_colour })
                            .shadow(vec![BoxShadow {
                                color: Hsla { a: 0.22 * ring, ..ring_colour },
                                offset: point(px(0.), px(0.)),
                                blur_radius: u(18.),
                                spread_radius: px(0.),
                                inset: false,
                            }]),
                    )
                });
            row = row.child(tile);
        }
        row.children(names)
    }

    /// The name shown under icon `i` of the row ("All games" past the games).
    pub(super) fn spotlight_name(&self, found: &[SharedString], i: usize) -> String {
        match found.get(i) {
            Some(key) => self.lib.as_ref().and_then(|l| l.get(key)).map_or(String::new(), |g| g.title.clone()),
            None => tr!("All games").to_string(),
        }
    }
}

fn name_label(name: String, x: f32, p: Place, d: f32, look: &Look) -> Div {
    let fade = (1. - d.abs()).clamp(0., 1.).powi(3);
    div()
        .absolute()
        .left(u(x + p.w + NAME_GAP))
        .top(u(PAD + p.h - NAME * 1.3 + 1.))
        .max_w(u(NAME_MAX))
        .text_size(u(NAME))
        .line_height(u(NAME * 1.3))
        .font_weight(theme::W_BOLD)
        .text_color(kit::strong())
        .whitespace_nowrap()
        .truncate()
        // A step back while the focus is below the row.
        .opacity(fade * (0.6 + 0.4 * look.ring))
        .child(name)
}
