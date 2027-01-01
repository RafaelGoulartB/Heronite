use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::CategoryStyle;
use heronite_data::art::CoverOrigin;
use heronite_data::console_theme::{Badges, FocusStyle, TileOptions, TileShape, TileTitles};
use heronite_data::cover_family::CoverFamily;
use heronite_ext::data_store::ExtCardBadge;
use heronite_ext::manifest::Tone;
use heronite_i18n::tr;
use heronite_images::Variant;

use super::super::category_badges::{self as cats, CategoryBadge};
use super::super::data::parse_day;
use super::super::family_art::FamilyPick;
use super::super::focus_left::STAR;
use super::super::whole_cover;
use super::super::CollectionView;
use crate::console::kit::{self, u};
use crate::console::look;
use crate::console::motion;
use crate::icons::Icon;
use crate::theme;
use crate::ui::hui::{cached_snapshot, ext_icon};

/// How much the focused cover grows (each side, share of its size).
const LIFT: f32 = 0.045;

/// Space above a packed row for the focus spring to grow into.
pub(super) const COMPACT_HEADROOM: f32 = 16.;

// A packed slot can round up past the row height. Budget the remaining
// space in whole physical pixels so the scroller cannot shave off the ring.
fn compact_headroom(row: f32, slot: f32, scale: f32) -> f32 {
    let room = COMPACT_HEADROOM - (slot - row).max(0.);
    (room.max(0.) * scale).floor() / scale
}

/// Height of the store strip above the art, and of the name bar under it (design px).
const HEADER_H: f32 = 22.;
const BAR_H: f32 = 28.;

pub(super) fn strip_height(tiles: &TileOptions) -> f32 {
    let header = if tiles.header { HEADER_H } else { 0. };
    header + if tiles.titles == TileTitles::Bar { BAR_H } else { 0. }
}

/// Games added within this many days wear the "New" badge.
const NEW_DAYS: i64 = 14;

/// Room a tile needs under it for its name (design px), per the theme.
pub(crate) fn label_room() -> f32 {
    if matches!(look::theme().tiles.titles, TileTitles::Never | TileTitles::Bar) {
        0.
    } else {
        26.
    }
}

/// Whether a game added on `added` ("YYYY-MM-DD...") is still new.
fn is_new(added: &str) -> bool {
    let Some(day) = parse_day(added) else { return false };
    let age = chrono::Local::now().date_naive().signed_duration_since(day).num_days();
    (0..=NEW_DAYS).contains(&age)
}

/// `e` with its top and/or bottom corners rounded by `r`.
fn round<E: Styled>(e: E, top: bool, bottom: bool, r: Pixels) -> E {
    let e = if top { e.rounded_tl(r).rounded_tr(r) } else { e };
    if bottom {
        e.rounded_bl(r).rounded_br(r)
    } else {
        e
    }
}

pub(super) fn category_lift(style: Option<CategoryStyle>) -> f32 {
    if matches!(style, Some(CategoryStyle::Tags | CategoryStyle::Band)) {
        26.
    } else {
        0.
    }
}

pub(super) fn category_area(w: f32, unit: f32, window_scale: f32) -> cats::Area {
    cats::Area { w, radius: look::tile_radius(), scale: window_scale, unit, play_room: false }
}

impl CollectionView {
    pub(super) fn console_categories(&self, key: &str) -> Option<(CategoryStyle, Vec<CategoryBadge>)> {
        let a = theme::appearance();
        if !a.cover_categories {
            return None;
        }
        let list = self.card_categories(key);
        (!list.is_empty()).then_some((a.category_style, list))
    }

    /// Design size of a cover tile with the theme's shape and size.
    pub(super) fn console_tile_size(&self) -> (f32, f32) {
        let t = look::theme();
        look::tile_size(t.tiles.shape, t.tiles.size, self.cover_aspect)
    }

    /// A tall cover for a game page or a thumbnail, in design pixels.
    pub(super) fn console_cover(&mut self, key: &SharedString, w: f32, h: f32, priority: i32, window: &Window) -> Option<ImageSource> {
        let whole = look::theme().tiles.whole_covers();
        let k = kit::scale();
        self.tall_cover(key, w * k, h * k, window.scale_factor(), priority, whole)
    }

