use serde::{Deserialize, Serialize};

use crate::console_theme::{ConsolePrefs, ConsoleTheme, GridPanel, GridPanelArt, Layout, TileShape};
use crate::models::MetadataSettings;
use crate::paths::{AppPaths, DataPaths};
use crate::settings::CoverAspect;

/// A cover shape. JSON: `"tall"`, `"square"`, `"wide"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CoverFamily {
    #[default]
    Tall,
    Square,
    Wide,
}

impl CoverFamily {
    pub const ALL: [CoverFamily; 3] = [Self::Tall, Self::Square, Self::Wide];
    /// The families beside the tall cover: the ones that can be switched off.
    pub const EXTRA: [CoverFamily; 2] = [Self::Square, Self::Wide];

    pub fn id(self) -> &'static str {
        match self {
            Self::Tall => "tall",
            Self::Square => "square",
            Self::Wide => "wide",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.id() == id)
    }

    /// Its field id in the merge, `fieldSources`, `fieldPriority`, locks and
    /// `fieldsOff`. The tall one keeps `cover`, so saved priorities and
    /// switches keep their meaning.
    pub fn field(self) -> &'static str {
        match self {
            Self::Tall => "cover",
            Self::Square => "coverSquare",
            Self::Wide => "coverWide",
        }
    }

    pub fn from_field(field: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.field() == field)
    }

    /// The key of its address in a `metadata.json` record and in `art.json`.
    pub fn json_key(self) -> &'static str {
        match self {
            Self::Tall => "coverUrl",
            Self::Square => "coverSquareUrl",
            Self::Wide => "coverWideUrl",
        }
    }

    /// Width / height of the family's pictures (Tall: Steam's 2:3; Wide: 16:9).
    pub fn aspect(self) -> f32 {
        match self {
            Self::Tall => 2. / 3.,
            Self::Square => 1.,
            Self::Wide => 16. / 9.,
        }
    }
}

impl CoverAspect {
    /// The family whose picture this aspect shows.
    pub fn family(self) -> CoverFamily {
        match self {
            Self::Steam | Self::Igdb | Self::Gog | Self::Dvd => CoverFamily::Tall,
            Self::Square => CoverFamily::Square,
            Self::Banner => CoverFamily::Wide,
        }
    }
}

impl TileShape {
    /// The family a console tile of this shape draws.
    pub fn family(self) -> CoverFamily {
        match self {
            Self::Portrait => CoverFamily::Tall,
            Self::Square => CoverFamily::Square,
            Self::Landscape => CoverFamily::Wide,
        }
    }
}

/// The families a console theme draws: its tiles' shape, plus the tiles a
/// layout draws in shapes of its own (Xbox: a wide tile and square ones;
/// Grid: a wide cover in its right-hand panel when chosen; Dashboard: the
/// covers chosen for its tiles).
pub fn console_families(theme: &ConsoleTheme) -> Vec<CoverFamily> {
    let mut out = vec![theme.tiles.shape.family()];
    if theme.uses(Layout::Xbox) {
        out.extend([CoverFamily::Wide, CoverFamily::Square, CoverFamily::Tall]);
    }
    if (theme.uses(Layout::Grid) || theme.uses(Layout::Worlds))
        && theme.layouts.grid_panel == GridPanel::Right
        && theme.layouts.grid_panel_art == GridPanelArt::Wide
    {
        out.push(CoverFamily::Wide);
    }
    if let Some(shape) = theme.layouts.dashboard.art.shape().filter(|_| theme.uses(Layout::Dashboard)) {
        out.push(shape.family());
    }
    out.sort();
    out.dedup();
    out
}

/// What uses a family.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FamilyUser {
    DesktopCovers,
    DesktopDetails,
    Console { theme: String, whole: bool },
}

/// One family: who uses it and whether the user keeps it anyway.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FamilyState {
    pub family: CoverFamily,
    pub used_by: Vec<FamilyUser>,
    pub kept_by_choice: bool,
}

impl FamilyState {
    pub fn in_use(&self) -> bool {
        !self.used_by.is_empty()
    }

    /// Whether Console mode uses this family and crops its fallback pictures.
    pub fn console_crops(&self) -> bool {
        self.used_by.iter().any(|u| matches!(u, FamilyUser::Console { whole: false, .. }))
    }

    /// Every view using this family shows the whole picture.
    pub fn shown_whole(&self, desktop_whole: bool) -> bool {
        self.in_use()
            && self.used_by.iter().all(|u| match u {
                FamilyUser::DesktopCovers | FamilyUser::DesktopDetails => desktop_whole,
                FamilyUser::Console { whole, .. } => *whole,
            })
    }

    /// Fetches fill it: in use, or kept by choice.
    pub fn kept(&self) -> bool {
        self.in_use() || self.kept_by_choice
    }
}

/// Which families an installation keeps and why (see the module docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverFamilies {
    pub states: Vec<FamilyState>,
}

impl CoverFamilies {
    /// From the desktop's aspect, the families the user keeps and the console
    /// theme in use (`None`: no console mode).
    pub fn compute(aspect: CoverAspect, keep: &[CoverFamily], console: Option<&ConsoleTheme>) -> Self {
        let console_uses = console.map(console_families).unwrap_or_default();
        let states = CoverFamily::ALL
            .into_iter()
            .map(|family| {
                let mut used_by = Vec::new();
                if aspect.family() == family {
                    used_by.push(FamilyUser::DesktopCovers);
                }
                if family == CoverFamily::Tall {
                    used_by.push(FamilyUser::DesktopDetails);
                }
                if let Some(theme) = console.filter(|_| console_uses.contains(&family)) {
                    used_by.push(FamilyUser::Console { theme: theme.name.clone(), whole: theme.tiles.whole_covers() });
                }
                FamilyState { family, used_by, kept_by_choice: family != CoverFamily::Tall && keep.contains(&family) }
            })
            .collect();
        Self { states }
    }

