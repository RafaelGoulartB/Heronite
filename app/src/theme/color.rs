use gpui_kit::{hsla, rgb, rgba, Hsla, Rgba};
use heronite_data::appearance::{contrast as contrast_of, mix, readable_on, Palette, Rgb};
use heronite_themes::TokenId;

use super::pack::{rgba8_at, rgba8_to_rgba, token, token_rgba, with_scheme};
use super::{accent_rgb, contrast_a, custom_palette, high_contrast, is_light};

/// The light theme's ink: its text, lines and faint fills are this colour, as the dark theme's are white.
const INK_LIGHT: (u8, u8, u8) = (20, 26, 36);

// The light theme's surfaces are soft greys rather than white, so a big window of it does not glare: the panels (`SolidTint::Paper`, keep them equal), the page and the fade over the art a step darker, and what is lifted off a panel (popovers, the active tab, inputs) a step lighter.
pub(super) const LIGHT_PAPER: (u8, u8, u8) = (232, 234, 238);
pub(super) const LIGHT_PAGE: (u8, u8, u8) = (223, 227, 232);
pub(super) const LIGHT_LIFT: (u8, u8, u8) = (241, 243, 246);

/// `c` at alpha `a`.
pub(super) fn with_alpha((r, g, b): (u8, u8, u8), a: f32) -> Hsla {
    rgba_hsla(r, g, b, a)
}

/// `dark` on the dark theme, `light` on the light one.
fn pick(dark: u32, light: u32) -> Rgba {
    rgb(if is_light() { light } else { dark })
}

fn solid((r, g, b): Rgb) -> Rgba {
    rgb_a(r, g, b, 1.)
}

/// `custom` of the custom palette while it is drawn, else [`pick`].
fn cpick(dark: u32, light: u32, custom: impl FnOnce(&Palette) -> Rgb) -> Rgba {
    match custom_palette() {
        Some(p) => solid(custom(&p)),
        None => pick(dark, light),
    }
}

/// A status colour: [`pick`], moved until it reads on the custom panels.
fn status(dark: u32, light: u32) -> Rgba {
    let c = pick(dark, light);
    match custom_palette() {
        Some(p) => solid(readable_on(to_rgb8(c), &p.backgrounds(), p.light)),
        None => c,
    }
}

/// A theme's muted text, `t` of the way to its text (high contrast).
fn themed_muted(s: &heronite_themes::ResolvedScheme, t: f32) -> Rgba {
    if t <= 0. {
        return rgba8_to_rgba(s.muted);
    }
    solid(mix(s.muted.to_rgb(), s.text.to_rgb(), t))
}

fn to_rgb8(c: Rgba) -> Rgb {
    let to8 = |x: f32| (x * 255.).round().clamp(0., 255.) as u8;
    (to8(c.r), to8(c.g), to8(c.b))
}

/// `rgba(255,255,255,a)`
pub fn white_a(a: f32) -> Hsla {
    hsla(0., 0., 1., a)
}

/// `rgba(0,0,0,a)`
pub fn black_a(a: f32) -> Hsla {
    hsla(0., 0., 0., a)
}

/// `rgb(r,g,b)` with alpha.
pub fn rgb_a(r: u8, g: u8, b: u8, a: f32) -> Rgba {
    Rgba { r: r as f32 / 255., g: g as f32 / 255., b: b as f32 / 255., a }
}

/// `rgba(r,g,b,a)` as `Hsla` (what `white_a` returns).
pub fn rgba_hsla(r: u8, g: u8, b: u8, a: f32) -> Hsla {
    rgb_a(r, g, b, a).into()
}

/// The interface's ink at alpha `a`: white on the dark theme, near black on the light one.
pub fn ink_a(a: f32) -> Hsla {
    if let Some(c) = with_scheme(|_, s| rgba8_at(s.ink, a)) {
        return c;
    }
    if let Some(p) = custom_palette() {
        return with_alpha(p.text, a);
    }
    if is_light() {
        rgba_hsla(INK_LIGHT.0, INK_LIGHT.1, INK_LIGHT.2, a)
    } else {
        white_a(a)
    }
}

/// A recess darker than its surface (track, well): black at `a` on the dark theme, a quarter of that in ink on the light one.
pub fn recess_a(a: f32) -> Hsla {
    if is_light() {
        ink_a(a * 0.25)
    } else {
        black_a(a)
    }
}

/// Shadow at alpha `a`: black on the dark theme, softer ink on the light one.
pub fn shadow_a(a: f32) -> Hsla {
    if is_light() {
        rgba_hsla(INK_LIGHT.0, INK_LIGHT.1, INK_LIGHT.2, a * 0.4)
    } else {
        black_a(a)
    }
}

// Palette (`nord-dark` and its light counterpart).
pub fn page_bg() -> Rgba {
    if let Some(c) = with_scheme(|_, s| rgba8_to_rgba(s.page)) {
        return c;
    }
    if let Some(p) = custom_palette() {
        return solid(p.page);
    }
    if is_light() {
        rgb_a(LIGHT_PAGE.0, LIGHT_PAGE.1, LIGHT_PAGE.2, 1.)
    } else {
        rgb(0x07090c)
    }
}
/// The accent colour (`#a5dceb` unless Settings → Appearance changes it).
pub fn accent() -> Rgba {
    let (r, g, b) = accent_rgb();
    rgb_a(r, g, b, 1.)
}
/// Quiet large fills on dark surfaces without dimming text or small icons.
/// Preserve authored palettes and the label contrast on primary buttons.
pub fn accent_fill() -> Rgba {
    if is_light() || high_contrast() || custom_palette().is_some() || super::active_theme_is_light().is_some() {
        return accent();
    }
    let accent = accent_rgb();
    let ink = to_rgb8(on_accent());
    let fill = mix(accent, (30, 37, 46), 0.20);
    solid(if contrast_of(fill, ink) >= 4.5 { fill } else { accent })
}