    pub(super) fn console_shaped_art(
        &mut self,
        key: &SharedString,
        shape: TileShape,
        w: f32,
        h: f32,
        priority: i32,
        window: &Window,
    ) -> FamilyPick {
        let whole = look::theme().tiles.whole_covers();
        let s = kit::scale() * window.scale_factor();
        let size = ((w * s).round() as u32, (h * s).round() as u32);
        let mut pick = self.family_art(key, key, shape.family(), size, priority, "cw", whole);
        // The background at the end of a wide cover's chain may itself fail.
        if pick.failed && shape == TileShape::Landscape && pick.origin != CoverOrigin::Tall {
            pick = self.family_art(key, key, CoverFamily::Tall, size, priority, "cw", whole);
            pick.origin = CoverOrigin::Tall;
        }
        pick
    }

    /// Backgrounds fill the frame. A cover standing in for one follows Cover fit.
    pub(super) fn console_wide_art(&mut self, key: &SharedString, w: f32, h: f32, priority: i32, window: &Window) -> Option<Img> {
        let s = kit::scale() * window.scale_factor();
        let (pw, ph) = ((w * s).round() as u32, (h * s).round() as u32);
        let id: SharedString = format!("cw:{key}:{pw}x{ph}").into();
        if self.art.has_stage(key) && !self.images.is_failed(&id) {
            let art = &self.art;
            return self
                .images
                .get_or_request(&id, || art.stage(key), pw, ph, Variant::Cover, priority)
                .map(|i| img(ImageSource::Render(i)).object_fit(ObjectFit::Cover));
        }
        self.console_cover(key, w, h, priority, window).map(|s| look::cover_image(s, look::whole_covers()))
    }

    /// A cover tile of the theme's shape.
    pub(super) fn console_tile(&mut self, key: &SharedString, w: f32, h: f32, focused: bool, load: bool, window: &Window) -> Div {
        self.console_tile_shaped(key, look::theme().tiles.shape, w, h, focused, load, window)
    }

    pub(super) fn console_tile_shaped(
        &mut self,
        key: &SharedString,
        shape: TileShape,
        w: f32,
        h: f32,
        focused: bool,
        load: bool,
        window: &Window,
    ) -> Div {
        self.tile_face(key, shape, (w, h), None, focused, load, window)
    }

