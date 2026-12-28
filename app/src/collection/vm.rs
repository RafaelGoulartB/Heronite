use std::borrow::Cow;
use std::sync::Arc;

use gpui_kit::{Hsla, Pixels, Rgba, SharedString};
use heronite_data::ui_state::UiState;
use heronite_i18n::tr;

use crate::icons::Icon;

/// The line under a card's cover (`data::caption`).
#[derive(Clone)]
pub(super) struct Caption {
    pub icon: Icon,
    pub text: SharedString,
    /// The game has no value for the sort ("Never played", "Not rated").
    pub muted: bool,
    /// The user's rating, drawn instead of the text.
    pub rating: Option<u8>,
    /// Colour of the icon (a status's), else the text's.
    pub tint: Option<Hsla>,
}

#[derive(Clone)]
pub(super) struct CardVm {
    pub key: SharedString,
    pub title: SharedString,
    /// The playtime, or the value the list is sorted by.
    pub caption: Caption,
    pub installed: bool,
    pub install_action: super::install_options::InstallAction,
    pub playing: bool,
    /// Hidden in Heroic and shown because "Show hidden games" is on.
    pub hidden: bool,
    pub favourite: bool,
    /// Index into the images the view keeps (cover chain id).
    pub cover_key: SharedString,
    pub copies: usize,
    /// Shared by the Steam Family: the owner's name (empty when unknown).
    pub family: Option<SharedString>,
}

