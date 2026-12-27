use gpui_kit::{px, Pixels, Styled};

// Collection layout.
pub const HEADER_H: Pixels = px(42.);
pub const LIST_COL_W: f32 = 432.; // 27rem
pub const LIST_COL_W_MD: f32 = 296.; // 18.5rem (container <= 1100px)
pub const LIST_COL_W_SM: f32 = 156.; // 9.75rem (container <= 780px)
pub const CARD_W: f32 = 125.;
pub const CARD_GAP_X: f32 = 12.;
pub const CARD_GAP_Y: f32 = 12.8;
pub const TOOL_BTN: Pixels = px(32.);
pub const TOOL_ICON: Pixels = px(18.4);

// Radii.
pub const R_POPOVER: f32 = 20.;
pub const R_MENU: f32 = 14.;
pub const R_SHEET: f32 = 26.;
pub const R_DRAWER: f32 = 24.;
pub const R_CARD: f32 = 16.;
pub const R_TILE: f32 = 14.;
pub const R_INPUT: f32 = 12.;
pub const R_ITEM: f32 = 10.;

/// The radius `base` (px) as the desktop theme being drawn scales it (`[geometry] radius_scale`); `base` with none.
pub fn radius(base: f32) -> f32 {
    (base * super::pack::radius_scale()).max(0.)
}

pub fn control_radius() -> Option<f32> {
    super::scheme::with_drawn_theme(|t| t.and_then(|t| t.control_radius))
}

/// Keep the app's pill unless a desktop theme opts in to a different radius.
pub fn control_corners<E: Styled>(el: E) -> E {
    match control_radius() {
        Some(r) => el.rounded(px(r)),
        None => el.rounded_full(),
    }
}

/// [`R_CARD`], scaled by the theme ([`radius`]).
#[allow(dead_code, reason = "read by the Appearance page and the themes dialog")]
pub fn r_card() -> f32 {
    radius(R_CARD)
}
/// [`R_ITEM`], scaled by the theme.
pub fn r_item() -> f32 {
    radius(R_ITEM)
}
/// [`R_TILE`], scaled by the theme.
#[allow(dead_code, reason = "read by the Appearance page and the themes dialog")]
pub fn r_tile() -> f32 {
    radius(R_TILE)
}
/// [`R_DRAWER`], scaled by the theme.
#[allow(dead_code, reason = "read by the Appearance page and the themes dialog")]
pub fn r_drawer() -> f32 {
    radius(R_DRAWER)
}
/// [`R_POPOVER`], scaled by the theme.
#[allow(dead_code, reason = "read by the Appearance page and the themes dialog")]
pub fn r_popover() -> f32 {
    radius(R_POPOVER)
}
/// [`R_MENU`], scaled by the theme.
#[allow(dead_code, reason = "read by the Appearance page and the themes dialog")]
pub fn r_menu() -> f32 {
    radius(R_MENU)
}
/// [`R_SHEET`], scaled by the theme.
#[allow(dead_code, reason = "read by the Appearance page and the themes dialog")]
pub fn r_sheet() -> f32 {
    radius(R_SHEET)
}
/// [`R_INPUT`], scaled by the theme.
#[allow(dead_code, reason = "read by the Appearance page and the themes dialog")]
pub fn r_input() -> f32 {
    radius(R_INPUT)
}

/// Toggle switch: 40x24 pill, 18px knob inset 3px.
pub const TOGGLE_W: f32 = 40.;
pub const TOGGLE_H: f32 = 24.;
pub const TOGGLE_KNOB: f32 = 18.;

/// Buttons are pills, 36px high (30px small).
pub const BUTTON_H: f32 = 36.;
pub const BUTTON_H_SM: f32 = 30.;

pub const INPUT_H: f32 = 40.;
