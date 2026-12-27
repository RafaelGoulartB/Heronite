use std::cell::RefCell;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::theme;

thread_local! {
    static BACKDROP: RefCell<Option<Arc<RenderImage>>> = const { RefCell::new(None) };
}

/// Saturation of the glass backdrop (CSS `saturate(1.5)`).
pub const GLASS_SATURATION: f32 = 1.5;

const BORDER: f32 = 1.;

/// The room for the children of a glass panel with its default border.
pub fn panel_inner_width(width: f32) -> f32 {
    (width - 2. * BORDER).max(0.)
}

/// Publishes the blurred art that glass surfaces paint behind themselves.
pub fn set_backdrop(img: Option<Arc<RenderImage>>) {
    BACKDROP.with(|b| *b.borrow_mut() = img);
}

/// The blurred art currently published (`None`: solid fallback).
pub fn backdrop() -> Option<Arc<RenderImage>> {
    // Solid / fully opaque panels never show the art, even if a stale one is published.
    if !theme::glass_shows_art() {
        return None;
    }
    BACKDROP.with(|b| b.borrow().clone())
}

/// Absolute layer filling its parent with the blurred art, aligned to the window and clipped to the parent's bounds with `radius` corners.
pub fn backdrop_layer(radius: f32) -> Option<Canvas<()>> {
    let img = backdrop()?;
    Some(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                // The stage under the views, not the window's frame (`ui::content_bounds`).
                let full = crate::ui::content_bounds(window);
                window.paint_image(bounds, full, Corners::all(px(radius)), img, 0, false).ok();
            },
        )
        .absolute()
        .inset_0(),
    )
}

/// The layers every glass surface starts with: blurred art (when available), the translucent fill and the 1px top highlight.
fn layers(radius: f32, layout_opacity: Option<f32>) -> [AnyElement; 4] {
    let inner = (radius - 1.).max(0.);
    let art = backdrop_layer(inner);
    let (fill, dim) = match (art.is_some(), layout_opacity) {
        (false, _) => (theme::glass_fill_solid(), theme::black_a(0.)),
        (true, Some(base)) => theme::layout_glass(base),
        (true, None) => (theme::glass_fill(), theme::glass_art_dim()),
    };
    [
        art.map(IntoElement::into_any_element).unwrap_or_else(|| div().into_any_element()),
        // The real backdrop is the dark, scrimmed Collection; the raw art is brighter.
        div().absolute().inset_0().rounded(px(inner)).bg(dim).into_any_element(),
        div().absolute().inset_0().rounded(px(inner)).bg(fill).into_any_element(),
        div().absolute().top_0().left(px(radius)).right(px(radius)).h(px(1.)).bg(theme::glass_highlight()).into_any_element(),
    ]
}

/// A glass surface with the given `shadow` and the glass layers.
fn surface(radius: f32, shadow: Vec<BoxShadow>, layout_opacity: Option<f32>) -> Div {
    let mut d = div().relative().rounded(px(radius)).border(px(BORDER)).border_color(theme::glass_border()).shadow(shadow);
    for l in layers(radius, layout_opacity) {
        d = d.child(l);
    }
    d
}

/// A big glass surface (popover, sheet, drawer, modal): border, big shadow and the glass layers.
pub fn glass_panel(radius: f32) -> Div {
    glass_panel_px(theme::radius(radius), None)
}

/// [`glass_panel`] with its corners `radius` px as they are (a radius the theme already scaled, such as a layout's `$card`).
pub fn glass_panel_px(radius: f32, layout_opacity: Option<f32>) -> Div {
    surface(radius.max(0.), theme::glass_shadow(), layout_opacity)
}

/// Compact glass surface for menus and dropdown lists (smaller shadow); `radius` scaled as [`glass_panel`]'s.
pub fn glass_menu_surface(radius: f32) -> Div {
    surface(theme::radius(radius), theme::glass_shadow_sm(), None)
}

/// Target size (physical px) of the glass backdrop request for a window of `w x h` logical px: the window size rounded to 32px steps, so resizing does not queue a new blur for every pixel (the result is ~1/5 of that anyway).
pub fn glass_target(w: f32, h: f32, scale: f32) -> (u32, u32) {
    let step = 32.;
    let q = |v: f32| (((v * scale) / step).round().max(1.) * step) as u32;
    (q(w), q(h))
}