/// A small change on hover keeps the original hue visible.
pub fn accent_overlay() -> Rgba {
    let (r, g, b) = accent_rgb();
    if is_light() {
        let sink = |c: u8| (c as f32 * 0.82).round() as u8;
        return rgb_a(sink(r), sink(g), sink(b), 1.);
    }
    let lift = |c: u8| (c as f32 + (255. - c as f32) * 0.14).round() as u8;
    rgb_a(lift(r), lift(g), lift(b), 1.)
}

/// The darkest light background text sits on: Lilac under a card's 5% ink.
const LIGHT_FLOOR: (u8, u8, u8) = (220, 216, 226);
/// The lightest dark card/panel surface text sits on.
const DARK_CEILING: (u8, u8, u8) = (32, 37, 45);

fn luminance((r, g, b): (u8, u8, u8)) -> f32 {
    let lin = |c: u8| {
        let c = c as f32 / 255.;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `c` with the same hue, darkened until it reads as text on the light theme (4.5:1 on its darkest card).
pub(super) fn readable_on_light(c: (u8, u8, u8)) -> (u8, u8, u8) {
    let to8 = |v: f32| (v * 255.).round().clamp(0., 255.) as u8;
    let mut hsl: Hsla = rgb_a(c.0, c.1, c.2, 1.).into();
    let mut out = c;
    while contrast(out, LIGHT_FLOOR) < 4.6 && hsl.l > 0. {
        hsl.l = (hsl.l - 0.02).max(0.);
        let v = hsl.to_rgb();
        out = (to8(v.r), to8(v.g), to8(v.b));
    }
    out
}

/// `c` as text or an icon on the interface: adjusted so it reads on both dark and light themes (status colours, a group's colour, gold stars).
pub fn readable(c: impl Into<Hsla>) -> Hsla {
    let c: Hsla = c.into();
    if let Some(p) = custom_palette() {
        let (r, g, b) = readable_on(to_rgb8(c.to_rgb()), &p.backgrounds(), p.light);
        return rgba_hsla(r, g, b, c.a);
    }
    let rgb8 = to_rgb8(c.to_rgb());
    let (r, g, b) = if is_light() { readable_on_light(rgb8) } else { readable_on(rgb8, &[DARK_CEILING], false) };
    rgba_hsla(r, g, b, c.a)
}

/// The accent at alpha `a`.
pub fn accent_alpha(a: f32) -> Rgba {
    let (r, g, b) = accent_rgb();
    rgb_a(r, g, b, a)
}

fn accent_a(a: f32) -> Hsla {
    accent_alpha(a).into()
}
pub fn navbar_background() -> Rgba {
    if let Some(c) = with_scheme(|_, s| rgba8_to_rgba(s.lift)) {
        return c;
    }
    cpick(0x2e3440, 0xf1f3f6, |p| p.lift)
}
pub fn background() -> Rgba {
    if let Some(c) = with_scheme(|_, s| rgba8_to_rgba(s.panel)) {
        return c;
    }
    cpick(0x191c22, 0xe8eaee, |p| p.panel)
}
/// Stronger fills for scales and large figures than for small status text.
/// A desktop theme's own semantic colours still take precedence.
pub fn scale_success() -> Rgba {
    with_scheme(|_, s| rgba8_to_rgba(s.success)).unwrap_or_else(|| status(0x3ecf8e, 0x146747))
}
pub fn scale_warning() -> Rgba {
    with_scheme(|_, s| rgba8_to_rgba(s.warning)).unwrap_or_else(|| status(0xf0a202, 0x745808))
}
pub fn scale_danger() -> Rgba {
    with_scheme(|_, s| rgba8_to_rgba(s.danger)).unwrap_or_else(|| status(0xe5534b, 0x9a3e48))
}

pub fn success() -> Rgba {
    if let Some(c) = with_scheme(|_, s| rgba8_to_rgba(s.success)) {
        return c;
    }
    status(0x94f1ab, 0x1a6946)
}
pub fn danger() -> Rgba {
    if let Some(c) = with_scheme(|_, s| rgba8_to_rgba(s.danger)) {
        return c;
    }
    status(0xbf616a, 0x9a3e48)
}
/// Something the user may want to do, not an error ("Restart Steam once").
pub fn warning() -> Rgba {
    if let Some(c) = with_scheme(|_, s| rgba8_to_rgba(s.warning)) {
        return c;
    }
    status(0xf5cd5b, 0x745808)
}
/// The gold of the RetroAchievements card (Settings → Achievements): its trophy, benefit icons and Sign in button, with `brand_gold_text` on the button; the same in both themes.
pub fn brand_gold() -> Rgba {
    rgb(0xf2c75c)
}
pub fn brand_gold_text() -> Rgba {
    rgb(0x2b1a07)
}
pub fn selected_ring() -> Rgba {
    if let Some(c) = with_scheme(|_, s| rgba8_to_rgba(s.selection_ring)) {
        return c;
    }
    cpick(0xe8dcc0, 0x2a313b, |p| p.text)
}

/// A console theme's colour (`console::look`) while console mode is on, else `default`.
fn themed(pick: fn() -> Option<Rgba>, default: u32) -> Rgba {
    if crate::console::active() {
        pick().unwrap_or_else(|| rgb(default))
    } else {
        rgb(default)
    }
}

/// Console mode with a light console theme on (dark text, washed-out art).
fn console_light() -> bool {
    crate::console::active() && crate::console::kit::light()
}

/// Console mode: dark surfaces, a light pill for the focused row, controller button colours (a console theme may replace them).
pub fn console_bg() -> Rgba {
    themed(crate::console::look::background, 0x0b0e13)
}
pub fn console_sidebar() -> Rgba {
    themed(crate::console::look::panel, 0x0e1218)
}
/// The in-game overlay's panels: the console sidebar, nearly opaque over the game.
pub fn overlay_fill() -> Rgba {
    rgba(0x0e1218f0)
}
/// A level bar of the overlay's mixer on the light focus pill, and muted.
pub fn overlay_bar_focus() -> Rgba {
    rgb(0x1976d2)
}
pub fn overlay_bar_muted() -> Rgba {
    rgb(0x6b7480)
}
pub fn console_focus() -> Rgba {
    if crate::console::active() {
        crate::console::look::focus()
    } else {
        rgb(0xeef2f7)
    }
}
pub fn console_on_focus() -> Rgba {
    themed(crate::console::look::focus_text, 0x0d1117)
}
pub fn console_on() -> Rgba {
    themed(crate::console::look::on, 0x3dd68c)
}
pub fn console_btn_a() -> Rgba {
    rgb(0x3ecf8e)
}
pub fn console_btn_b() -> Rgba {
    rgb(0xf0727a)
}
pub fn console_btn_x() -> Rgba {
    rgb(0x6cb6ff)
}
pub fn console_btn_y() -> Rgba {
    rgb(0xf5cd5b)
}
/// Replays and moments marked in-game: the yellow of the Y button that marks them.
pub fn replay() -> Rgba {
    console_btn_y()
}
/// [`replay`] at alpha `a` (rings, tints).
pub fn replay_alpha(a: f32) -> Rgba {
    Rgba { a, ..replay() }
}

/// Statistics charts: one colour per top game (most played first); the rest share [`chart_other`].
pub fn chart_series(i: usize) -> Rgba {
    match i {
        0 => rgb(0x3987e5),
        1 => rgb(0xd95926),
        2 => rgb(0x199e70),
        3 => rgb(0xc98500),
        4 => rgb(0xd55181),
        _ => rgb(0x9085e9),
    }
}
/// The colours a smart group can take (`#rrggbb` in `groups.json`), the charts' series, told apart on dark and light panels.
pub const GROUP_COLOURS: [&str; 6] = ["#3987e5", "#d95926", "#199e70", "#c98500", "#d55181", "#9085e9"];

/// The monogram tile of a metadata source without a logo (Settings → Metadata): its letters in this colour (through [`readable`]) on a tint of it.
pub fn source_colour(id: &str) -> Rgba {
    match id {
        "igdb" => rgb(0xb18cff),
        "lutris" => rgb(0xf0a202),
        "steamgriddb" => rgb(0x6cb6ff),
        "howlongtobeat" => rgb(0x2ec4b6),
        "protondb" => rgb(0xf0727a),
        "launchbox" => rgb(0x8bc34a),
        "libretro" => rgb(0xe8845a),
        _ => {
            let i = id.bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize)) % GROUP_COLOURS.len();
            parse_hex(GROUP_COLOURS[i]).unwrap_or_else(|| rgb(0x9085e9))
        }
    }
}

