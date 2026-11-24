//! Colours as a theme writes them (`#rgb`, `#rrggbb`, `#rrggbbaa`) and the
//! stable public tokens a theme may set (`[tokens] "play.fill" = ...`): the
//! names are a contract with every theme ever written, so one is never
//! renamed or removed, only added.

/// An sRGB colour with alpha, 8 bits a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba8 {
    pub const BLACK: Rgba8 = Rgba8::rgb(0, 0, 0);
    pub const WHITE: Rgba8 = Rgba8::rgb(255, 255, 255);
    pub const TRANSPARENT: Rgba8 = Rgba8 { r: 0, g: 0, b: 0, a: 0 };

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// From the `(r, g, b)` of `heronite_data::appearance`, opaque.
    pub const fn from_rgb((r, g, b): (u8, u8, u8)) -> Self {
        Self::rgb(r, g, b)
    }

    /// Its `(r, g, b)`, alpha left out.
    pub const fn to_rgb(self) -> (u8, u8, u8) {
        (self.r, self.g, self.b)
    }

    /// The same colour at `alpha` (0..=1) of its own alpha.
    pub fn with_alpha(self, alpha: f32) -> Self {
        Self { a: (self.a as f32 * alpha.clamp(0., 1.)).round() as u8, ..self }
    }

    /// The same colour, opaque.
    pub const fn opaque(self) -> Self {
        Self { a: 255, ..self }
    }

    /// Its alpha, 0..=1.
    pub fn alpha(self) -> f32 {
        self.a as f32 / 255.
    }

    pub fn is_opaque(self) -> bool {
        self.a == 255
    }
}

/// `#rgb`, `#rrggbb` or `#rrggbbaa` (the `#` required, either case).
pub fn parse_hex_rgba(s: &str) -> Option<Rgba8> {
    let digits = s.strip_prefix('#')?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let pair = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    match digits.len() {
        3 => {
            let one = |i: usize| u8::from_str_radix(&digits[i..i + 1], 16).ok().map(|d| d * 17);
            Some(Rgba8::rgb(one(0)?, one(1)?, one(2)?))
        }
        6 => Some(Rgba8::rgb(pair(0)?, pair(2)?, pair(4)?)),
        8 => Some(Rgba8 { r: pair(0)?, g: pair(2)?, b: pair(4)?, a: pair(6)? }),
        _ => None,
    }
}

/// `#rrggbb` (alpha left out).
pub fn to_hex_rgb(c: Rgba8) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

/// `#rrggbbaa`.
pub fn to_hex_rgba(c: Rgba8) -> String {
    format!("#{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a)
}

macro_rules! tokens {
    ($($(#[$meta:meta])* $variant:ident = $key:literal),+ $(,)?) => {
        /// A stable public colour token a theme may set.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(usize)]
        pub enum TokenId {
            $($(#[$meta])* $variant),+
        }

        impl TokenId {
            /// Every token, in the order of their index.
            pub const ALL: &'static [TokenId] = &[$(TokenId::$variant),+];
            /// How many tokens there are (the size of a table of them).
            pub const COUNT: usize = Self::ALL.len();

            /// Its name in `theme.toml` (`"play.fill"`).
            pub fn as_str(self) -> &'static str {
                match self {
                    $(TokenId::$variant => $key),+
                }
            }

            /// The token named `s`, as `theme.toml` writes it.
            pub fn parse(s: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|t| t.as_str() == s)
            }

            /// Its place in a table of [`Self::COUNT`] values.
            pub fn index(self) -> usize {
                self as usize
            }
        }
    };
}

tokens! {
    /// The play button.
    PlayFill = "play.fill",
    PlayFillHover = "play.fill_hover",
    PlayText = "play.text",
    /// The line under the play button (last played, an update...).
    PlayNote = "play.note",
    /// The cards of the Focus view.
    FocusCard = "focus.card",
    FocusCardDense = "focus.card_dense",
    FocusChip = "focus.chip",
    CardFill = "card.fill",
    CardBorder = "card.border",
    RowSeparator = "row.separator",
    ButtonFill = "button.fill",
    ButtonFillHover = "button.fill_hover",
    ButtonBorder = "button.border",
    ButtonText = "button.text",
    /// Segmented controls.
    SegTrack = "seg.track",
    SegActive = "seg.active",
    SegText = "seg.text",
    InputFill = "input.fill",
    InputBorder = "input.border",
    InputBorderFocus = "input.border_focus",
    NavText = "nav.text",
    AccentTint = "accent.tint",
    AccentTintBorder = "accent.tint_border",
    AccentWash = "accent.wash",
    AccentWashBorder = "accent.wash_border",
    MenuItemHover = "menu.item_hover",
    HeaderToolIcon = "header.tool_icon",
    HeaderSearchFill = "header.search_fill",
    HeaderSearchFillHover = "header.search_fill_hover",
    ChipFill = "chip.fill",
    SolidPill = "solid.pill",
    /// Text on a [`TokenId::SolidPill`] (no dot: the name it shipped with).
    OnSolidPill = "on_solid_pill",
    ToastFill = "toast.fill",
    PageTitle = "page.title",
    DrawerFade = "drawer.fade",
    /// Buttons laid over a game's art.
    ArtButtonFill = "art.button_fill",
    RoundFill = "round.fill",
    RoundFillHover = "round.fill_hover",
    RoundIcon = "round.icon",
    OpaqueCard = "opaque.card",
    ToggleOff = "toggle.off",
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colours() {
        assert_eq!(parse_hex_rgba("#fff"), Some(Rgba8::WHITE));
        assert_eq!(parse_hex_rgba("#f2c464"), Some(Rgba8::rgb(0xf2, 0xc4, 0x64)));
        assert_eq!(parse_hex_rgba("#00E5FF1f"), Some(Rgba8 { r: 0, g: 0xe5, b: 0xff, a: 0x1f }));
        for bad in ["", "#", "fff", "#ffff", "#fffff", "#fffffff", "#ggg", "#ffffffff0", "# fff", "#+ff", "#ффф"] {
            assert_eq!(parse_hex_rgba(bad), None, "{bad}");
        }
        let c = Rgba8 { r: 1, g: 2, b: 254, a: 128 };
        assert_eq!(to_hex_rgb(c), "#0102fe");
        assert_eq!(to_hex_rgba(c), "#0102fe80");
        assert_eq!(parse_hex_rgba(&to_hex_rgba(c)), Some(c));
        assert_eq!(Rgba8::WHITE.with_alpha(0.5).a, 128);
    }

    #[test]
    fn the_41_stable_tokens() {
        assert_eq!(TokenId::COUNT, 41);
        for (i, t) in TokenId::ALL.iter().enumerate() {
            assert_eq!(t.index(), i);
            assert_eq!(TokenId::parse(t.as_str()), Some(*t));
        }
        assert_eq!(TokenId::parse("on_solid_pill"), Some(TokenId::OnSolidPill));
        assert_eq!(TokenId::parse("toggle.off"), Some(TokenId::ToggleOff));
        assert_eq!(TokenId::parse("play_fill"), None);
        let names: std::collections::HashSet<&str> = TokenId::ALL.iter().map(|t| t.as_str()).collect();
        assert_eq!(names.len(), TokenId::COUNT, "every name once");
    }
}