    pub(super) fn tile_face(
        &mut self,
        key: &SharedString,
        shape: TileShape,
        (w, h): (f32, f32),
        compact_height: Option<f32>,
        focused: bool,
        load: bool,
        window: &Window,
    ) -> Div {
        if !load && !focused {
            return div().flex_none().w(u(w)).h(u(h));
        }
        let theme = look::theme();
        let priority = if focused { 200 } else { 50 };
        let (has_header, has_bar) = (theme.tiles.header, theme.tiles.titles == TileTitles::Bar);
        // The strip and the bar are part of the tile: the art takes what is left.
        let strips = strip_height(&theme.tiles);
        let art_h = h - strips;
        // A stable request box lets a measured front reflow without requesting
        // a second texture. Allow room for the focus spring at either aspect.
        let FamilyPick { src, origin, .. } = if let Some(height) = compact_height {
            let side = (height - strips + COMPACT_HEADROOM) * kit::scale() * window.scale_factor();
            self.compact_front(key, side.round() as u32, priority)
        } else {
            self.console_shaped_art(key, shape, w, art_h, priority, window)
        };
        let whole = theme.tiles.whole_covers();
        // Keep the grid's pitch stable. The focus ring, badges and strips follow the actual box.
        let (slot_w, slot_h) = (w, h);
        let (w, fitted_h) = whole_cover::frame_size(src.as_ref(), w, art_h, whole);
        let h = h - art_h + fitted_h;
        let art_h = fitted_h;
        // A cover of its own or a whole box already shows the game's name.
        let landscape_art = shape == TileShape::Landscape
            && theme.tiles.titles == TileTitles::Never
            && (origin == CoverOrigin::Background || (!whole && origin == CoverOrigin::Tall));
        let logo = landscape_art.then(|| self.console_logo(key, w * 0.62, art_h * 0.36, true, window)).flatten();
        let game = self.lib.as_ref().and_then(|l| l.get(key)).cloned();
        let title = game.as_ref().map_or(String::new(), |g| g.title.clone());
        let missing = game.as_ref().is_some_and(|g| !g.installed);
        let running = game.as_ref().and_then(|g| {
            if self.preparing.contains_key(&g.app_name) {
                Some(tr!("Preparing"))
            } else {
                self.playing.contains_key(&g.app_name).then(|| tr!("Playing"))
            }
        });
        let all_badges = theme.tiles.badges == Badges::All;
        let (category_style, categories) = self.console_categories(key).map_or((None, Vec::new()), |(s, c)| (Some(s), c));
        let style = theme.tiles.focus;
        let (wpx, hpx) = (u(w), u(h));
        let art = TileArt {
            // Over the art only: without one the tile shows the name itself.
            wide_title: (landscape_art && logo.is_none() && src.is_some()).then(|| title.clone()),
            src,
            whole,
            logo,
            grey: theme.tiles.grey_uninstalled && missing,
            badge: if theme.tiles.badges == Badges::Off { None } else { running },
            favourite: all_badges && game.as_ref().is_some_and(|g| g.favourite),
            new: all_badges && game.as_ref().and_then(|g| self.game_extras.added.get(&g.key)).is_some_and(|d| is_new(d)),
            // What the game is, not a decoration: shown even with badges off.
            copies: self.console_copy_count(key),
            title: title.clone(),
            top_r: !has_header,
            bottom_r: !has_bar,
            width: wpx,
            art_h,
            design_w: w,
            categories,
            category_style,
            scale: window.scale_factor(),
            // Like the desktop's card badges: from the published data, drawn with the theme's badges.
            ext_badges: if theme.tiles.badges == Badges::Off { Vec::new() } else { cached_snapshot().card_badges(key) },
        };
        let store = has_header.then(|| game.as_ref().map_or(String::new(), |g| self.console_origin(g).to_uppercase()));
        let name_under = match theme.tiles.titles {
            TileTitles::Always => true,
            TileTitles::Focused => focused,
            TileTitles::Never | TileTitles::Bar => false,
        };
        let radius = look::tile_radius();
        let headroom = compact_height.map(|row| u(compact_headroom(row, slot_h, kit::scale() * window.scale_factor())));
        let face = move |t: f32| {
            let inner = u((radius - 3.).max(1.));
            // The strip and the bar grow with the tile.
            let zoom = headroom.map(|room| {
                let limit = f32::from(room) / (2. * f32::from(wpx.max(hpx)));
                (focus_grow(style) * t).clamp(0., limit)
            });
            let scale = 1. + 2. * zoom.unwrap_or_else(|| focus_grow(style) * t);
            let header = store.clone().map(|name| store_strip(name, scale, inner));
            let bar = has_bar.then(|| name_bar(&art.title, missing, scale, inner));
            focus_chrome(div().absolute(), style, t, wpx, hpx, zoom)
                .bg(kit::ink(0.07))
                .flex()
                .flex_col()
                .children(header)
                .child(art.view(inner))
                .children(bar)
        };
        let left = u((slot_w - w) / 2.);
        let top = u((slot_h - h) * if compact_height.is_some() || label_room() > 0. { 1. } else { 0.5 });
        let underline = (style == FocusStyle::Underline && focused)
            .then(|| div().absolute().left(wpx * 0.18).right(wpx * 0.18).bottom(-u(9.)).h(u(4.)).rounded_full().bg(theme::console_focus()));
        let label = name_under.then(|| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(u(slot_h + if focused { 12. } else { 8. }))
                .truncate()
                .text_size(u(14.))
                .when(focused, |d| d.font_weight(theme::W_BOLD).text_color(theme::text_primary()))
                .when(!focused, |d| d.text_color(theme::text_muted()))
                .child(title)
        });
        // A game in a row and the same one in another never share an animation.
        let id = (key.clone(), shape as usize);
        div()
            .flex_none()
            .relative()
            .w(u(slot_w))
            .h(u(slot_h))
            .child(motion::spring(
                id,
                div().absolute().left(left).top(top).w(wpx).h(hpx).children(underline),
                motion::LIFT,
                focused && style != FocusStyle::Underline,
                move |d, t| d.child(face(t)),
            ))
            .children(label)
    }
}

/// What the art of a tile shows.
#[derive(Clone)]
struct TileArt {
    src: Option<ImageSource>,
    whole: bool,
    logo: Option<ImageSource>,
    /// The name over the art (a wide tile without a logo).
    wide_title: Option<String>,
    grey: bool,
    badge: Option<&'static str>,
    favourite: bool,
    new: bool,
    copies: usize,
    title: String,
    /// Round the art's top / bottom corners (no strip / bar on that side).
    top_r: bool,
    bottom_r: bool,
    width: Pixels,
    art_h: f32,
    design_w: f32,
    /// The game's categories and how they show (`None`: off, or none).
    categories: Vec<CategoryBadge>,
    category_style: Option<CategoryStyle>,
    scale: f32,
    /// The badges extensions put on the game (at most three).
    ext_badges: Vec<ExtCardBadge>,
}

