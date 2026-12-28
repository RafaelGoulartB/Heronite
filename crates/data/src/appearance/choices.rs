//! The choices of Settings → Appearance that are one value out of a list.

macro_rules! choice {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident = $key:literal),+ $(,)? } default $default:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$vmeta])* $variant),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];
            pub const DEFAULT: $name = $name::$default;

            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $key),+
                }
            }

            pub fn parse(s: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|c| c.as_str() == s)
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::DEFAULT
            }
        }
    };
}

choice! {
    /// Colour of the selection, links, active controls and sliders.
    Accent {
        Ocean = "ocean",
        Ice = "ice",
        Sky = "sky",
        Mint = "mint",
        Amber = "amber",
        Coral = "coral",
        Rose = "rose",
        Lavender = "lavender",
        Game = "game",
        Desktop = "desktop",
    } default Ice
}

impl Accent {
    /// The colour of a preset; `None` for [`Accent::Game`] and
    /// [`Accent::Desktop`].
    pub fn rgb(self) -> Option<(u8, u8, u8)> {
        Some(match self {
            Self::Ocean => (0x84, 0xb5, 0xc5),
            Self::Ice => (0xa5, 0xdc, 0xeb),
            Self::Sky => (0x8f, 0xb8, 0xff),
            Self::Mint => (0x7e, 0xe0, 0xb5),
            Self::Amber => (0xff, 0xc4, 0x6b),
            Self::Coral => (0xff, 0x9e, 0x7c),
            Self::Rose => (0xff, 0x8f, 0xa3),
            Self::Lavender => (0xb9, 0xa6, 0xff),
            Self::Game | Self::Desktop => return None,
        })
    }

    /// Picked from the presets (not taken from the game or the desktop).
    pub fn is_preset(self) -> bool {
        self.rgb().is_some()
    }
}

impl Accent {
    /// The colour of a preset on the light theme: the same hue, dark enough
    /// for text on the light panels. `None` for [`Accent::Game`] and
    /// [`Accent::Desktop`].
    pub fn rgb_light(self) -> Option<(u8, u8, u8)> {
        Some(match self {
            Self::Ocean => (0x35, 0x62, 0x71),
            Self::Ice => (0x19, 0x64, 0x79),
            Self::Sky => (0x1f, 0x55, 0xc4),
            Self::Mint => (0x12, 0x6a, 0x44),
            Self::Amber => (0x86, 0x4f, 0x00),
            Self::Coral => (0xa0, 0x36, 0x12),
            Self::Rose => (0xa7, 0x30, 0x4e),
            Self::Lavender => (0x5e, 0x41, 0xd3),
            Self::Game | Self::Desktop => return None,
        })
    }
}

choice! {
    Theme {
        Dark = "dark",
        Light = "light",
        System = "system",
        Custom = "custom",
    } default Dark
}

choice! {
    FontChoice {
        Default = "default",
        Rubik = "rubik",
        System = "system",
    } default Default
}

choice! {
    /// Spacing between the covers of the list and the grid.
    Density {
        Comfortable = "comfortable",
        Compact = "compact",
    } default Comfortable
}

choice! {
    /// Corners of the covers in the list and the grid.
    Corners {
        Square = "square",
        Soft = "soft",
        Round = "round",
    } default Soft
}

impl Corners {
    /// Radius of the cover, in logical px.
    pub fn radius(self) -> f32 {
        match self {
            Self::Square => 2.,
            Self::Soft => 6.,
            Self::Round => 12.,
        }
    }
}

choice! {
    CoverLabel {
        /// The playtime, or the value the list is sorted by.
        Auto = "auto",
        Playtime = "playtime",
        LastPlayed = "lastPlayed",
        Status = "status",
        Title = "title",
        Nothing = "none",
    } default Auto
}

choice! {
    /// What a cover does under the pointer (the play bar shows either way).
    CoverHover {
        Nothing = "none",
        /// Rises a few px with a deeper shadow.
        Lift = "lift",
        /// Brightens, with a ring in the accent colour.
        Glow = "glow",
    } default Nothing
}

choice! {
    /// How a cover fills its place on the desktop or in a Console theme.
    CoverFit {
        /// Cropped to the Cover aspect, filling the place.
        Crop = "crop",
        Whole = "whole",
    } default Crop
}