    /// From the settings and the console theme of the data folder `paths`
    /// (its app state: `AppPaths::for_data`). Unreadable files give defaults.
    pub fn load(paths: &DataPaths) -> Self {
        let settings = crate::settings::load(paths).unwrap_or_default();
        let console = ConsolePrefs::load(&AppPaths::for_data(paths));
        Self::compute(settings.cover_aspect, &kept_by_choice(&settings.metadata), Some(&console.theme))
    }

    pub fn state(&self, family: CoverFamily) -> &FamilyState {
        self.states.iter().find(|s| s.family == family).expect("one state per family")
    }

    pub fn is_kept(&self, family: CoverFamily) -> bool {
        self.state(family).kept()
    }

    pub fn is_in_use(&self, family: CoverFamily) -> bool {
        self.state(family).in_use()
    }

    /// The families fetches fill, in [`CoverFamily::ALL`] order (always
    /// with the tall one).
    pub fn kept(&self) -> Vec<CoverFamily> {
        self.states.iter().filter(|s| s.kept()).map(|s| s.family).collect()
    }

    /// The families some view draws.
    pub fn in_use(&self) -> Vec<CoverFamily> {
        self.states.iter().filter(|s| s.in_use()).map(|s| s.family).collect()
    }

    /// The fields of the kept families beside the tall cover (`coverSquare`,
    /// `coverWide`): what a fetch adds to `METADATA_FIELDS`.
    pub fn kept_extra_fields(&self) -> Vec<&'static str> {
        self.kept().into_iter().filter(|f| *f != CoverFamily::Tall).map(CoverFamily::field).collect()
    }
}

/// The families listed in `keepCoverFamilies` (unknown ids left out).
pub fn kept_by_choice(m: &MetadataSettings) -> Vec<CoverFamily> {
    m.keep_cover_families.iter().filter_map(|id| CoverFamily::parse(id)).filter(|f| *f != CoverFamily::Tall).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dashboard_draws_the_covers_chosen_for_it() {
        use crate::console_theme::{presets, DashboardArt};
        use CoverFamily::{Square, Tall};
        let mut hub = presets::by_id("hub").unwrap();
        assert_eq!(console_families(&hub), [Tall], "the game's art is no cover family");
        hub.tiles.shape = TileShape::Portrait;
        hub.layouts.dashboard.art = DashboardArt::Square;
        assert_eq!(console_families(&hub), [Tall, Square]);
        hub.tabs.retain(|t| t.layout != Layout::Dashboard);
        assert_eq!(console_families(&hub), [Tall], "no Dashboard tab, no square covers");
    }

    #[test]
    fn a_fallback_is_whole_only_if_all_its_views_show_it_whole() {
        use crate::appearance::CoverFit;
        let mut t = ConsoleTheme::default();
        t.tiles.shape = TileShape::Square;
        let square = |t: &ConsoleTheme, aspect| CoverFamilies::compute(aspect, &[], Some(t)).state(CoverFamily::Square).clone();
        assert!(square(&t, CoverAspect::Square).console_crops());
        assert!(!square(&t, CoverAspect::Square).shown_whole(true));
        t.tiles.fit = CoverFit::Whole;
        assert!(!square(&t, CoverAspect::Square).console_crops());
        assert!(square(&t, CoverAspect::Square).shown_whole(true));
        assert!(!square(&t, CoverAspect::Square).shown_whole(false));
        assert!(square(&t, CoverAspect::Steam).shown_whole(false));
        assert!(!CoverFamilies::compute(CoverAspect::Steam, &[], None).state(CoverFamily::Square).shown_whole(true));
    }

    #[test]
    fn records_and_art_json_keep_their_meaning() {
        use crate::models::{ArtFile, CollectionGameMetadata};
        use serde_json::json;
        let old = json!({"appName": "a", "runner": "sideload", "developers": [], "publishers": [], "genres": [], "themes": [],
            "gameModes": [], "platforms": [], "features": [], "websites": [], "coverUrl": "https://t", "heroUrl": "https://h",
            "fieldSources": {"cover": "igdb"}, "futureKey": 1});
        let md: CollectionGameMetadata = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(
            (md.cover_url.as_deref(), md.cover_square_url.as_deref(), md.cover_wide_url.as_deref()),
            (Some("https://t"), None, None)
        );
        assert_eq!(serde_json::to_value(&md).unwrap(), old);
        let art = json!({"games": {"sideload:a": {"coverUrl": "localart://art/a/cover-1.png", "x": 2}}, "y": 3});
        let file: ArtFile = serde_json::from_value(art.clone()).unwrap();
        assert!(file.games["sideload:a"].cover_square_url.is_none());
        assert_eq!(serde_json::to_value(&file).unwrap(), art);

        let mut md = md;
        md.cover_square_url = Some("https://sq".into());
        md.cover_wide_url = Some("localart://metadata-art/sideload_a/cover-wide.jpg".into());
        md.field_sources.insert(CoverFamily::Square.field().into(), "steamgriddb".into());
        let v = serde_json::to_value(&md).unwrap();
        assert_eq!(v["coverSquareUrl"], "https://sq");
        assert_eq!(v["coverUrl"], "https://t");
        assert_eq!(v["fieldSources"], json!({"cover": "igdb", "coverSquare": "steamgriddb"}));
        let back: CollectionGameMetadata = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(&back).unwrap(), v);
        let older: crate::models::Extra = serde_json::from_value(v).unwrap();
        assert!(older.contains_key("coverSquareUrl") && older.contains_key("coverWideUrl"));
    }
}