impl TileArt {
    /// The art with its badges, its corners `inner` rounded.
    fn view(&self, inner: Pixels) -> Div {
        let (top_r, bottom_r) = (self.top_r, self.bottom_r);
        let style = self.category_style;
        // The corner styles take the top-right: "New" and the heart move to
        // the top-left, under "Playing".
        let corner_taken = style.is_some_and(cats::takes_top_right);
        // The tags and the strip sit at the bottom: the logo and the name rise.
        let bottom_lift = category_lift(style);
        let inner_design = f32::from(inner) / kit::scale();
        let area = |round_it: bool| cats::Area {
            w: self.design_w,
            radius: if round_it { inner_design } else { 0. },
            scale: self.scale,
            unit: kit::scale(),
            play_room: false,
        };
        let overlay = style.filter(|s| *s != CategoryStyle::Circles).and_then(|s| {
            let round_it = match s {
                CategoryStyle::Band => bottom_r,
                _ => top_r,
            };
            cats::overlay(s, &self.categories, area(round_it), false)
        });
        let circles = if style == Some(CategoryStyle::Circles) { cats::circles(&self.categories, area(false)) } else { Vec::new() };
        let moved_new = corner_taken && self.new;
        let moved_heart = corner_taken && self.favourite;
        // The copies take the top-right as on the desktop, else join the stack.
        let copies = (self.copies > 1).then_some(self.copies);
        let moved_copies = copies.filter(|_| corner_taken || self.new || self.favourite);
        let stack = (self.badge.is_some() || moved_new || moved_heart || moved_copies.is_some() || !circles.is_empty()).then(|| {
            div()
                .absolute()
                .top(u(8.))
                .left(u(8.))
                .flex()
                .flex_col()
                .items_start()
                .gap(u(6.))
                .children(self.badge.map(|b| kit::badge(b, theme::console_btn_a())))
                .children(moved_copies.map(copies_badge))
                .when(moved_new || moved_heart, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(u(6.))
                            .when(moved_new, |d| d.child(new_pill()))
                            .when(moved_heart, |d| d.child(heart())),
                    )
                })
                .when(!circles.is_empty(), |d| d.child(div().flex().gap(u(4.)).children(circles)))
        });
        let picture = match self.src.clone() {
            Some(s) => round(look::cover_image(s, self.whole).size_full().grayscale(self.grey), top_r, bottom_r, inner).into_any_element(),
            // Without a picture the tile shows the name itself.
            None => round(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .p(u(12.))
                    .overflow_hidden()
                    .bg(linear_gradient(180., linear_color_stop(kit::ink(0.02), 0.), linear_color_stop(kit::ink(0.09), 1.)))
                    .child(
                        div()
                            .w_full()
                            .text_size(u(15.))
                            .line_height(u(19.))
                            .font_weight(theme::W_BOLD)
                            .text_color(theme::text_primary())
                            .line_clamp(4)
                            .text_ellipsis()
                            .child(self.title.clone()),
                    ),
                top_r,
                bottom_r,
                inner,
            )
            .into_any_element(),
        };
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(picture)
            .children(self.logo.clone().map(|l| {
                div()
                    .absolute()
                    .left(u(12.))
                    .bottom(u(10. + bottom_lift))
                    .w(self.width * 0.62)
                    .h(u(self.art_h * 0.36))
                    .child(img(l).size_full().object_fit(ObjectFit::Contain))
            }))
            .children(self.wide_title.clone().map(|name| {
                round(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(linear_gradient(0., linear_color_stop(theme::black_a(0.72), 0.), linear_color_stop(theme::black_a(0.), 0.55)))
                        .flex()
                        .items_end()
                        .p(u(10.))
                        .pb(u(10. + bottom_lift))
                        .child(div().w_full().truncate().text_size(u(14.)).font_weight(theme::W_BOLD).text_color(white()).child(name)),
                    top_r,
                    bottom_r,
                    inner,
                )
            }))
            .children(overlay)
            .children(stack)
            .children((!self.ext_badges.is_empty()).then(|| ext_badge_stack(&self.ext_badges, bottom_lift)))
            .when(self.new && !corner_taken, |d| d.child(new_badge(if top_r { inner } else { px(0.) })))
            .when(self.favourite && !corner_taken, |d| d.child(favourite_badge(self.new)))
            .children(copies.filter(|_| moved_copies.is_none()).map(|n| copies_badge(n).absolute().top(u(8.)).right(u(8.))))
    }
}