choice! {
    CategoryStyle {
        /// A folded top-right corner in the first category's colour.
        Corner = "corner",
        /// A diagonal ribbon across the top-right corner (the first category).
        Ribbon = "ribbon",
        /// Small tags at the bottom-left, a dot of the category's colour in each.
        Tags = "tags",
        /// A coloured strip along the bottom, split between the categories.
        Band = "band",
        /// Round coloured badges with the categories' initials, by the star.
        Circles = "circles",
        /// Bookmark ribbons hanging from the top edge, on the right.
        Bookmarks = "bookmarks",
    } default Corner
}

choice! {
    BackgroundSource {
        GameArt = "art",
        Screenshot = "screenshot",
        Cover = "cover",
        Solid = "solid",
        /// A picture the user picked (copied to `AppPaths::custom_background`).
        Custom = "custom",
        Theme = "theme",
    } default GameArt
}

choice! {
    HomeBackground {
        Auto = "auto",
        Solid = "solid",
        /// A picture the user picked (copied to `AppPaths::home_background`).
        Custom = "custom",
        /// The art of a game of the Collection, picked at random.
        RandomArt = "random-art",
        RandomScreenshot = "random-screenshot",
        Theme = "theme",
    } default Auto
}

choice! {
    Motion {
        Full = "full",
        Reduced = "reduced",
        Off = "off",
    } default Full
}

choice! {
    /// How the header's tabs (the pages pinned in the ☰ menu) are drawn.
    TabStyle {
        /// Icon and name.
        Labels = "labels",
        /// The icon alone, the name in its tooltip.
        Icons = "icons",
    } default Icons
}

choice! {
    StartView {
        Last = "last",
        Focus = "focus",
        Grid = "grid",
        List = "list",
    } default Last
}

impl StartView {
    pub fn resolve(self, last: crate::ui_state::CollectionMode) -> crate::ui_state::CollectionMode {
        use crate::ui_state::CollectionMode;
        match self {
            Self::Last => last,
            Self::Focus => CollectionMode::Focus,
            Self::Grid => CollectionMode::Grid,
            Self::List => CollectionMode::List,
        }
    }
}

choice! {
    /// The blocks of a game's details (Focus panel and grid drawer).
    Section {
        Screenshots = "screenshots",
        Overview = "overview",
        Details = "details",
        /// The HowLongToBeat times (off: they are not looked up either).
        Hltb = "hltb",
        /// The achievements panel (it keeps to "Details"' column).
        Achievements = "achievements",
        Timeline = "timeline",
        Related = "related",
        /// The store's trailers and screenshots (off until turned on).
        Media = "media",
        Links = "links",
        /// The Steam DLC the account owns ([`DlcView`]).
        Dlc = "dlc",
    } default Overview
}

choice! {
    /// How the "DLC" section shows on a game's page.
    DlcView {
        /// A row of "Details".
        Line = "line",
        /// A section of its own.
        Card = "card",
    } default Line
}

/// Order and visibility of the [`Section`]s. In the Focus panel's two
/// columns "Details", "DLC", "How Long To Beat", "Achievements" and "Links"
/// stay in the side column; the others keep this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sections {
    order: [Section; SECTION_COUNT],
    /// Bit `1 << index in Section::ALL` set = hidden.
    hidden: u16,
}

const SECTION_COUNT: usize = 10;

const NEWER: [(Section, Section); 5] = [
    (Section::Achievements, Section::Details),
    (Section::Media, Section::Overview),
    (Section::Links, Section::Details),
    (Section::Hltb, Section::Details),
    (Section::Dlc, Section::Details),
];

const OFF_BY_DEFAULT: [Section; 2] = [Section::Media, Section::Links];

impl Sections {
    pub const DEFAULT: Sections = Sections {
        order: [
            Section::Screenshots,
            Section::Overview,
            Section::Media,
            Section::Details,
            Section::Dlc,
            Section::Hltb,
            Section::Links,
            Section::Achievements,
            Section::Timeline,
            Section::Related,
        ],
        hidden: Self::bit(Section::Media) | Self::bit(Section::Links),
    };

    const fn bit(s: Section) -> u16 {
        1 << s as u16
    }

