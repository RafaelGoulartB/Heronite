//! Columns of the desktop Collection's List view. A custom column uses the
//! field's permanent id, so its name can change without moving the column.

use heronite_i18n::tr;
use serde::{Deserialize, Serialize};

mod values;
pub use values::TableGame;

use crate::custom_fields::{CustomField, CustomFields};
use crate::hltb::HltbTime;
use crate::SortMode;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Column {
    Cover,
    Title,
    OriginalTitle,
    SortName,
    Store,
    Copies,
    Installed,
    Status,
    Favourite,
    Hidden,
    Recent,
    Family,
    Categories,
    ItchCollections,
    Playtime,
    Hltb(HltbTime),
    FirstPlayed,
    LastPlayed,
    TimesPlayed,
    DateAdded,
    Acquired,
    RecentActivity,
    Rating,
    ProtonDb,
    LaunchKind,
    System,
    Emulator,
    RomPath,
    LinuxNative,
    RunAs,
    Offline,
    InstallSize,
    InstallPath,
    FolderName,
    OtherInstalls,
    Executable,
    LaunchArguments,
    ReleaseDate,
    Genres,
    Developers,
    Publishers,
    Platforms,
    Series,
    Themes,
    GameModes,
    Features,
    SteamTags,
    CriticScore,
    AgeRating,
    Description,
    Notes,
    Websites,
    SteamId,
    SteamLaunchId,
    IgdbId,
    IgdbSlug,
    LutrisSlug,
    StoreId,
    PlayniteId,
    PluginId,
    PlatformId,
    EmulatorId,
    EmulatorProfileId,
    GameKey,
    Runner,
    AppName,
    NoCover,
    NoRating,
    NoPlaytime,
    NoReleaseDate,
    NoGenre,
    NoDeveloper,
    NoPublisher,
    NoCriticScore,
    NoPlatforms,
    NoDescription,
    NoInstallSize,
    Custom(String),
}

impl Column {
    /// Built-in fields in the column picker, grouped separately from the
    /// user's own fields. The table itself follows the user's order.
    pub fn groups() -> [(&'static str, &'static [Column]); 7] {
        use Column::*;
        [
            (
                tr!("Library"),
                &[
                    Cover,
                    Title,
                    OriginalTitle,
                    SortName,
                    Store,
                    Installed,
                    Status,
                    Favourite,
                    Hidden,
                    Categories,
                    ItchCollections,
                    Copies,
                    Rating,
                    Notes,
                ],
            ),
            (tr!("Activity"), &[Playtime, LastPlayed, FirstPlayed, TimesPlayed, DateAdded, Acquired, RecentActivity, Recent]),
            ("HowLongToBeat", &[Hltb(HltbTime::MainStory), Hltb(HltbTime::MainExtra), Hltb(HltbTime::Completionist)]),
            (
                tr!("Game info"),
                &[
                    ReleaseDate,
                    Genres,
                    Developers,
                    Publishers,
                    Platforms,
                    Series,
                    Themes,
                    GameModes,
                    Features,
                    SteamTags,
                    CriticScore,
                    AgeRating,
                    Description,
                    Websites,
                ],
            ),
            (
                tr!("Installation"),
                &[
                    InstallSize,
                    InstallPath,
                    FolderName,
                    OtherInstalls,
                    Executable,
                    LaunchArguments,
                    LaunchKind,
                    System,
                    Emulator,
                    RomPath,
                    RunAs,
                    LinuxNative,
                    Offline,
                    ProtonDb,
                    Family,
                ],
            ),
            (
                tr!("Identifiers"),
                &[
                    SteamId,
                    SteamLaunchId,
                    IgdbId,
                    IgdbSlug,
                    LutrisSlug,
                    StoreId,
                    PlayniteId,
                    PluginId,
                    PlatformId,
                    EmulatorId,
                    EmulatorProfileId,
                    Runner,
                    AppName,
                    GameKey,
                ],
            ),
            (
                tr!("Missing values"),
                &[
                    NoCover,
                    NoRating,
                    NoPlaytime,
                    NoReleaseDate,
                    NoGenre,
                    NoDeveloper,
                    NoPublisher,
                    NoCriticScore,
                    NoPlatforms,
                    NoDescription,
                    NoInstallSize,
                ],
            ),
        ]
    }

