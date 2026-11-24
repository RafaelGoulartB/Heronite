//! The choices of Settings → Appearance that are one value out of a list.
//! Each is stored by its `as_str` name; an unknown name gives the default,
//! which is always today's look.

/// A fieldless enum stored by name, with `ALL`, `DEFAULT`, `as_str` and `parse`.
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
        Ice = "ice",
        Sky = "sky",
        Mint = "mint",
        Amber = "amber",
        Coral = "coral",
        Rose = "rose",
        Lavender = "lavender",
        /// Taken from the selected game's art (the app falls back to `Ice`
        /// while there is none).
        Game = "game",
        /// The desktop's accent colour (the settings portal, KDE's or
        /// GNOME's; `Ice` while the desktop has none).
        Desktop = "desktop",
    } default Ice
}

impl Accent {
    /// The colour of a preset; `None` for [`Accent::Game`] and
    /// [`Accent::Desktop`].
    pub fn rgb(self) -> Option<(u8, u8, u8)> {
        Some(match self {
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
    /// Light or dark panels and text.
    Theme {
        Dark = "dark",
        Light = "light",
        /// The desktop's light or dark style.
        System = "system",
        /// The user's own colours (`Appearance::custom`).
        Custom = "custom",
    } default Dark
}

choice! {
    /// Font families of the interface.
    FontChoice {
        /// Cabin for text, Rubik for titles.
        Default = "default",
        /// Rubik for everything.
        Rubik = "rubik",
        /// The desktop's interface font.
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
    /// The line under each cover.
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
    /// How a cover fills its place in the grid and the Focus view.
    CoverFit {
        /// Cropped to the Cover aspect, filling the place.
        Crop = "crop",
        /// The whole picture in its own shape, centred in the place: the
        /// box art of a console game stays uncut.
        Whole = "whole",
    } default Crop
}

choice! {
    /// How a game's categories show on its cover, when they show
    /// ([`super::Appearance::cover_categories`]).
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
    /// The picture behind the Collection.
    BackgroundSource {
        /// The selected game's hero art.
        GameArt = "art",
        /// One of the player's screenshots of the selected game (the art when
        /// there are none).
        Screenshot = "screenshot",
        /// The selected game's cover, blurred.
        Cover = "cover",
        /// No picture: the panels' colour.
        Solid = "solid",
        /// A picture the user picked (copied to `AppPaths::custom_background`).
        Custom = "custom",
        /// The picture the active desktop theme brings (the game's art while
        /// no theme, or one without a picture, is active).
        Theme = "theme",
    } default GameArt
}

choice! {
    /// The picture behind the Collection while no game is selected (after
    /// Esc, or at start when the Collection opens with none).
    HomeBackground {
        /// Today's look: the picture of your own when the background is one,
        /// else nothing.
        Auto = "auto",
        /// No picture: the panels' colour.
        Solid = "solid",
        /// A picture the user picked (copied to `AppPaths::home_background`).
        Custom = "custom",
        /// The art of a game of the Collection, picked at random.
        RandomArt = "random-art",
        /// One of the player's screenshots, of any game, picked at random
        /// (a game's art while there are none).
        RandomScreenshot = "random-screenshot",
        /// The picture the active desktop theme brings ([`HomeBackground::Auto`]
        /// while no theme, or one without a picture, is active).
        Theme = "theme",
    } default Auto
}

choice! {
    /// Fades and transitions.
    Motion {
        Full = "full",
        /// Only the background's cross-fade.
        Reduced = "reduced",
        Off = "off",
    } default Full
}

choice! {
    /// The Collection view the app opens in.
    StartView {
        /// The one used last (`ui-state.json`'s `gridView`).
        Last = "last",
        Focus = "focus",
        Grid = "grid",
    } default Last
}

choice! {
    /// The blocks of a game's details (Focus panel and grid drawer).
    Section {
        Screenshots = "screenshots",
        Overview = "overview",
        Details = "details",
        /// The achievements panel (it keeps to "Details"' column).
        Achievements = "achievements",
        Timeline = "timeline",
        Related = "related",
        /// The store's trailers and screenshots (off until turned on).
        Media = "media",
        /// The game's store pages and sites, as a row of icons (off until
        /// turned on; it keeps to "Details"' column).
        Links = "links",
    } default Overview
}

/// Order and visibility of the [`Section`]s. In the Focus panel's two
/// columns "Details", "Achievements" and "Links" stay in the side column; the
/// others keep this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sections {
    order: [Section; SECTION_COUNT],
    /// Bit `1 << index in Section::ALL` set = hidden.
    hidden: u16,
}

const SECTION_COUNT: usize = 8;

/// Sections newer than a stored order, and the one each joins it right after.
const NEWER: [(Section, Section); 3] =
    [(Section::Achievements, Section::Details), (Section::Media, Section::Overview), (Section::Links, Section::Details)];

/// Sections that start hidden: they fetch from the internet (the store's
/// videos) or add to a page that already worked without them.
const OFF_BY_DEFAULT: [Section; 2] = [Section::Media, Section::Links];

impl Sections {
    pub const DEFAULT: Sections = Sections {
        order: [
            Section::Screenshots,
            Section::Overview,
            Section::Media,
            Section::Details,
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
    /// A missing section that starts hidden ([`OFF_BY_DEFAULT`]) is hidden.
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
    fn names_round_trip() {
        for a in Accent::ALL {
            assert_eq!(Accent::parse(a.as_str()), Some(*a));
        }
        for s in Section::ALL {
            assert_eq!(Section::parse(s.as_str()), Some(*s));
        }
        for t in Theme::ALL {
            assert_eq!(Theme::parse(t.as_str()), Some(*t));
        }
        assert_eq!(CoverLabel::parse("lastPlayed"), Some(CoverLabel::LastPlayed));
        assert_eq!(Motion::parse("slow"), None);
        assert_eq!(Theme::parse("auto"), None);
    }

    #[test]
    fn sections_move_and_hide() {
        let s = Sections::DEFAULT.moved(Section::Related, -10);
        assert_eq!(s.order()[0], Section::Related);
        assert_eq!(s.order()[1], Section::Screenshots);
        let s = s.moved(Section::Related, 2);
        assert_eq!(s.order()[..3], [Section::Screenshots, Section::Overview, Section::Related]);
        let s = s.toggled(Section::Timeline);
        assert!(!s.shown(Section::Timeline));
        assert_eq!(s.visible().count(), 5);
        assert_eq!(s.hidden_names(), ["timeline", "media", "links"]);
        assert!(s.toggled(Section::Timeline).shown(Section::Timeline));
    }

    #[test]
    fn store_media_and_links_start_hidden() {
        assert!(!Sections::DEFAULT.shown(Section::Media));
        assert!(!Sections::DEFAULT.shown(Section::Links));
        assert_eq!(Sections::DEFAULT.visible().count(), 6);
        let on = Sections::DEFAULT.toggled(Section::Media).toggled(Section::Links);
        let names: Vec<&str> = on.order().iter().map(|s| s.as_str()).collect();
        let back = Sections::from_names(names, on.hidden_names());
        assert_eq!(back, on, "once stored, they stay as the user left them");
    }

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
                Section::Links,
                Section::Achievements,
                Section::Screenshots,
                Section::Overview,
                Section::Media,
                Section::Related
            ]
        );
        assert!(s.shown(Section::Achievements), "Achievements was on before it was stored");
        assert!(!s.shown(Section::Links) && !s.shown(Section::Media));
        let kept = Sections::from_names(["achievements", "screenshots"], ["achievements"]);
        assert_eq!(kept.order()[0], Section::Achievements);
        assert!(!kept.shown(Section::Achievements));
    }
}