    pub fn order(&self) -> [Section; SECTION_COUNT] {
        self.order
    }

    pub fn shown(&self, s: Section) -> bool {
        self.hidden & Self::bit(s) == 0
    }

    /// The shown sections, in order.
    pub fn visible(&self) -> impl Iterator<Item = Section> + '_ {
        self.order.into_iter().filter(|s| self.shown(*s))
    }

    pub fn toggled(mut self, s: Section) -> Self {
        self.hidden ^= Self::bit(s);
        self
    }

    /// `s` moved `delta` places (clamped to the ends).
    pub fn moved(mut self, s: Section, delta: i32) -> Self {
        if let Some(i) = self.order.iter().position(|x| *x == s) {
            let j = (i as i32 + delta).clamp(0, self.order.len() as i32 - 1) as usize;
            let item = self.order[i];
            if i < j {
                self.order.copy_within(i + 1..=j, i);
            } else {
                self.order.copy_within(j..i, j + 1);
            }
            self.order[j] = item;
        }
        self
    }

    /// From stored names: unknown names are dropped, missing sections are
    /// added at the end, except the ones newer than a stored order
    /// ([`NEWER`]), which go right under the section they belong with.
    pub fn from_names<'a>(order: impl IntoIterator<Item = &'a str>, hidden: impl IntoIterator<Item = &'a str>) -> Self {
        let mut seen: Vec<Section> = Vec::with_capacity(SECTION_COUNT);
        for s in order.into_iter().filter_map(Section::parse) {
            if !seen.contains(&s) {
                seen.push(s);
            }
        }
        let stored = seen.clone();
        for s in Self::DEFAULT.order {
            if !seen.contains(&s) && !NEWER.iter().any(|(n, _)| *n == s) {
                seen.push(s);
            }
        }
        for (s, after) in NEWER {
            if !seen.contains(&s) {
                let at = seen.iter().position(|x| *x == after).map_or(seen.len(), |i| i + 1);
                seen.insert(at, s);
            }
        }
        let mut out = Self { order: Self::DEFAULT.order, hidden: 0 };
        out.order.copy_from_slice(&seen[..SECTION_COUNT]);
        for s in hidden.into_iter().filter_map(Section::parse) {
            out.hidden |= Self::bit(s);
        }
        for s in OFF_BY_DEFAULT.into_iter().filter(|s| !stored.contains(s)) {
            out.hidden |= Self::bit(s);
        }
        out
    }

    pub fn hidden_names(&self) -> Vec<&'static str> {
        Section::ALL.iter().filter(|s| !self.shown(**s)).map(|s| s.as_str()).collect()
    }
}

impl Default for Sections {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_from_partial_names() {
        let s = Sections::from_names(["related", "bogus", "related", "overview"], ["details", "x"]);
        assert_eq!(
            s.order(),
            [
                Section::Related,
                Section::Overview,
                Section::Media,
                Section::Screenshots,
                Section::Details,
                Section::Dlc,
                Section::Hltb,
                Section::Links,
                Section::Achievements,
                Section::Timeline
            ]
        );
        assert!(!s.shown(Section::Details));
        assert!(!s.shown(Section::Media) && !s.shown(Section::Links));
        assert_eq!(Sections::from_names([], []), Sections::DEFAULT);
    }

    #[test]
    fn newer_sections_join_a_stored_order_where_they_belong() {
        let s = Sections::from_names(["timeline", "details", "screenshots", "overview", "related"], []);
        assert_eq!(
            s.order(),
            [
                Section::Timeline,
                Section::Details,
                Section::Dlc,
                Section::Hltb,
                Section::Links,
                Section::Achievements,
                Section::Screenshots,
                Section::Overview,
                Section::Media,
                Section::Related
            ]
        );
        assert!(s.shown(Section::Achievements), "Achievements was on before it was stored");
        assert!(s.shown(Section::Hltb), "How Long To Beat was on before it was stored");
        assert!(s.shown(Section::Dlc));
        assert!(!s.shown(Section::Links) && !s.shown(Section::Media));
        let kept = Sections::from_names(["achievements", "screenshots"], ["achievements"]);
        assert_eq!(kept.order()[0], Section::Achievements);
        assert!(!kept.shown(Section::Achievements));
    }
}