/// `#rrggbb` as a colour.
pub fn parse_hex(s: &str) -> Option<Rgba> {
    let hex = s.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
    u32::from_str_radix(hex, 16).ok().map(rgb)
}

pub fn chart_other() -> Hsla {
    ink_a(0.22)
}

/// Sequential blue ramp of the statistics heatmaps (`t` 0..=1, more = brighter).
pub fn chart_ramp(t: f32) -> Rgba {
    const RAMP: [u32; 10] = [0x0d366b, 0x104281, 0x184f95, 0x1c5cab, 0x256abf, 0x2a78d6, 0x3987e5, 0x5598e7, 0x6da7ec, 0x86b6ef];
    let i = (t.clamp(0., 1.) * (RAMP.len() - 1) as f32).round() as usize;
    rgb(RAMP[i])
}
/// Card fill under the river (also the line drawn between its bands).
pub fn river_gap() -> Rgba {
    rgb(0x121721)
}
/// Empty heatmap cell, and the free part of Storage's bars.
pub fn chart_empty() -> Hsla {
    ink_a(if is_light() { 0.08 } else { 0.05 })
}
/// Background of the Statistics page and the Year in review (the hero art fades into it).
pub fn stats_page_bg() -> Rgba {
    rgb(0x07090c)
}

/// Status colours (`statusColors.ts`).
pub fn status_color(slug: &str) -> Rgba {
    match slug {
        "playing" => rgb(0x3ecf8e),
        "plan-to-play" => rgb(0x6cb6ff),
        "on-hold" => rgb(0xf0a202),
        "played" => rgb(0x8b9cff),
        "endless" => rgb(0x2ec4b6),
        "beaten" => rgb(0xf4d35e),
        "completed" => rgb(0xc084fc),
        "abandoned" => rgb(0x9aa0a6),
        "not-played" => rgb(0x6b7280),
        _ => rgb(0xe5e7eb),
    }
}

/// Effective colour of a status: its custom `#rrggbb` colour when set and valid,
/// otherwise the default colour for its slug.
pub fn status_color_of(status: &heronite_data::models::CompletionStatus) -> Rgba {
    heronite_data::status::status_color_of(status).as_deref().and_then(parse_hex).unwrap_or_else(|| status_color(&status.slug))
}

/// Achievements: an ultra rare unlock and a game at 100% (darker on the light theme so it reads on paper).
pub fn achievement_gold() -> Rgba {
    if super::scheme::is_light() {
        rgb(0xa86b00)
    } else {
        rgb(0xf5c26b)
    }
}