    pub fn label<'a>(&self, fields: &'a [CustomField]) -> &'a str {
        match self {
            Self::Cover => tr!("Cover"),
            Self::Title => tr!("Title"),
            Self::OriginalTitle => tr!("Original title"),
            Self::SortName => tr!("Sort name"),
            Self::Store => tr!("Store"),
            Self::Copies => tr!("Copies"),
            Self::Installed => tr!("Installed"),
            Self::Status => tr!("Status"),
            Self::Favourite => tr!("Favourite"),
            Self::Hidden => tr!("Hidden"),
            Self::Categories => tr!("Categories"),
            Self::ItchCollections => tr!("itch.io collections"),
            Self::Rating => tr!("Your rating"),
            Self::Notes => tr!("Notes"),
            Self::Playtime => tr!("Playtime"),
            Self::Hltb(HltbTime::MainStory) => tr!("Main Story"),
            Self::Hltb(HltbTime::MainExtra) => tr!("Main + Extras"),
            Self::Hltb(HltbTime::Completionist) => tr!("Completionist"),
            Self::LastPlayed => tr!("Last played"),
            Self::FirstPlayed => tr!("First played"),
            Self::TimesPlayed => tr!("Times played"),
            Self::DateAdded => tr!("Date added"),
            Self::Acquired => tr!("Date acquired"),
            Self::RecentActivity => tr!("Recent activity"),
            Self::Recent => tr!("Recent"),
            Self::ReleaseDate => tr!("Release date"),
            Self::Genres => tr!("Genres"),
            Self::Developers => tr!("Developers"),
            Self::Publishers => tr!("Publishers"),
            Self::Platforms => tr!("Platforms"),
            Self::Series => tr!("Series"),
            Self::Themes => tr!("Themes"),
            Self::GameModes => tr!("Game modes"),
            Self::Features => tr!("Features"),
            Self::SteamTags => tr!("Steam tags"),
            Self::CriticScore => tr!("Critic score"),
            Self::AgeRating => tr!("Age rating"),
            Self::Description => tr!("Description"),
            Self::Websites => tr!("Websites"),
            Self::InstallSize => tr!("Install size"),
            Self::InstallPath => tr!("Install path"),
            Self::FolderName => tr!("Folder name"),
            Self::OtherInstalls => tr!("Other installations"),
            Self::Executable => tr!("Executable"),
            Self::LaunchArguments => tr!("Launch arguments"),
            Self::LaunchKind => tr!("Launch type"),
            Self::System => tr!("Platform"),
            Self::Emulator => tr!("Emulator"),
            Self::RomPath => tr!("ROM path"),
            Self::LinuxNative => tr!("Linux native"),
            Self::RunAs => tr!("Run as"),
            Self::Offline => tr!("Runs offline"),
            Self::ProtonDb => tr!("ProtonDB"),
            Self::Family => "Steam Family",
            Self::SteamId => "Steam App ID",
            Self::SteamLaunchId => tr!("Steam launch ID"),
            Self::IgdbId => "IGDB ID",
            Self::IgdbSlug => tr!("IGDB slug"),
            Self::LutrisSlug => tr!("Lutris slug"),
            Self::StoreId => tr!("Store ID"),
            Self::PlayniteId => "Playnite ID",
            Self::PluginId => tr!("Plugin ID"),
            Self::PlatformId => tr!("Platform ID"),
            Self::EmulatorId => tr!("Emulator ID"),
            Self::EmulatorProfileId => tr!("Emulator profile ID"),
            Self::GameKey => tr!("Game key"),
            Self::Runner => tr!("Runner"),
            Self::AppName => tr!("App name"),
            Self::NoCover => tr!("No cover"),
            Self::NoRating => tr!("No rating"),
            Self::NoPlaytime => tr!("No playtime"),
            Self::NoReleaseDate => tr!("No release date"),
            Self::NoGenre => tr!("No genre"),
            Self::NoDeveloper => tr!("No developer"),
            Self::NoPublisher => tr!("No publisher"),
            Self::NoCriticScore => tr!("No critic score"),
            Self::NoPlatforms => tr!("No platforms"),
            Self::NoDescription => tr!("No description"),
            Self::NoInstallSize => tr!("No install size"),
            Self::Custom(id) => fields.iter().find(|f| &f.id == id).map_or(tr!("Custom field"), |f| &f.name),
        }
    }

    /// Orders shared with the Collection's Sort menu.
    pub fn sort_mode(&self) -> Option<SortMode> {
        Some(match self {
            Self::Title => SortMode::Title,
            Self::LastPlayed => SortMode::LastPlayed,
            Self::Playtime => SortMode::Playtime,
            Self::DateAdded => SortMode::DateAdded,
            Self::TimesPlayed => SortMode::TimesPlayed,
            Self::InstallSize => SortMode::InstallSize,
            Self::ReleaseDate => SortMode::ReleaseDate,
            Self::Rating => SortMode::Rating,
            Self::CriticScore => SortMode::CriticScore,
            Self::ProtonDb => SortMode::ProtonDb,
            Self::RecentActivity => SortMode::RecentActivity,
            _ => return None,
        })
    }

    /// The saved direction is relative to the field's default. Text starts
    /// A to Z, dates newest first and flags with matching games first.
    pub fn descending(&self, reversed: bool) -> bool {
        let natural = match self.sort_mode() {
            Some(mode) => mode.natural_descending(),
            None => matches!(
                self,
                Self::FirstPlayed
                    | Self::Hltb(_)
                    | Self::Acquired
                    | Self::Copies
                    | Self::Installed
                    | Self::Favourite
                    | Self::Hidden
                    | Self::Recent
                    | Self::Offline
                    | Self::LinuxNative
                    | Self::NoCover
                    | Self::NoRating
                    | Self::NoPlaytime
                    | Self::NoReleaseDate
                    | Self::NoGenre
                    | Self::NoDeveloper
                    | Self::NoPublisher
                    | Self::NoCriticScore
                    | Self::NoPlatforms
                    | Self::NoDescription
                    | Self::NoInstallSize
            ),
        };
        natural != reversed
    }

    pub fn available(&self, fields: &CustomFields, protondb_on: bool) -> bool {
        match self {
            Self::ProtonDb => protondb_on,
            Self::Custom(id) => fields.fields.iter().any(|f| &f.id == id),
            _ => true,
        }
    }

    pub fn sortable(&self) -> bool {
        !matches!(self, Self::Cover | Self::Description | Self::Notes)
    }

    fn valid(&self) -> bool {
        !matches!(self, Self::Custom(id) if id.trim().is_empty() || id.contains(':'))
    }

    pub(crate) fn extra_sort(value: &serde_json::Value) -> Option<Self> {
        let field: Self = serde_json::from_value(value.clone()).ok()?;
        (field.valid() && field.sortable() && field.sort_mode().is_none()).then_some(field)
    }
}

