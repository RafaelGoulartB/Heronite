use gpui_kit::{hsla, rgb};

use super::{accent, background, ink_a, is_light, navbar_background, text_primary};

/// Colours of the gpui-base primitives we reuse (inputs, textareas, sliders, scrollbars) so they match Heroic's controls on nord-dark, the light theme, or the active desktop theme.
pub fn apply_component_theme(cx: &mut gpui_kit::App) {
    use gpui_kit::base::{Theme, ThemeAppearance};
    let light = is_light();
    let t = Theme::global_mut(cx);
    t.appearance = if light { ThemeAppearance::Light } else { ThemeAppearance::Dark };
    let themed = super::active_theme_is_light().is_some();
    // The controls' highlight: the desktop theme's accent, else the app's blue.
    let highlight: gpui_kit::Hsla = if themed { accent().into() } else { rgb(0x1976d2).into() };
    let c = &mut t.tokens.colors;
    let foreground: gpui_kit::Hsla = text_primary().into();
    c.background = background().into();
    c.foreground = foreground;
    c.surface = navbar_background().into();
    c.surface_foreground = foreground;
    c.input = ink_a(0.18);
    c.ring = highlight;
    c.selection = hsla(210. / 360., 0.8, 0.5, 0.35);
    c.primary = highlight;
    c.accent = highlight;
    c.border = ink_a(0.12);
    c.muted_foreground = ink_a(0.38);
}
