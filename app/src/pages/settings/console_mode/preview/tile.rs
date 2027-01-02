use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::{Badges, FocusStyle, TileShape, TileTitles};
use heronite_i18n::tr;

use super::{round_sides, Pic};
use crate::collection::whole_cover;
use crate::console::look;
use crate::icons::Icon;
use crate::theme;

const HEADER_H: f32 = 10.;
const BAR_H: f32 = 12.;
const HEART: u32 = 0xf5cd5b;

#[derive(Clone, Copy)]
pub(super) struct Dress {
    pub titles: bool,
    pub header: bool,
    pub badges: bool,
    pub hearts: bool,
    pub grey: bool,
}

impl Dress {
    pub const SHARED: Dress = Dress { titles: true, header: true, badges: true, hearts: true, grey: true };
    pub const GREY: Dress = Dress { titles: false, header: false, badges: false, hearts: false, grey: true };
    pub const SPOT: Dress = Dress { titles: false, header: false, badges: true, hearts: false, grey: true };
    pub const PLAIN: Dress = Dress { titles: false, header: false, badges: false, hearts: false, grey: false };
}

const STORES: [&str; 4] = ["STEAM", "EPIC GAMES", "GOG", "STEAM"];

impl Pic<'_, '_> {
    /// A cover of game `i`, `h` units tall in the theme's shape (or `shape`),
    /// with its focus and, as the theme says, its name.
    pub fn tile(&mut self, i: usize, h: f32, shape: Option<TileShape>, focused: bool) -> Div {
        self.tile_as(Dress::SHARED, i, h, shape, focused)
    }

    /// [`Self::tile`] with the extras of `dress`.
    pub(super) fn tile_as(&mut self, dress: Dress, i: usize, h: f32, shape: Option<TileShape>, focused: bool) -> Div {
        let t = self.t;
        let shape = shape.unwrap_or(t.tiles.shape);
        let (slot_w, slot_h) = (h * self.aspect(shape), h);
        let (frame, w, _) = self.tile_frame(dress, i, h, shape, focused);

        // Spotlight sets the name beside the bottom of its focused box.
        let align_bottom = if dress.titles { matches!(t.tiles.titles, TileTitles::Always | TileTitles::Focused) } else { focused };
        self.tile_slot(i, frame, (slot_w, slot_h), w, dress.titles, focused, align_bottom)
    }

    fn tile_slot(
        &self,
        i: usize,
        frame: Div,
        (slot_w, slot_h): (f32, f32),
        w: f32,
        titles: bool,
        focused: bool,
        align_bottom: bool,
    ) -> Div {
        let named = titles && matches!((self.t.tiles.titles, focused), (TileTitles::Always, _) | (TileTitles::Focused, true));
        let slot = div().flex_none().flex().justify_center().w(self.u(slot_w)).h(self.u(slot_h));
        let slot = if align_bottom { slot.items_end() } else { slot.items_center() };
        let mut col = div().flex_none().flex().flex_col().gap(self.u(5.)).w(self.u(slot_w)).child(slot.child(frame));
        if named {
            col = col.child(match self.title(i) {
                Some(n) => self.label(n, 8., if focused { self.text } else { self.muted }),
                None => self.line(w * 0.7, 4., 0.6),
            });
        }
        col
    }

    /// The decorated picture without the surrounding slot or title below.
    pub(super) fn tile_frame(&mut self, dress: Dress, i: usize, h: f32, shape: TileShape, focused: bool) -> (Div, f32, f32) {
        let t = self.t;
        let w = h * self.aspect(shape);
        let (header, bar) = self.strips(dress);
        let art_h = h - header - bar;
        let src = self.image(i, Some(shape), w, art_h, t.tiles.whole_covers());
        self.decorated_frame(dress, i, focused, src, w, art_h)
    }

    fn strips(&self, dress: Dress) -> (f32, f32) {
        let tiles = &self.t.tiles;
        let header = if dress.header && tiles.header { HEADER_H } else { 0. };
        let bar = if dress.titles && tiles.titles == TileTitles::Bar { BAR_H } else { 0. };
        (header, bar)
    }

    pub(super) fn adaptive_tile(&self, i: usize, h: f32, room: f32, src: Option<ImageSource>) -> (Div, f32) {
        let (header, bar) = self.strips(Dress::SHARED);
        let height = h - header - bar;
        let size = whole_cover::size_of(src.as_ref());
        let (w, art_h) = whole_cover::adaptive_size(size, height, room, (self.k * self.art.scale).max(0.01));
        let (frame, face_w, _) = self.decorated_frame(Dress::SHARED, i, i == 0, src, w, art_h);
        (self.tile_slot(i, frame, (w, h), face_w, true, i == 0, true), w)
    }

