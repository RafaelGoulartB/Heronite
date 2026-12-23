use gpui_kit::prelude::*;
use gpui_kit::*;

use super::backdrop::{StageArt, CROSS_FADE};

/// `--collection-bg-dim` / `--collection-bg-scrim` (fractions, not %).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scrim {
    pub dim: f32,
    pub scrim: f32,
}

fn ink(a: f32) -> Hsla {
    crate::theme::stage_ink_a(a.clamp(0., 1.))
}

fn base_fade(dim: f32) -> f32 {
    if crate::theme::is_light() {
        LIGHT_FADE_FLOOR + (1. - LIGHT_FADE_FLOOR) * dim
    } else {
        dim
    }
}

const LIGHT_FADE_FLOOR: f32 = 0.45;

/// Bands for one multi-stop gradient: `(start%, end%, alpha_start, alpha_end)`.
fn bands(stops: &[(f32, f32)], scale: f32) -> Vec<(f32, f32, f32)> {
    stops.windows(2).map(|w| ((w[1].0 - w[0].0) / 100., w[0].1 * scale, w[1].1 * scale)).collect()
}

fn gradient_row(angle: f32, stops: &[(f32, f32)], scale: f32) -> Div {
    let horizontal = angle == 90.;
    let mut layer = div().absolute().inset_0().flex();
    layer = if horizontal { layer.flex_row() } else { layer.flex_col() };
    for (frac, a0, a1) in bands(stops, scale) {
        let band = div().flex_none().bg(linear_gradient(angle, linear_color_stop(ink(a0), 0.), linear_color_stop(ink(a1), 1.)));
        let band = if horizontal { band.h_full().w(relative(frac)) } else { band.w_full().h(relative(frac)) };
        layer = layer.child(band);
    }
    layer
}

pub fn scrim_layers(s: Scrim) -> Div {
    div()
        .absolute()
        .inset_0()
        .child(div().absolute().inset_0().bg(ink(base_fade(s.dim))))
        // Dark under the list column, then an even floor under the details:
        // no lighter dip in the middle, where the overview sits on the art.
        .child(gradient_row(90., &[(0., 0.82), (18., 0.6), (32., 0.34), (100., 0.28)], s.scrim))
        .child(gradient_row(180., &[(0., 0.42), (24., 0.14), (62., 0.2), (100., 0.62)], s.scrim))
}

pub fn solid(s: Scrim) -> AnyElement {
    let (r, g, b) = crate::theme::panel_rgb();
    div().absolute().inset_0().bg(crate::theme::rgb_a(r, g, b, 1.)).child(scrim_layers(s)).into_any_element()
}

/// The stage.
pub(super) fn stage(art: Option<StageArt>, s: Scrim, opacity: f32) -> AnyElement {
    let opacity = opacity.clamp(0., 1.);
    let Some(StageArt { picture, image, before }) = art else {
        return div().absolute().inset_0().into_any_element();
    };
    let layer = |src: ImageSource| img(src).absolute().inset_0().size_full().object_fit(ObjectFit::Cover).opacity(opacity);
    let fade = || Animation::new(CROSS_FADE).with_max_fps(60.);
    div()
        .absolute()
        .inset_0()
        // The picture before it stays under the new one until that covers it.
        .children(before.map(|src| {
            layer(src).with_animation(ElementId::Name(format!("stage-before-{picture}").into()), fade(), move |el, t| {
                el.opacity((1. - t * t * t) * opacity)
            })
        }))
        .child({
            let el = layer(image);
            // `img.loaded { transition: opacity 500ms }`
            if crate::theme::fades() {
                el.with_animation(ElementId::Name(format!("stage-{picture}").into()), fade(), move |el, t| el.opacity(t * opacity))
                    .into_any_element()
            } else {
                el.into_any_element()
            }
        })
        .child(scrim_layers(s))
        .into_any_element()
}

pub fn theme_gradient() -> Option<AnyElement> {
    let (angle, stops) = crate::theme::pack::with_scheme(|theme, _| {
        let bg = &theme.background;
        if bg.gradient_stops.len() < 2 {
            return None;
        }
        let stops: Vec<Hsla> = bg.gradient_stops.iter().map(|c| crate::theme::rgba8_to_hsla(*c)).collect();
        Some((bg.gradient_angle, stops))
    })
    .flatten()?;
    let layer = div().absolute().inset_0();
    Some(
        match stops.as_slice() {
            [] | [_] => return None,
            [a, b] => layer.bg(linear_gradient(angle, linear_color_stop(*a, 0.), linear_color_stop(*b, 1.))),
            many => layer.child(super::theme_layout::bands(angle, many, 0.)),
        }
        .into_any_element(),
    )
}

const VIGNETTE_REACH: f32 = 0.24;

pub fn vignette() -> Option<AnyElement> {
    let v = crate::theme::pack::with_scheme(|theme, _| theme.background.vignette.clamp(0., 1.))?;
    if v <= 0.01 {
        return None;
    }
    let edge = |angle: f32| linear_gradient(angle, linear_color_stop(ink(v * 0.85), 0.), linear_color_stop(ink(0.), 1.));
    let reach = relative(VIGNETTE_REACH);
    Some(
        div()
            .absolute()
            .inset_0()
            .child(div().absolute().top_0().left_0().right_0().h(reach).bg(edge(180.)))
            .child(div().absolute().bottom_0().left_0().right_0().h(reach).bg(edge(0.)))
            .child(div().absolute().top_0().bottom_0().left_0().w(reach).bg(edge(90.)))
            .child(div().absolute().top_0().bottom_0().right_0().w(reach).bg(edge(270.)))
            .into_any_element(),
    )
}