/// The colour an extension badge of `tone` is filled with.
fn ext_tone_fill(tone: Tone) -> Rgba {
    match tone {
        Tone::Accent | Tone::Info => theme::accent(),
        Tone::Success => theme::success(),
        Tone::Warning => theme::warning(),
        Tone::Danger => theme::danger(),
        Tone::Muted => theme::console_btn_a(),
    }
}

fn ext_badge_stack(badges: &[ExtCardBadge], lift: f32) -> Div {
    div().absolute().right(u(8.)).bottom(u(8. + lift)).flex().flex_col().items_end().gap(u(4.)).children(badges.iter().map(|b| {
        let fill = ext_tone_fill(b.tone);
        let ink: Hsla = kit::on_fill(fill).into();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(u(4.))
            .px(u(8.))
            .py(u(3.))
            .rounded_full()
            .bg(Hsla::from(fill))
            .text_size(u(12.))
            .font_weight(theme::W_BOLD)
            .text_color(ink)
            .children(b.icon.as_deref().map(|name| crate::ui::icon(ext_icon(name), u(13.), ink)))
            .child(div().max_w(u(110.)).truncate().child(b.text.clone()))
    }))
}

impl CollectionView {
    pub(super) fn console_copies_corner(&self, key: &str) -> Option<(usize, bool)> {
        let n = self.console_copy_count(key);
        (n > 1).then(|| (n, self.console_categories(key).is_some_and(|(style, _)| cats::takes_top_right(style))))
    }
}

pub(super) fn copies_corner(at: (usize, bool)) -> Div {
    copies_corner_at(at, kit::scale())
}

pub(super) fn copies_corner_at((n, corner_taken): (usize, bool), unit: f32) -> Div {
    let badge = copies_badge_at(n, unit).absolute().top(px(8. * unit));
    if corner_taken {
        badge.left(px(8. * unit))
    } else {
        badge.right(px(8. * unit))
    }
}

pub(super) fn copies_badge(copies: usize) -> Div {
    copies_badge_at(copies, kit::scale())
}

fn copies_badge_at(copies: usize, unit: f32) -> Div {
    let v = |d: f32| px(d * unit);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(v(4.))
        .px(v(7.))
        .py(v(3.))
        .rounded(v(6.))
        .bg(theme::black_a(0.62))
        .text_size(v(12.))
        .font_weight(theme::W_BOLD)
        .text_color(theme::white_a(0.9))
        .child(crate::ui::icon(Icon::ContentCopy, v(13.), theme::white_a(0.9)))
        .child(copies.to_string())
}

/// "New", flush with the art's top-right corner (`corner` rounds it).
fn new_badge(corner: Pixels) -> Div {
    div()
        .absolute()
        .top_0()
        .right_0()
        .px(u(8.))
        .py(u(3.))
        .rounded_tr(corner)
        .rounded_bl(u(6.))
        .bg(rgb(0xd6249f))
        .text_size(u(11.))
        .font_weight(theme::W_BOLD)
        .text_color(white())
        .child(tr!("New"))
}

/// "New" as a pill, for the top-left stack (a corner style took its corner).
fn new_pill() -> Div {
    div()
        .px(u(8.))
        .py(u(3.))
        .rounded(u(6.))
        .bg(rgb(0xd6249f))
        .text_size(u(11.))
        .font_weight(theme::W_BOLD)
        .text_color(white())
        .child(tr!("New"))
}

/// The heart on a favourite, under the "New" badge when there is one.
fn favourite_badge(under_new: bool) -> Div {
    heart().absolute().top(u(if under_new { 30. } else { 8. })).right(u(8.))
}

/// The heart's round badge.
fn heart() -> Div {
    div().size(u(24.)).rounded_full().bg(theme::black_a(0.7)).flex().items_center().justify_center().child(crate::ui::icon(
        Icon::Favorite,
        u(14.),
        rgb(STAR),
    ))
}

/// A strip across the tile `h` design px high (before it grows by `scale`).
fn strip(h: f32, scale: f32) -> Div {
    div().flex_none().w_full().h(u(h) * scale).flex().items_center().justify_center().bg(theme::console_sidebar())
}

