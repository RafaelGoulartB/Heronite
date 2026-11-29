//! Font families and weights. A desktop theme that brings its own fonts
//! (`[fonts]`, registered with GPUI before it is drawn) replaces the app's.

use gpui_kit::SharedString;
use heronite_data::appearance::FontChoice;

/// GPUI's name for the desktop's interface font.
const SYSTEM_FONT: &str = ".SystemUIFont";

/// Family of the text (Settings → Appearance → Font).
pub fn font_body() -> SharedString {
    if let Some(f) = super::pack::font_ui() {
        return f;
    }
    match super::appearance().font {
        FontChoice::Default => "Cabin",
        FontChoice::Rubik => "Rubik",
        FontChoice::System => SYSTEM_FONT,
    }
    .into()
}

/// Family of the titles.
pub fn font_heading() -> SharedString {
    if let Some(f) = super::pack::font_display() {
        return f;
    }
    match super::appearance().font {
        FontChoice::Default | FontChoice::Rubik => "Rubik",
        FontChoice::System => SYSTEM_FONT,
    }
    .into()
}

/// Family of figures, logs and keyboard hints: the theme's mono font, else
/// [`FONT_MONO`].
#[allow(dead_code, reason = "read by the Appearance page and the themes dialog")]
pub fn font_mono() -> SharedString {
    super::pack::font_mono().unwrap_or(SharedString::new_static(FONT_MONO))
}

/// Keyboard hint chips, logs and the console's Mono font. Bundled (400 and 600,
/// `assets/fonts/`): Windows has no Noto Sans Mono and GPUI would fall back to
/// Segoe UI, which is not monospaced and sits the glyphs low in their line.
pub const FONT_MONO: &str = "Noto Sans Mono";

/// Heronite only ships the 400 weights of Rubik/Cabin; Chromium fakes bold for
/// CSS weights >= 600 and renders 500 as regular. The real 600 cut is the
/// closest match to that synthetic bold.
pub const W_REGULAR: gpui_kit::FontWeight = gpui_kit::FontWeight::NORMAL;
/// CSS `font-weight: 500`.
pub const W_500: gpui_kit::FontWeight = gpui_kit::FontWeight::NORMAL;
/// CSS `font-weight: 600 | 700`.
pub const W_BOLD: gpui_kit::FontWeight = gpui_kit::FontWeight::SEMIBOLD;