    fn decorated_frame(&self, dress: Dress, i: usize, focused: bool, src: Option<ImageSource>, w: f32, art_h: f32) -> (Div, f32, f32) {
        let t = self.t;
        let (head_h, bar_h) = self.strips(dress);
        let r = self.radius(art_h + head_h + bar_h);
        let (header, bar) = (head_h > 0., bar_h > 0.);
        // A couple of the others stand for games that are not installed.
        let grey = dress.grey && t.tiles.grey_uninstalled && !focused && i % 4 == 2;
        let whole = t.tiles.whole_covers();
        let (w, art_h) = whole_cover::frame_size(src.as_ref(), w, art_h, whole);
        let h = art_h + head_h + bar_h;
        let art = self.picture_frame(i, src, w, art_h, r, (!header, !bar), grey, look::cover_fit(whole));
        let strip = |text: Div, top: bool| {
            let height = if top { head_h } else { bar_h };
            round_sides(
                div().flex_none().w(self.u(w)).h(self.u(height)).px(self.u(3.)).flex().items_center().justify_center().bg(self.sidebar),
                top,
                !top,
                self.u(r),
            )
            .child(text.max_w(self.u(w - 6.)))
        };
        let mut cover = div().flex_none().relative().flex().flex_col().w(self.u(w)).h(self.u(h));
        if header {
            cover = cover.child(strip(self.label(STORES[i % STORES.len()], 5., self.text).font_weight(theme::W_BOLD), true));
        }
        cover = cover.child(art);
        if bar {
            let name = match self.title(i) {
                Some(n) => self.label(n, 6., self.text).font_weight(theme::W_BOLD),
                None => self.line(w * 0.6, 3.5, 0.7),
            };
            cover = cover.child(strip(name, false));
        }
        if dress.badges && t.tiles.badges != Badges::Off {
            if i % 5 == 1 {
                cover = cover.child(
                    div()
                        .absolute()
                        .top(self.u(head_h + 3.))
                        .left(self.u(3.))
                        .px(self.u(3.5))
                        .py(self.u(1.2))
                        .rounded_full()
                        .bg(theme::console_btn_a())
                        .child(self.label(tr!("Playing"), 5., self.on_fill(theme::console_btn_a())).font_weight(theme::W_BOLD)),
                );
            }
            if dress.hearts && t.tiles.badges == Badges::All && i % 4 == 3 {
                cover = cover.child(
                    div()
                        .absolute()
                        .top(self.u(head_h + 3.))
                        .right(self.u(3.))
                        .size(self.u(9.))
                        .rounded_full()
                        .bg(theme::black_a(0.7))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::ui::icon(Icon::Favorite, self.u(5.5), rgb(HEART))),
                );
            }
        }
        let mut frame = div().flex_none().relative().child(cover);
        if focused {
            let a = self.accent;
            frame = match t.tiles.focus {
                FocusStyle::Ring => frame.child(
                    div()
                        .absolute()
                        .top(self.u(-3.5))
                        .left(self.u(-3.5))
                        .w(self.u(w + 7.))
                        .h(self.u(h + 7.))
                        .rounded(self.u(r + 3.5))
                        .border(self.u(1.6).max(px(1.)))
                        .border_color(a),
                ),
                FocusStyle::Glow => frame.rounded(self.u(r)).shadow(vec![BoxShadow {
                    color: Hsla { a: 0.7, ..Hsla::from(a) },
                    offset: point(px(0.), px(0.)),
                    blur_radius: self.u(16.),
                    spread_radius: self.u(1.),
                    inset: false,
                }]),
                FocusStyle::Lift => frame.mt(self.u(-7.)).mb(self.u(7.)).rounded(self.u(r)).shadow(vec![BoxShadow {
                    color: theme::black_a(0.6),
                    offset: point(px(0.), self.u(6.)),
                    blur_radius: self.u(12.),
                    spread_radius: px(0.),
                    inset: false,
                }]),
                FocusStyle::Underline => frame.child(
                    div().absolute().left(self.u(w * 0.2)).bottom(self.u(-6.)).w(self.u(w * 0.6)).h(self.u(2.5)).rounded(self.u(2.)).bg(a),
                ),
            };
        }
        (frame, w, h)
    }

    /// A row of covers from `first`, the first one focused, starting `x`
    /// units in; it runs off the right edge like the console's.
    pub fn tile_row(&mut self, first: usize, h: f32, gap: f32, count: usize, focus: bool) -> Div {
        let mut row = div().flex().items_start().gap(self.u(gap));
        for j in 0..count {
            row = row.child(self.tile(first + j, h, None, focus && j == 0));
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Art, Pic, CANVAS_W};
    use gpui_kit::{ImageSource, RenderImage};
    use heronite_data::appearance::CoverFit;
    use heronite_data::console_theme::{presets, TileShape, TileTitles};
    use std::sync::Arc;

    #[test]
    fn adaptive_preview_uses_the_front_instead_of_the_theme_shape() {
        let mut theme = presets::classic();
        theme.tiles.fit = CoverFit::Whole;
        theme.tiles.shape = TileShape::Landscape;
        theme.tiles.header = true;
        theme.tiles.titles = TileTitles::Bar;
        let mut art = Art { samples: &[], covers: None, scale: 1. };
        let preview = Pic::new(&theme, CANVAS_W, &mut art);
        let width = |w, h| {
            let frame = image::Frame::new(image::RgbaImage::new(w, h));
            let src = ImageSource::Render(Arc::new(RenderImage::new(smallvec::smallvec![frame])));
            preview.adaptive_tile(0, 94., 300., Some(src)).1
        };
        // 72 units of art after the header and title bar.
        assert_eq!(width(2, 3), 48.);
        assert_eq!(width(1, 1), 56.);
        assert_eq!(width(7, 5), 65.);
    }
}