/// The store above the art (`Tiles::header`).
fn store_strip(name: String, scale: f32, inner: Pixels) -> Div {
    round(strip(HEADER_H, scale), true, false, inner)
        .px(u(6.))
        .text_size(u(11.))
        .font_weight(theme::W_BOLD)
        .text_color(theme::text_primary())
        .child(div().truncate().child(name))
}

/// The name under the art (`TileTitles::Bar`); a download mark when the game is not installed.
fn name_bar(title: &str, missing: bool, scale: f32, inner: Pixels) -> Div {
    round(strip(BAR_H, scale), false, true, inner)
        .relative()
        .px(u(if missing { 24. } else { 8. }))
        .text_size(u(13.))
        .font_weight(theme::W_BOLD)
        .text_color(theme::text_primary())
        .child(div().truncate().child(title.to_string()))
        .when(missing, |d| d.child(div().absolute().right(u(7.)).child(crate::ui::icon(Icon::Download, u(14.), theme::text_muted()))))
}

/// How much a focused tile grows (each side, share of its size) in `style`.
fn focus_grow(style: FocusStyle) -> f32 {
    match style {
        FocusStyle::Lift => 0.07,
        FocusStyle::Underline => 0.,
        _ => LIFT,
    }
}

fn focus_chrome(d: Div, style: FocusStyle, t: f32, w: Pixels, h: Pixels, bottom_zoom: Option<f32>) -> Div {
    let ring: Hsla = theme::console_focus().into();
    let zoom = bottom_zoom.unwrap_or_else(|| focus_grow(style) * t);
    let (gx, gy) = (w * zoom, h * zoom);
    // Grow up from a packed row's baseline. Fixed slots keep their usual lift.
    let rise = if bottom_zoom.is_some() {
        gy
    } else if style == FocusStyle::Lift {
        u(10.) * t
    } else {
        px(0.)
    };
    let t1 = t.clamp(0., 1.);
    let d = d.top(-gy - rise).bottom(-gy + rise).left(-gx).right(-gx).rounded(u(look::tile_radius()));
    match style {
        FocusStyle::Ring => d
            .border_3()
            .border_color(Hsla { a: t1, ..ring })
            .when(t > 0.02, |d| d.shadow(kit::shadow(0.6 * t1, 4. + 8. * t, 10. + 20. * t))),
        FocusStyle::Glow => d.border_2().border_color(Hsla { a: t1, ..ring }).when(t > 0.02, |d| {
            d.shadow(vec![BoxShadow {
                color: Hsla { a: 0.55 * t1, ..ring },
                offset: point(px(0.), px(0.)),
                blur_radius: u(30. * t1),
                spread_radius: u(2. * t1),
                inset: false,
            }])
        }),
        FocusStyle::Lift => d.when(t > 0.02, |d| d.shadow(kit::shadow(0.75 * t1, 10. + 16. * t, 18. + 26. * t))),
        FocusStyle::Underline => d,
    }
}

/// A tile body that grows and gets the theme's focus mark when focused.
pub(super) fn focus_frame(id: impl Into<ElementId>, focused: bool, w: f32, h: f32, content: Div) -> AnyElement {
    let style = look::theme().tiles.focus;
    let (wpx, hpx) = (u(w), u(h));
    motion::spring(id, div().absolute().inset_0(), motion::LIFT, focused, move |d, t| {
        let bar = (style == FocusStyle::Underline).then(|| {
            div()
                .absolute()
                .left(wpx * 0.18)
                .right(wpx * 0.18)
                .bottom(u(8.))
                .h(u(4.))
                .rounded_full()
                .bg(theme::console_focus())
                .opacity(t.clamp(0., 1.))
        });
        focus_chrome(d, style, t, wpx, hpx, None).child(content).children(bar)
    })
}

#[cfg(test)]
mod tests {
    use super::{compact_headroom, COMPACT_HEADROOM};

    #[test]
    fn compact_focus_stays_inside_the_row_after_pixel_rounding() {
        // Medium at 4K and 100%: the row is 607.5 physical pixels, the slot is 608.
        let scale = 2.7_f32;
        let row = 225.;
        let slot = (row * scale).round() / scale;
        let growth = compact_headroom(row, slot, scale) * scale;
        assert_eq!(growth.round(), 42.);
        assert!(slot * scale + growth <= (row + COMPACT_HEADROOM) * scale);
        assert_eq!(compact_headroom(row, row, 2.), COMPACT_HEADROOM);
        assert_eq!(compact_headroom(row, 160., 2.), COMPACT_HEADROOM);
    }
}