impl CardVm {
    pub(super) fn primary_icon(&self) -> Icon {
        if self.playing {
            Icon::StopCircle
        } else if self.installed {
            Icon::PlayCircle
        } else {
            match self.install_action.button().1 {
                Icon::Download => Icon::InstallCircle,
                icon => icon,
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct GroupVm {
    pub id: SharedString,
    pub name: SharedString,
    pub color: Rgba,
    /// Field icon of a header that is not a status (no colour dot then).
    pub icon: Option<Icon>,
    pub cards: Vec<Arc<CardVm>>,
    pub collapsed: bool,
    /// False when the list is not grouped (one flat grid).
    pub show_header: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GroupFold {
    ExpandAll,
    CollapseAll,
}

impl GroupFold {
    pub const ALL: [Self; 2] = [Self::ExpandAll, Self::CollapseAll];

    /// A single button folds any open groups, then opens them all on the next click.
    pub(super) fn primary(groups: &[GroupVm]) -> Option<Self> {
        [Self::CollapseAll, Self::ExpandAll].into_iter().find(|action| action.enabled(groups))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::ExpandAll => tr!("Expand all groups"),
            Self::CollapseAll => tr!("Collapse all groups"),
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Self::ExpandAll => "Ctrl ↓",
            Self::CollapseAll => "Ctrl ↑",
        }
    }

    pub(super) fn tooltip(self) -> String {
        let label = match self {
            Self::ExpandAll => tr!("Expand all"),
            Self::CollapseAll => tr!("Collapse all"),
        };
        format!("{label} · {}", self.shortcut())
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::ExpandAll => Icon::ExpandAll,
            Self::CollapseAll => Icon::CollapseAll,
        }
    }

    fn changes(self, g: &GroupVm) -> bool {
        g.show_header && g.collapsed != (self == Self::CollapseAll)
    }

    pub(super) fn enabled(self, groups: &[GroupVm]) -> bool {
        groups.iter().any(|g| self.changes(g))
    }

    /// Leave other groupings and groups outside the current search or filters alone.
    pub(super) fn apply(self, groups: &mut [GroupVm], ui: &mut UiState) -> bool {
        let mut changed = false;
        for g in groups.iter_mut().filter(|g| self.changes(g)) {
            g.collapsed = self == Self::CollapseAll;
            if g.collapsed {
                ui.collapsed_groups.insert(g.id.to_string());
            } else {
                ui.collapsed_groups.remove(g.id.as_ref());
            }
            changed = true;
        }
        changed
    }
}

/// Rows of the virtual list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ListItem {
    Header { group: usize },
    Row { group: usize, start: usize },
    End,
}

pub(super) fn build_items(groups: &[GroupVm], columns: usize) -> Vec<ListItem> {
    let mut items = Vec::new();
    for (gi, g) in groups.iter().enumerate() {
        if g.show_header {
            items.push(ListItem::Header { group: gi });
        }
        if g.collapsed && g.show_header {
            continue;
        }
        let mut start = 0;
        while start < g.cards.len() {
            items.push(ListItem::Row { group: gi, start });
            start += columns;
        }
    }
    items.push(ListItem::End);
    items
}

/// The group and the card that show one of `keys`: a game, then the copies
/// it may be grouped with (they have one card between them).
pub(super) fn card_of(groups: &[GroupVm], keys: &[SharedString]) -> Option<(usize, SharedString)> {
    keys.iter().find_map(|key| {
        let group = groups.iter().position(|g| g.cards.iter().any(|c| c.key == *key))?;
        Some((group, key.clone()))
    })
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ScrollAnchor {
    group: SharedString,
    card: Option<SharedString>,
    start: usize,
    offset: Pixels,
}

pub(super) fn scroll_anchor(items: &[ListItem], groups: &[GroupVm], ix: usize, offset: Pixels) -> Option<ScrollAnchor> {
    match *items.get(ix)? {
        ListItem::Header { group } => Some(ScrollAnchor { group: groups[group].id.clone(), card: None, start: 0, offset }),
        ListItem::Row { group, start } => {
            let g = &groups[group];
            Some(ScrollAnchor { group: g.id.clone(), card: Some(g.cards.get(start)?.key.clone()), start, offset })
        }
        ListItem::End => None,
    }
}

/// Where `anchor` lives in the rebuilt `items`, with the offset to keep.
pub(super) fn resolve_anchor(items: &[ListItem], groups: &[GroupVm], columns: usize, anchor: &ScrollAnchor) -> Option<(usize, Pixels)> {
    let gi = groups.iter().position(|g| g.id == anchor.group)?;
    let header = || items.iter().position(|it| *it == ListItem::Header { group: gi }).map(|ix| (ix, Pixels::ZERO));
    let Some(card) = &anchor.card else {
        return header().map(|(ix, _)| (ix, anchor.offset));
    };
    let Some(pos) = groups[gi].cards.iter().position(|c| c.key == *card) else { return header() };
    let start = pos / columns.max(1) * columns.max(1);
    match items.iter().position(|it| *it == ListItem::Row { group: gi, start }) {
        Some(ix) => Some((ix, if start == anchor.start { anchor.offset } else { Pixels::ZERO })),
        None => header(),
    }
}

#[derive(Clone)]
pub(super) enum DetailValue {
    Text(SharedString),
    /// Added to the desktop rows at render time, never stored in FocusVm.
    Extension(Box<crate::ui::hui::GameFieldRow>),
    /// Chips; `facet` makes them clickable filters (`"developer"`, ...).
    Chips {
        values: Vec<SharedString>,
        facet: Option<&'static str>,
    },
    Folder {
        path: SharedString,
        size: Option<SharedString>,
    },
    /// The names of the game's DLC; the row opens all of them.
    Dlc(Vec<SharedString>),
    /// One of the user's own fields.
    Custom {
        id: String,
        value: SharedString,
        /// What the chip filters by; a long text is no chip.
        filter: Option<SharedString>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DetailField {
    Developer,
    Publisher,
    Series,
    LastPlayed,
    Playtime,
    Folders,
    Features,
    Themes,
    GameModes,
    Platforms,
    Genres,
    SteamTags,
    ItchCollections,
    AgeRating,
    Notes,
    /// Switched in Settings → Game sections, outside `ALL`.
    Dlc,
    /// Each has its own switch ([`custom_row_key`]), outside `ALL`.
    Custom,
    /// Each has its own switch in Extensions → UI & Activity, outside `ALL`.
    Extension,
}

impl DetailField {
    /// In the order Details shows them.
    pub const ALL: [DetailField; 15] = [
        Self::Developer,
        Self::Publisher,
        Self::Series,
        Self::LastPlayed,
        Self::Playtime,
        Self::Folders,
        Self::Features,
        Self::Themes,
        Self::GameModes,
        Self::Platforms,
        Self::Genres,
        Self::SteamTags,
        Self::ItchCollections,
        Self::AgeRating,
        Self::Notes,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Developer => "developer",
            Self::Publisher => "publisher",
            Self::Series => "series",
            Self::LastPlayed => "lastPlayed",
            Self::Playtime => "playtime",
            Self::Folders => "folders",
            Self::Features => "features",
            Self::Themes => "themes",
            Self::GameModes => "gameModes",
            Self::Platforms => "platforms",
            // Its rows were labelled Tags: the key stays, so a hidden row stays hidden.
            Self::Genres => "tags",
            Self::SteamTags => "steamTags",
            Self::ItchCollections => "itchCollections",
            Self::AgeRating => "ageRating",
            Self::Notes => "notes",
            Self::Dlc => "dlc",
            Self::Custom => "custom",
            Self::Extension => "extensions",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Developer => tr!("Developer"),
            Self::Publisher => tr!("Publisher"),
            Self::Series => tr!("Series"),
            Self::LastPlayed => tr!("Last Played"),
            Self::Playtime => tr!("Playtime"),
            Self::Folders => tr!("Folders"),
            Self::Features => tr!("Features"),
            Self::Themes => tr!("Themes"),
            Self::GameModes => tr!("Game modes"),
            Self::Platforms => tr!("Platforms"),
            Self::Genres => tr!("Genres"),
            Self::SteamTags => tr!("Steam tags"),
            Self::ItchCollections => tr!("itch.io collections"),
            Self::AgeRating => tr!("Age rating"),
            Self::Notes => tr!("Notes"),
            Self::Dlc => tr!("DLC"),
            Self::Custom => tr!("Custom fields"),
            Self::Extension => tr!("Extensions"),
        }
    }
}

#[derive(Clone)]
pub(super) struct DetailRow {
    pub field: DetailField,
    pub label: SharedString,
    pub value: DetailValue,
    /// Border-top separator (`.is-split`).
    pub split: bool,
}

impl DetailRow {
    /// Its name in `UiState::detail_rows_hidden`.
    pub fn key(&self) -> Cow<'static, str> {
        match &self.value {
            DetailValue::Custom { id, .. } => custom_row_key(id).into(),
            _ => self.field.key().into(),
        }
    }
}

/// [`DetailRow::key`] of the user's field `id`.
pub(super) fn custom_row_key(id: &str) -> String {
    format!("custom:{id}")
}

#[derive(Clone, Default)]
pub(super) struct HltbVm {
    pub main: Option<f32>,
    pub extra: Option<f32>,
    pub complete: Option<f32>,
    pub played_hours: f32,
    /// The game's page on HowLongToBeat.
    pub link: Option<SharedString>,
    /// HowLongToBeat's name for it, when not the game's.
    pub name: Option<SharedString>,
    /// Matched by a similar name only.
    pub close: bool,
    /// Picked by the user.
    pub manual: bool,
}

/// A game of "Related games": its cover, title and a line about it.
#[derive(Clone)]
pub(super) struct RelatedGameVm {
    pub key: SharedString,
    pub title: SharedString,
    pub cover_key: SharedString,
    /// Colour of its status, `None` without one.
    pub status_color: Option<Rgba>,
    /// The time played, else its status ("Plan to Play", "Never played").
    pub line: SharedString,
}

#[derive(Clone)]
pub(super) struct RelatedGroupVm {
    pub title: SharedString,
    pub games: Vec<RelatedGameVm>,
}

#[derive(Clone)]
pub(super) struct StatusVm {
    pub id: SharedString,
    pub name: SharedString,
    pub color: Rgba,
}

/// The age rating of the facts card (`heronite_data::age_rating`).
#[derive(Clone)]
pub(super) struct AgeVm {
    /// "ESRB".
    pub board: SharedString,
    /// "T", "12", "MA 15+".
    pub badge: SharedString,
    /// "Teen", "Ages 12 and up".
    pub title: SharedString,
    /// The reasons, joined ("Blood, Mild Violence"); empty when none came.
    pub reasons: SharedString,
    pub min_age: Option<u8>,
}

#[derive(Clone)]
pub(super) struct FocusVm {
    pub key: SharedString,
    pub title: SharedString,
    pub meta_line: SharedString,
    pub cover_key: SharedString,
    pub overview: Option<SharedString>,
    /// Steam store description (takes precedence over `overview`).
    pub overview_html: Option<Arc<Vec<super::html::Block>>>,
    pub related: Vec<RelatedGroupVm>,
    pub details: Vec<DetailRow>,
    /// `None`: no board rated the game.
    pub age: Option<AgeVm>,
    /// Settings → Metadata → "Show age ratings": the facts card has its row.
    pub age_shown: bool,
    pub hltb: Option<HltbVm>,
    /// HowLongToBeat was asked about the game (with no `hltb`: no times).
    pub hltb_checked: bool,
    /// The HowLongToBeat game the times are of.
    pub hltb_game_id: Option<u64>,
    /// Release year, for the HowLongToBeat search.
    pub release_year: Option<i32>,
    /// Current status (left column selector), `None` when the stored id is unknown.
    pub status: Option<StatusVm>,
    /// Critic score of the left column's facts card, `0..=100`.
    pub score: Option<f64>,
    /// Where the score comes from ("IGDB", "Steam"), `None` when typed by hand.
    pub score_source: Option<SharedString>,
    /// "Library" of the facts card: Steam, Epic, GOG...
    pub library: SharedString,
    /// The console or computer an emulated game runs on.
    pub system: Option<SharedString>,
    /// The emulator that starts it.
    pub emulator: Option<SharedString>,
    pub install_size: Option<SharedString>,
    pub installed: bool,
    pub playing: bool,
    pub favourite: bool,
    /// "12h 27m", the same as the Playtime row of Details.
    pub playtime: SharedString,
    pub last_played: Option<SharedString>,
}

/// A group of `cards` for tests elsewhere in the Collection.
#[cfg(test)]
pub(super) fn test_group(id: &str, cards: &[&str], collapsed: bool) -> GroupVm {
    tests::group(id, cards, collapsed)
}

#[cfg(test)]
mod tests {
    use gpui_kit::px;

    use super::*;

    pub(super) fn group(id: &str, cards: &[&str], collapsed: bool) -> GroupVm {
        let card = |key: &str| {
            Arc::new(CardVm {
                key: key.to_string().into(),
                title: key.to_string().into(),
                caption: Caption { icon: Icon::Add, text: "".into(), muted: false, rating: None, tint: None },
                installed: true,
                install_action: Default::default(),
                playing: false,
                hidden: false,
                favourite: false,
                cover_key: "".into(),
                copies: 0,
                family: None,
            })
        };
        GroupVm {
            id: id.to_string().into(),
            name: id.to_string().into(),
            color: Rgba { r: 0., g: 0., b: 0., a: 1. },
            icon: None,
            cards: cards.iter().map(|k| card(k)).collect(),
            collapsed,
            show_header: true,
        }
    }

    fn at(groups: &[GroupVm], columns: usize, ix: usize, offset: f32) -> Option<ScrollAnchor> {
        scroll_anchor(&build_items(groups, columns), groups, ix, px(offset))
    }

    #[test]
    fn a_grouped_copy_is_shown_by_the_card_of_its_group() {
        let groups = [group("a", &["epic_1"], false), group("b", &["steam_2"], true)];
        let shown = |keys: &[&str]| card_of(&groups, &keys.iter().map(|k| k.to_string().into()).collect::<Vec<_>>());
        assert_eq!(shown(&["epic_2", "steam_2"]), Some((1, "steam_2".into())));
        assert_eq!(shown(&["epic_1", "steam_2"]), Some((0, "epic_1".into())), "its own card first");
        assert_eq!(shown(&["gog_3"]), None);
    }

    #[test]
    fn same_rows_keep_the_pixel_offset() {
        let groups = [group("a", &["1", "2", "3", "4", "5"], false), group("b", &["6", "7"], false)];
        let anchor = at(&groups, 2, 2, 17.).unwrap();
        let items = build_items(&groups, 2);
        assert_eq!(resolve_anchor(&items, &groups, 2, &anchor), Some((2, px(17.))));
    }

    #[test]
    fn a_new_column_count_lands_on_the_row_with_the_card() {
        let groups = [group("a", &["1", "2", "3", "4", "5", "6"], false)];
        let anchor = at(&groups, 2, 3, 9.).unwrap(); // row of cards 5 and 6
        let items = build_items(&groups, 3);
        assert_eq!(resolve_anchor(&items, &groups, 3, &anchor), Some((2, Pixels::ZERO)));
    }

    #[test]
    fn a_collapsed_group_falls_back_to_its_header() {
        let anchor = at(&[group("a", &["1", "2"], false)], 4, 1, 3.).unwrap();
        let groups = [group("x", &["9"], false), group("a", &["1", "2"], true)];
        let items = build_items(&groups, 4);
        assert_eq!(resolve_anchor(&items, &groups, 4, &anchor), Some((2, Pixels::ZERO)));
    }

    #[test]
    fn the_group_button_tracks_the_next_action_without_flat_or_empty_lists() {
        use GroupFold::{CollapseAll, ExpandAll};
        assert_eq!(GroupFold::primary(&[]), None);
        let mut groups = [group("one", &["1"], false), group("two", &["2"], false)];
        assert_eq!(GroupFold::primary(&groups), Some(CollapseAll));
        groups[0].collapsed = true;
        assert_eq!(GroupFold::primary(&groups), Some(CollapseAll));
        groups[1].collapsed = true;
        assert_eq!(GroupFold::primary(&groups), Some(ExpandAll));
        groups[0].show_header = false;
        assert_eq!(GroupFold::primary(&groups[..1]), None);
    }

    #[test]
    fn folding_changes_only_the_current_groups_and_keeps_their_headers() {
        use GroupFold::{CollapseAll, ExpandAll};
        let mut ui = UiState::default();
        ui.collapsed_groups.extend(["platform:ps1", "platform:filtered", "genre:rpg"].map(str::to_owned));
        let mut groups = [group("platform:ps1", &["1"], true), group("platform:snes", &["2", "3"], false)];
        assert!(ExpandAll.enabled(&groups) && CollapseAll.enabled(&groups));
        assert!(CollapseAll.apply(&mut groups, &mut ui));
        assert_eq!(build_items(&groups, 2), [ListItem::Header { group: 0 }, ListItem::Header { group: 1 }, ListItem::End]);
        assert!(ui.collapsed_groups.contains("platform:snes"));
        assert!(!CollapseAll.enabled(&groups));
        assert!(!CollapseAll.apply(&mut groups, &mut ui));

        assert!(ExpandAll.apply(&mut groups, &mut ui));
        assert!(!ExpandAll.enabled(&groups));
        assert_eq!(build_items(&groups, 2).len(), 5);
        assert_eq!(ui.collapsed_groups, ["platform:filtered", "genre:rpg"].map(str::to_owned).into());

        let mut flat = [GroupVm { show_header: false, ..group("all", &["1"], false) }];
        assert!(!CollapseAll.enabled(&flat));
        assert!(!CollapseAll.apply(&mut flat, &mut ui));
        assert!(!ui.collapsed_groups.contains("all"));
    }

    #[test]
    fn a_moved_card_keeps_its_row_and_a_filtered_out_one_falls_back_to_the_header() {
        let anchor = at(&[group("a", &["1", "2"], false)], 4, 1, 3.).unwrap();
        let groups = [group("a", &["2", "3", "4", "5", "1"], false)];
        let items = build_items(&groups, 4);
        assert_eq!(resolve_anchor(&items, &groups, 4, &anchor), Some((2, Pixels::ZERO)));
        let groups = [group("a", &["7"], false)];
        let items = build_items(&groups, 4);
        assert_eq!(resolve_anchor(&items, &groups, 4, &anchor), Some((0, Pixels::ZERO)));
    }

    #[test]
    fn headers_keep_their_offset_and_gone_groups_or_the_end_have_none() {
        let groups = [group("a", &["1"], false), group("b", &["2"], false)];
        let anchor = at(&groups, 4, 2, 5.).unwrap();
        assert_eq!(anchor.card, None);
        assert_eq!(resolve_anchor(&build_items(&groups, 4), &groups, 4, &anchor), Some((2, px(5.))));
        let anchor = at(&[group("a", &["1"], false)], 4, 1, 0.).unwrap();
        let groups = [group("b", &["1"], false)];
        assert_eq!(resolve_anchor(&build_items(&groups, 4), &groups, 4, &anchor), None);
        assert_eq!(at(&[group("a", &["1"], false)], 4, 2, 0.), None);
    }
}