/// The colour of an achievement's rarity tier ([`rarity_tier`]).
pub fn rarity_colour(tier: RarityTier) -> Rgba {
    let light = super::scheme::is_light();
    match tier {
        RarityTier::UltraRare => achievement_gold(),
        RarityTier::Rare => rgb(if light { 0x7c4dd6 } else { 0xc49bff }),
        RarityTier::Uncommon => rgb(if light { 0x1f6fc5 } else { 0x6cb6ff }),
        RarityTier::Common => text_muted(),
    }
}

/// An age rating chip's colour by the youngest age it is for (`None` = pending): green for young children, then yellow, orange and red, muted so the facts card does not shout (darker on the light theme).
pub fn age_tone(min_age: Option<u8>) -> Rgba {
    let light = super::scheme::is_light();
    match min_age {
        None => text_muted(),
        Some(0..=7) => rgb(if light { 0x3d7558 } else { 0x9cc7ae }),
        Some(8..=12) => rgb(if light { 0x766634 } else { 0xd3c48f }),
        Some(13..=16) => rgb(if light { 0x85593a } else { 0xd6ab89 }),
        Some(_) => rgb(if light { 0x8c4b4b } else { 0xd69a9a }),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RarityTier {
    UltraRare,
    Rare,
    Uncommon,
    Common,
}

/// The tier of a share of players (`0..=100`).
pub fn rarity_tier(percent: f32) -> RarityTier {
    match percent {
        p if p < 5. => RarityTier::UltraRare,
        p if p < 15. => RarityTier::Rare,
        p if p < 40. => RarityTier::Uncommon,
        _ => RarityTier::Common,
    }
}

// Text.
pub fn text_primary() -> Rgba {
    if let Some(c) = crate::console::active().then(crate::console::look::text).flatten() {
        return c;
    }
    if let Some(c) = with_scheme(|_, s| rgba8_to_rgba(s.text)) {
        return c;
    }
    cpick(0xe8edf4, 0x20262f, |p| p.text)
}
/// Captions, leads, labels above fields (`#9aa6b6`).
pub fn text_muted() -> Rgba {
    if let Some(c) = crate::console::active().then(crate::console::look::muted).flatten() {
        return c;
    }
    let hc = high_contrast();
    if let Some(c) = with_scheme(|_, s| themed_muted(s, if hc { 0.5 } else { 0. })) {
        return c;
    }
    if hc {
        cpick(0xc8d0dc, 0x333b46, |p| mix(p.muted, p.text, 0.5))
    } else {
        cpick(0x9aa6b6, 0x475262, |p| p.muted)
    }
}
/// Row descriptions (`#8c97a8`).
pub fn text_dim() -> Rgba {
    if console_light() {
        // A step under the muted text, still readable on the light panels.
        return crate::console::motion::mix(text_muted(), console_bg(), 0.18);
    }
    let hc = high_contrast();
    if let Some(c) = with_scheme(|_, s| themed_muted(s, if hc { 0.4 } else { 0. })) {
        return c;
    }
    if hc {
        cpick(0xbcc6d3, 0x3c434e, |p| mix(p.muted, p.text, 0.4))
    } else {
        cpick(0x8c97a8, 0x545d6d, |p| p.muted)
    }
}
/// Text a step above [`text_primary`]: active tabs and pills, titles over the Collection (white on the dark theme).
pub fn text_bright() -> Hsla {
    if console_light() {
        return text_primary().into();
    }
    if let Some(c) = with_scheme(|_, s| rgba8_to_rgba(s.bright).into()) {
        return c;
    }
    if let Some(p) = custom_palette() {
        return solid(p.text).into();
    }
    if is_light() {
        rgb(0x171c23).into()
    } else {
        white_a(1.)
    }
}
/// "Might not be writable", "Not enough disk space", a script's notes.
pub fn caution_text() -> Rgba {
    status(0xebcb8b, 0x745808)
}
pub fn code_text() -> Rgba {
    cpick(0xd8dee9, 0x222831, |p| p.text)
}
pub fn on_accent() -> Rgba {
    if let Some(c) = with_scheme(|_, s| rgba8_to_rgba(s.on_accent)) {
        return c;
    }
    if custom_palette().is_some() {
        // Whichever of near black and white reads better on the accent.
        let a = accent_rgb();
        let (dark, white) = ((12, 26, 32), (255, 255, 255));
        return solid(if contrast_of(a, dark) >= contrast_of(a, white) { dark } else { white });
    }
    pick(0x0c1a20, 0xffffff)
}

// Card (a group of rows) and its rows.
pub fn card_fill() -> Hsla {
    if let Some(c) = token(TokenId::CardFill) {
        return c;
    }
    ink_a(0.05)
}
pub fn card_border() -> Hsla {
    if let Some(c) = token(TokenId::CardBorder) {
        return c;
    }
    ink_a(if high_contrast() { 0.16 } else { 0.07 })
}
pub fn row_separator() -> Hsla {
    if let Some(c) = token(TokenId::RowSeparator) {
        return c;
    }
    ink_a(if high_contrast() { 0.14 } else { 0.06 })
}

pub fn toggle_off() -> Hsla {
    if let Some(c) = token(TokenId::ToggleOff) {
        return c;
    }
    ink_a(0.16)
}

// Buttons.
pub fn button_fill() -> Hsla {
    if let Some(c) = token(TokenId::ButtonFill) {
        return c;
    }
    ink_a(0.09)
}
pub fn button_fill_hover() -> Hsla {
    if let Some(c) = token(TokenId::ButtonFillHover) {
        return c;
    }
    ink_a(0.14)
}
pub fn button_border() -> Hsla {
    if let Some(c) = token(TokenId::ButtonBorder) {
        return c;
    }
    ink_a(if high_contrast() { 0.22 } else { 0.10 })
}
pub fn button_text() -> Rgba {
    if let Some(c) = token_rgba(TokenId::ButtonText) {
        return c;
    }
    cpick(0xeef2f7, 0x222831, |p| p.text)
}
pub fn danger_fill() -> Hsla {
    rgba_hsla(191, 97, 106, 0.20)
}
pub fn danger_fill_hover() -> Hsla {
    rgba_hsla(191, 97, 106, 0.30)
}
pub fn danger_text() -> Rgba {
    // Dark enough on a light card tinted by `danger_fill`.
    status(0xf2a5ad, 0xa01424)
}

// Segmented tabs.
pub fn seg_track() -> Hsla {
    if let Some(c) = token(TokenId::SegTrack) {
        return c;
    }
    recess_a(0.28)
}
/// The active tab, lifted off the track (white on the light theme).
pub fn seg_active() -> Hsla {
    if let Some(c) = token(TokenId::SegActive) {
        return c;
    }
    if let Some(p) = custom_palette() {
        return with_alpha(p.lift, 0.95);
    }
    if is_light() {
        with_alpha(LIGHT_LIFT, 0.95)
    } else {
        white_a(0.14)
    }
}
pub fn seg_text() -> Rgba {
    if let Some(c) = token_rgba(TokenId::SegText) {
        return c;
    }
    if high_contrast() {
        cpick(0xdde3eb, 0x252c35, |p| mix(p.muted, p.text, 0.7))
    } else {
        cpick(0xb5bfcc, 0x3a4453, |p| mix(p.muted, p.text, 0.35))
    }
}

// Inputs and selects: a dark well on the dark theme, a white field on the light one.
pub fn input_fill() -> Hsla {
    if let Some(c) = token(TokenId::InputFill) {
        return c;
    }
    if is_light() {
        with_alpha(custom_palette().map_or(LIGHT_LIFT, |p| p.lift), 0.6)
    } else {
        black_a(0.25)
    }
}
pub fn input_border() -> Hsla {
    if let Some(c) = token(TokenId::InputBorder) {
        return c;
    }
    match (is_light(), high_contrast()) {
        (false, hc) => white_a(if hc { 0.2 } else { 0.08 }),
        (true, hc) => ink_a(if hc { 0.3 } else { 0.14 }),
    }
}
/// Border of a focused input: the accent at 60%.
pub fn input_border_focus() -> Hsla {
    if let Some(c) = token(TokenId::InputBorderFocus) {
        return c;
    }
    let a = accent();
    Rgba { a: 0.6, ..a }.into()
}

// Side navigation pills and the accent tint of active items.
pub fn nav_text() -> Rgba {
    if let Some(c) = token_rgba(TokenId::NavText) {
        return c;
    }
    if high_contrast() {
        cpick(0xe2e7ee, 0x181d25, |p| p.text)
    } else {
        cpick(0xc3cbd8, 0x2b3341, |p| mix(p.muted, p.text, 0.6))
    }
}
pub fn accent_tint() -> Hsla {
    if let Some(c) = token(TokenId::AccentTint) {
        return c;
    }
    accent_a(if high_contrast() { 0.16 } else { 0.085 })
}
pub fn accent_tint_border() -> Hsla {
    if let Some(c) = token(TokenId::AccentTintBorder) {
        return c;
    }
    accent_a(if high_contrast() { 0.40 } else { 0.28 })
}
/// Fill and border of the journal's "Where I left off" card.
pub fn accent_wash() -> Hsla {
    if let Some(c) = token(TokenId::AccentWash) {
        return c;
    }
    accent_a(0.06)
}
pub fn accent_wash_border() -> Hsla {
    if let Some(c) = token(TokenId::AccentWashBorder) {
        return c;
    }
    accent_a(0.2)
}
pub fn menu_item_hover() -> Hsla {
    if let Some(c) = token(TokenId::MenuItemHover) {
        return c;
    }
    ink_a(0.07)
}

// Collection header: icons, search pill and filter chips stay faint over the art.
pub fn tool_icon() -> Hsla {
    if let Some(c) = token(TokenId::HeaderToolIcon) {
        return c;
    }
    ink_a(contrast_a(0.55))
}
pub fn search_fill() -> Hsla {
    if let Some(c) = token(TokenId::HeaderSearchFill) {
        return c;
    }
    ink_a(0.06)
}
pub fn search_fill_hover() -> Hsla {
    if let Some(c) = token(TokenId::HeaderSearchFillHover) {
        return c;
    }
    ink_a(0.09)
}
pub fn chip_fill() -> Hsla {
    if let Some(c) = token(TokenId::ChipFill) {
        return c;
    }
    ink_a(0.07)
}

/// The Collection's scrims over the art at alpha `a`: the dark page colour, or the light one (the light theme fades the art instead of darkening it).
pub fn stage_ink_a(a: f32) -> Hsla {
    if let Some(c) = with_scheme(|_, s| rgba8_at(s.page, a)) {
        return c;
    }
    if let Some(p) = custom_palette() {
        return with_alpha(p.page, a);
    }
    if is_light() {
        with_alpha(LIGHT_PAGE, a)
    } else {
        rgba_hsla(7, 9, 12, a)
    }
}

/// The strongest pill: white on the dark theme, ink on the light one (Play, the active half of the Focus / Grid switch).
pub fn solid_pill() -> Hsla {
    if let Some(c) = token(TokenId::SolidPill) {
        return c;
    }
    if let Some(p) = custom_palette() {
        return with_alpha(p.text, 0.88);
    }
    if is_light() {
        ink_a(0.85)
    } else {
        white_a(0.9)
    }
}
/// Text on a [`solid_pill`].
pub fn on_solid_pill() -> Rgba {
    if let Some(c) = token_rgba(TokenId::OnSolidPill) {
        return c;
    }
    cpick(0x0b0e13, 0xffffff, |p| p.panel)
}

/// The panels of "Getting started"'s picture of the Collection, Transparent.
pub fn preview_glass() -> Hsla {
    if let Some(p) = custom_palette() {
        return with_alpha(p.panel, 0.72);
    }
    if is_light() {
        with_alpha(LIGHT_PAPER, 0.72)
    } else {
        rgba_hsla(14, 18, 24, 0.62)
    }
}

/// An opaque card straight on the Collection (the welcome's load error).
pub fn opaque_card() -> Hsla {
    if let Some(c) = token(TokenId::OpaqueCard) {
        return c;
    }
    if let Some(p) = custom_palette() {
        return with_alpha(p.panel, 0.96);
    }
    if is_light() {
        with_alpha(LIGHT_PAPER, 0.96)
    } else {
        rgba_hsla(14, 18, 24, 0.96)
    }
}

/// A toast at the bottom of the Collection.
pub fn toast_fill() -> Hsla {
    if let Some(c) = token(TokenId::ToastFill) {
        return c;
    }
    if let Some(p) = custom_palette() {
        return with_alpha(p.lift, 0.96);
    }
    if is_light() {
        with_alpha(LIGHT_LIFT, 0.96)
    } else {
        rgba_hsla(18, 22, 28, 0.94)
    }
}

pub fn page_title() -> Rgba {
    if let Some(c) = token_rgba(TokenId::PageTitle) {
        return c;
    }
    text_primary()
}

/// What the grid drawer's art fades into (its glass, nearly opaque).
pub fn drawer_fade(a: f32) -> Hsla {
    // The theme's colour at its own alpha scaled as the caller's is (0.94 by default: the fade's stops).
    if let Some(c) = with_scheme(|_, s| {
        let t = s.token(TokenId::DrawerFade);
        rgba8_at(t, (t.alpha() * a / 0.94).clamp(0., 1.))
    }) {
        return c;
    }
    if let Some(p) = custom_palette() {
        return with_alpha(p.panel, a);
    }
    if is_light() {
        with_alpha(LIGHT_PAPER, a)
    } else {
        rgba_hsla(16, 20, 27, a)
    }
}

/// A button sitting on a picture (the grid drawer's close button).
pub fn art_button_fill() -> Hsla {
    if let Some(c) = token(TokenId::ArtButtonFill) {
        return c;
    }
    if let Some(p) = custom_palette() {
        return with_alpha(p.lift, 0.85);
    }
    if is_light() {
        with_alpha(LIGHT_LIFT, 0.85)
    } else {
        black_a(0.45)
    }
}

// Focus panel: Play, the round tool buttons, the cards and the chips of the details.
/// The Play button: a light pill on the dark theme, an ink one on the light.
pub fn play_fill() -> Rgba {
    if let Some(c) = token_rgba(TokenId::PlayFill) {
        return c;
    }
    cpick(0xf3f5f7, 0x2a313b, |p| p.text)
}
pub fn play_fill_hover() -> Rgba {
    if let Some(c) = token_rgba(TokenId::PlayFillHover) {
        return c;
    }
    cpick(0xffffff, 0x20262f, |p| mix(p.text, if p.light { (0, 0, 0) } else { (255, 255, 255) }, 0.15))
}
pub fn play_text() -> Rgba {
    if let Some(c) = token_rgba(TokenId::PlayText) {
        return c;
    }
    cpick(0x161616, 0xffffff, |p| p.panel)
}
pub fn play_note() -> Rgba {
    if let Some(c) = token_rgba(TokenId::PlayNote) {
        return c;
    }
    cpick(0x5a5f66, 0xb4bcc8, |p| mix(p.panel, p.text, 0.35))
}
/// A card of the focus panel over the art (`dense`: the facts card).
pub fn focus_card_fill(dense: bool) -> Hsla {
    if let Some(c) = token(if dense { TokenId::FocusCardDense } else { TokenId::FocusCard }) {
        return c;
    }
    if let Some(p) = custom_palette() {
        return with_alpha(if p.light { p.lift } else { p.panel }, if dense { 0.6 } else { 0.5 });
    }
    match (is_light(), dense) {
        (false, true) => rgba_hsla(18, 22, 28, 0.45),
        (false, false) => rgba_hsla(12, 14, 18, 0.5),
        (true, true) => with_alpha(LIGHT_LIFT, 0.6),
        (true, false) => with_alpha(LIGHT_LIFT, 0.5),
    }
}
/// Fill of a round button at `a` (`rgba(16,18,22,a)`; white on the light theme).
pub fn round_fill(a: f32) -> Hsla {
    // The theme's colour at its own alpha scaled as the caller's is (0.4 by default).
    if let Some(c) = with_scheme(|_, s| {
        let t = s.token(TokenId::RoundFill);
        rgba8_at(t, (t.alpha() * a / 0.4).clamp(0., 1.))
    }) {
        return c;
    }
    if let Some(p) = custom_palette() {
        return with_alpha(p.lift, a);
    }
    if is_light() {
        with_alpha(LIGHT_LIFT, a)
    } else {
        rgba_hsla(16, 18, 22, a)
    }
}
pub fn round_fill_hover() -> Hsla {
    if let Some(c) = token(TokenId::RoundFillHover) {
        return c;
    }
    if let Some(p) = custom_palette() {
        return with_alpha(mix(p.lift, p.text, 0.06), 0.95);
    }
    if is_light() {
        rgba_hsla(248, 249, 251, 0.95)
    } else {
        rgba_hsla(10, 12, 14, 0.9)
    }
}
pub fn round_icon() -> Rgba {
    if let Some(c) = token_rgba(TokenId::RoundIcon) {
        return c;
    }
    cpick(0xf4f6f8, 0x20262f, |p| p.text)
}
pub fn focus_chip_fill() -> Hsla {
    if let Some(c) = token(TokenId::FocusChip) {
        return c;
    }
    if is_light() {
        ink_a(0.08)
    } else {
        black_a(0.48)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{glass_border, glass_highlight, glass_shadow, panel_rgb, set_appearance, set_dark_only};
    use heronite_data::appearance::{Accent, Appearance, SolidTint, Theme};

    #[test]
    fn golden_token_table() {
        let _lock = crate::theme::test_lock();
        set_appearance(Appearance::default());
        set_dark_only(false);
        assert!(crate::theme::pack::active().is_none());
        let h = |c: Rgba| -> Hsla { c.into() };
        let ice = Accent::Ice.rgb().unwrap();
        let dark: Vec<(&str, Hsla, Hsla)> = vec![
            ("page_bg", h(page_bg()), h(rgb(0x07090c))),
            ("background", h(background()), h(rgb(0x191c22))),
            ("navbar_background", h(navbar_background()), h(rgb(0x2e3440))),
            ("accent", h(accent()), h(rgb_a(ice.0, ice.1, ice.2, 1.))),
            ("on_accent", h(on_accent()), h(rgb(0x0c1a20))),
            ("selected_ring", h(selected_ring()), h(rgb(0xe8dcc0))),
            ("success", h(success()), h(rgb(0x94f1ab))),
            ("warning", h(warning()), h(rgb(0xf5cd5b))),
            ("danger", h(danger()), h(rgb(0xbf616a))),
            ("text_primary", h(text_primary()), h(rgb(0xe8edf4))),
            ("text_muted", h(text_muted()), h(rgb(0x9aa6b6))),
            ("text_dim", h(text_dim()), h(rgb(0x8c97a8))),
            ("text_bright", text_bright(), white_a(1.)),
            ("ink_a", ink_a(0.3), white_a(0.3)),
            ("play_fill", h(play_fill()), h(rgb(0xf3f5f7))),
            ("play_fill_hover", h(play_fill_hover()), h(rgb(0xffffff))),
            ("play_text", h(play_text()), h(rgb(0x161616))),
            ("play_note", h(play_note()), h(rgb(0x5a5f66))),
            ("focus_card_fill", focus_card_fill(false), rgba_hsla(12, 14, 18, 0.5)),
            ("focus_card_fill dense", focus_card_fill(true), rgba_hsla(18, 22, 28, 0.45)),
            ("focus_chip_fill", focus_chip_fill(), black_a(0.48)),
            ("card_fill", card_fill(), white_a(0.05)),
            ("card_border", card_border(), white_a(0.07)),
            ("row_separator", row_separator(), white_a(0.06)),
            ("button_fill", button_fill(), white_a(0.09)),
            ("button_fill_hover", button_fill_hover(), white_a(0.14)),
            ("button_border", button_border(), white_a(0.10)),
            ("button_text", h(button_text()), h(rgb(0xeef2f7))),
            ("seg_track", seg_track(), black_a(0.28)),
            ("seg_active", seg_active(), white_a(0.14)),
            ("seg_text", h(seg_text()), h(rgb(0xb5bfcc))),
            ("input_fill", input_fill(), black_a(0.25)),
            ("input_border", input_border(), white_a(0.08)),
            ("input_border_focus", input_border_focus(), h(rgb_a(ice.0, ice.1, ice.2, 0.6))),
            ("nav_text", h(nav_text()), h(rgb(0xc3cbd8))),
            ("accent_tint", accent_tint(), h(rgb_a(ice.0, ice.1, ice.2, 0.085))),
            ("accent_tint_border", accent_tint_border(), h(rgb_a(ice.0, ice.1, ice.2, 0.28))),
            ("accent_wash", accent_wash(), h(rgb_a(ice.0, ice.1, ice.2, 0.06))),
            ("accent_wash_border", accent_wash_border(), h(rgb_a(ice.0, ice.1, ice.2, 0.2))),
            ("menu_item_hover", menu_item_hover(), white_a(0.07)),
            ("tool_icon", tool_icon(), white_a(0.55)),
            ("search_fill", search_fill(), white_a(0.06)),
            ("search_fill_hover", search_fill_hover(), white_a(0.09)),
            ("chip_fill", chip_fill(), white_a(0.07)),
            ("solid_pill", solid_pill(), white_a(0.9)),
            ("on_solid_pill", h(on_solid_pill()), h(rgb(0x0b0e13))),
            ("toast_fill", toast_fill(), rgba_hsla(18, 22, 28, 0.94)),
            ("page_title", h(page_title()), h(rgb(0xe8edf4))),
            ("drawer_fade", drawer_fade(0.5), rgba_hsla(16, 20, 27, 0.5)),
            ("art_button_fill", art_button_fill(), black_a(0.45)),
            ("round_fill", round_fill(0.4), rgba_hsla(16, 18, 22, 0.4)),
            ("round_fill_hover", round_fill_hover(), rgba_hsla(10, 12, 14, 0.9)),
            ("round_icon", h(round_icon()), h(rgb(0xf4f6f8))),
            ("opaque_card", opaque_card(), rgba_hsla(14, 18, 24, 0.96)),
            ("toggle_off", toggle_off(), white_a(0.16)),
            ("stage_ink_a", stage_ink_a(0.3), rgba_hsla(7, 9, 12, 0.3)),
            ("glass_border", glass_border(), white_a(0.11)),
            ("glass_highlight", glass_highlight(), white_a(0.08)),
            ("glass_shadow", glass_shadow()[0].color, black_a(0.45)),
        ];
        for (name, got, want) in dark {
            assert_eq!(got, want, "dark {name}");
        }
        assert_eq!(panel_rgb(), SolidTint::Slate.rgb());
        assert_eq!(crate::theme::radius_scale(), 1.);
        assert_eq!(crate::theme::r_card(), crate::theme::R_CARD);
        assert_eq!(crate::theme::r_item(), crate::theme::R_ITEM);
        assert_eq!(crate::theme::font_body(), "Cabin");
        assert_eq!(crate::theme::font_heading(), "Rubik");
        assert_eq!(crate::theme::font_mono(), crate::theme::FONT_MONO);
        assert_eq!(crate::theme::icon_path(crate::icons::Icon::PlayArrow), "icons/play-arrow.svg");

        set_appearance(Appearance { theme: Theme::Light, ..Appearance::default() });
        let light: Vec<(&str, Hsla, Hsla)> = vec![
            ("page_bg", h(page_bg()), with_alpha(LIGHT_PAGE, 1.)),
            ("background", h(background()), h(rgb(0xe8eaee))),
            ("navbar_background", h(navbar_background()), h(rgb(0xf1f3f6))),
            ("text_primary", h(text_primary()), h(rgb(0x20262f))),
            ("text_bright", text_bright(), h(rgb(0x171c23))),
            ("ink_a", ink_a(0.3), rgba_hsla(INK_LIGHT.0, INK_LIGHT.1, INK_LIGHT.2, 0.3)),
            ("on_accent", h(on_accent()), h(rgb(0xffffff))),
            ("seg_active", seg_active(), with_alpha(LIGHT_LIFT, 0.95)),
            ("input_fill", input_fill(), with_alpha(LIGHT_LIFT, 0.6)),
            ("solid_pill", solid_pill(), ink_a(0.85)),
            ("glass_border", glass_border(), ink_a(0.1)),
            ("glass_highlight", glass_highlight(), white_a(0.35)),
        ];
        for (name, got, want) in light {
            assert_eq!(got, want, "light {name}");
        }
        set_appearance(Appearance::default());
    }

    #[test]
    fn large_fills_keep_their_label_readable() {
        let _lock = crate::theme::test_lock();
        set_dark_only(false);
        for accent in [None, Accent::Ocean.rgb(), Some((122, 162, 202)), Some((145, 164, 185))] {
            set_appearance(Appearance { accent_own: accent, ..Appearance::default() });
            let fill = to_rgb8(accent_fill());
            assert!(contrast_of(fill, to_rgb8(on_accent())) >= 4.5);
            assert!(luminance(fill) <= luminance(accent_rgb()));
        }
        set_appearance(Appearance::default());
        assert_eq!(accent_rgb(), (0xa5, 0xdc, 0xeb));
        assert_eq!(to_rgb8(accent_fill()), (138, 183, 197));
        assert_eq!(Accent::Ice.rgb_light(), Some((25, 100, 121)));
        assert_ne!(accent_fill(), accent());
    }

    #[test]
    fn a_cover_accent_is_darkened_for_the_light_theme() {
        for hue in [0., 40., 60., 120., 200., 280.] {
            let v = hsla(hue / 360., 0.75, 0.74, 1.).to_rgb();
            let to8 = |x: f32| (x * 255.).round() as u8;
            let c = (to8(v.r), to8(v.g), to8(v.b));
            let dark = readable_on_light(c);
            assert!(contrast(dark, LIGHT_FLOOR) >= 4.5, "hue {hue}: {dark:?}");
            let h = |c: (u8, u8, u8)| Hsla::from(rgb_a(c.0, c.1, c.2, 1.)).h;
            assert!((h(dark) - h(c)).abs() < 0.02, "hue {hue} drifted");
        }
        assert_eq!(readable_on_light((0x19, 0x64, 0x79)), (0x19, 0x64, 0x79));
    }

    #[test]
    fn parse_hex_rejects_signs_and_status_colors_stay_readable() {
        let _lock = crate::theme::test_lock();
        assert_eq!(parse_hex("#+12345"), None);
        assert_eq!(parse_hex("#-12345"), None);
        assert_eq!(parse_hex("#123456"), Some(rgb(0x123456)));

        let mut st = heronite_data::status::default_statuses().into_iter().find(|s| s.id == "playing").unwrap();
        st.color = Some("#+12345".into());
        assert_eq!(status_color_of(&st), status_color("playing"));
        st.color = Some("#AA22CC".into());
        assert_eq!(status_color_of(&st), rgb(0xaa22cc));

        // Extreme dark colour stays readable on dark theme; extreme light colour on light theme.
        set_dark_only(false);
        set_appearance(Appearance { theme: Theme::Dark, ..Appearance::default() });
        let on_dark = to_rgb8(readable(rgb(0x000000)).to_rgb());
        assert!(contrast(on_dark, DARK_CEILING) >= 4.5, "black on dark: {on_dark:?}");

        set_appearance(Appearance { theme: Theme::Light, ..Appearance::default() });
        let on_light = to_rgb8(readable(rgb(0xffffff)).to_rgb());
        assert!(contrast(on_light, LIGHT_FLOOR) >= 4.5, "white on light: {on_light:?}");
        set_appearance(Appearance::default());
    }
}