/// A visible column. Without a user width the table sizes it to the window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnSpec {
    pub field: Column,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u16>,
}

impl ColumnSpec {
    pub fn new(field: Column) -> Self {
        Self { field, width: None }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ListColumns(pub Vec<ColumnSpec>);

impl Default for ListColumns {
    fn default() -> Self {
        use Column::*;
        Self([Cover, Title, Store, Status, Playtime, LastPlayed, Rating, InstallSize].map(ColumnSpec::new).into())
    }
}

impl ListColumns {
    pub fn index(&self, field: &Column) -> Option<usize> {
        self.0.iter().position(|c| &c.field == field)
    }

    /// Always leave at least one visible field.
    pub fn toggle(&mut self, field: Column) {
        if let Some(i) = self.index(&field) {
            if self.0.len() > 1 {
                self.0.remove(i);
            }
        } else {
            self.0.push(ColumnSpec::new(field));
        }
    }

    pub fn move_to(&mut self, from: usize, to: usize) {
        if from != to && from < self.0.len() && to < self.0.len() {
            let spec = self.0.remove(from);
            self.0.insert(to, spec);
        }
    }

    pub(crate) fn from_value(value: &serde_json::Value) -> Self {
        let mut seen = std::collections::HashSet::new();
        let columns: Vec<ColumnSpec> = value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| serde_json::from_value::<ColumnSpec>(v.clone()).ok())
            .filter(|spec| spec.field.valid() && seen.insert(spec.field.clone()))
            .collect();
        if columns.is_empty() {
            Self::default()
        } else {
            Self(columns)
        }
    }

    /// A disabled source or an unreadable custom-fields file can hide every column.
    /// Show a usable list without discarding the saved order.
    pub fn visible(&self, fields: &CustomFields, protondb_on: bool) -> Vec<ColumnSpec> {
        let columns: Vec<_> = self.0.iter().filter(|c| c.field.available(fields, protondb_on)).cloned().collect();
        if columns.is_empty() {
            vec![ColumnSpec::new(Column::Title)]
        } else {
            columns
        }
    }

    /// The picker edits only available columns. Keep temporarily hidden ones
    /// at their saved position and width so they return when enabled again.
    pub fn apply_visible(&mut self, draft: &Self, fields: &CustomFields, protondb_on: bool) {
        if draft.0 == self.visible(fields, protondb_on) {
            return;
        }
        let mut columns = draft.0.clone();
        for (i, spec) in self.0.iter().enumerate() {
            if !spec.field.available(fields, protondb_on) && draft.index(&spec.field).is_none() {
                columns.insert(i.min(columns.len()), spec.clone());
            }
        }
        self.0 = columns;
    }
}

#[cfg(test)]
mod tests;
