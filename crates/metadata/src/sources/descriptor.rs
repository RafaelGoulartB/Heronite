use std::collections::BTreeMap;

use heronite_data::models::LocalGameMeta;
use serde::{Deserialize, Serialize};

use super::download::SourceDownload;
use super::options::SourceOption;
use crate::types::{MatchedBy, MetadataApplyArgs};

/// Extra [`SourceDescriptor::provides`] IDs beyond `heronite_data::settings::ALL_FIELDS`.
pub mod extra_fields {
    pub const TIME_TO_BEAT: &str = "timeToBeat";
    pub const STEAM_TAGS: &str = "steamTags";
    pub const LINUX_RATING: &str = "linuxRating";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceKind {
    Details,
    Pictures,
    /// Sidecar facts outside the main metadata record (time to beat, tags, Linux rating).
    Extras,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Needs {
    #[default]
    Nothing,
    ApiKey,
    Account,
    Download,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppliesTo {
    #[default]
    All,
    HasSteamId,
    Stores(Vec<String>),
    Emulated,
    Platforms(Vec<String>),
    Pc,
}

impl AppliesTo {
    pub fn matches(&self, game: &SourceGame) -> bool {
        match self {
            Self::All => true,
            Self::HasSteamId => game.steam_app_id.as_deref().is_some_and(|s| !s.is_empty()),
            Self::Stores(stores) => stores.iter().any(|s| *s == game.runner || game.store.as_deref() == Some(s.as_str())),
            Self::Emulated => game.emulated,
            Self::Platforms(platforms) => game.platform.as_deref().is_some_and(|p| platforms.iter().any(|x| x == p)),
            Self::Pc => !game.emulated,
        }
    }

    pub(crate) fn needs_overlay(&self) -> bool {
        matches!(self, Self::Stores(_) | Self::Emulated | Self::Platforms(_) | Self::Pc)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Asked {
    #[default]
    Always,
    AsFallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameKind {
    /// English `tr!` key (e.g. `"Visual novels"`).
    pub name: String,
    /// Normalized genre, theme, or Steam tag names that identify this game kind.
    #[serde(default)]
    pub signals: Vec<String>,
}

impl GameKind {
    pub fn said_by<'a>(&self, names: impl IntoIterator<Item = &'a String>) -> bool {
        let signals: Vec<String> = self.signals.iter().map(|s| crate::util::normalize_title(s)).collect();
        names.into_iter().any(|n| signals.contains(&crate::util::normalize_title(n)))
    }
}

/// Extra audience enabled when a source's switch option is turned on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlsoFor {
    pub option: String,
    pub applies_to: AppliesTo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceDescriptor {
    /// Stable ID persisted in `fieldSources` and `fieldPriority`.
    pub id: String,
    /// Proper noun shown verbatim, or English `tr!` key.
    pub name: String,
    pub kind: SourceKind,
    /// Field IDs from `ALL_FIELDS` and [`extra_fields`].
    #[serde(default)]
    pub provides: Vec<String>,
    #[serde(default)]
    pub applies_to: AppliesTo,
    #[serde(default)]
    pub finds_by: Vec<MatchedBy>,
    #[serde(default)]
    pub needs: Needs,
    /// If every queried `network` source is unreachable, the fetch is treated as offline.
    #[serde(default)]
    pub network: bool,
    /// Preserved in saved priorities/records but hidden from user selection.
    #[serde(default)]
    pub hidden: bool,
    /// Queried only on explicit manual searches (e.g. art picker), never bulk/auto fills.
    #[serde(default)]
    pub manual_only: bool,
    /// Supports title search and lookup by ID so users can pin a specific match.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub searchable: bool,
    /// `std::env::consts::OS` allowlist; empty means all OSes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<SourceOption>,
    #[serde(default, skip_serializing_if = "is_always")]
    pub asked: Asked,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_kind: Option<GameKind>,
    /// English `tr!` key for built-ins, or literal description text for extensions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download: Option<SourceDownload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub also_for: Option<AlsoFor>,
    /// Audience that can still be manually linked via Search even outside `applies_to`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_for: Option<AppliesTo>,
    /// Audience for which a sure match outranks title-only sources in default field order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leads_for: Option<AppliesTo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension: Option<ExtensionInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionInfo {
    pub version: String,
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// Marks all images returned by this extension as adult.
    #[serde(default)]
    pub adult: bool,
}

fn is_always(a: &Asked) -> bool {
    *a == Asked::Always
}

impl SourceDescriptor {
    pub fn provides(&self, field: &str) -> bool {
        self.provides.iter().any(|f| f == field)
    }

    pub fn is_fallback(&self) -> bool {
        self.asked == Asked::AsFallback
    }

    pub fn available_here(&self) -> bool {
        self.only_on.is_empty() || self.only_on.iter().any(|os| os == std::env::consts::OS)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceGame {
    pub app_name: String,
    pub runner: String,
    pub title: String,
    /// Local library title used as an alternate native-ID recovery hint for GameDB (internal).
    #[serde(skip)]
    pub overlay_title: Option<String>,
    pub steam_app_id: Option<String>,
    /// Native Steam or GOG identity, excluding linked copies (internal).
    #[serde(skip)]
    pub metadata_store_id: Option<String>,
    pub igdb_id: Option<i64>,
    pub lutris_slug: Option<String>,
    pub language: Option<String>,
    pub store: Option<String>,
    pub emulated: bool,
    /// Platform ID (e.g. `nintendo_super_nes`), resolved via [`crate::platforms::resolve`].
    pub platform: Option<String>,
    /// ROM filename without directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rom_file: Option<String>,
    /// Precomputed lower-case hex hashes (`crc32`, `md5`, `sha1`); lookups never hash files.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rom_hashes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    /// Basename only (never a full path): ROM filename or install folder name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    /// Requested fields (`None` = all provided fields); used by picture sources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<String>>,
}

impl SourceGame {
    pub fn new(args: &MetadataApplyArgs, overlay: Option<&LocalGameMeta>, record_platforms: &[String]) -> Self {
        let non_empty = |s: Option<&String>| s.filter(|s| !s.is_empty()).cloned();
        let emulated = overlay.is_some_and(|m| m.launch_kind == "emulator" || m.source == "emulator");
        let emulation = overlay.filter(|_| emulated);
        let rom_file = emulation.and_then(crate::platforms::rom_file);
        Self {
            app_name: args.app_name.clone(),
            runner: args.runner.clone(),
            title: args.title.clone(),
            overlay_title: overlay.map(|m| &m.title).filter(|title| !title.trim().is_empty()).cloned(),
            steam_app_id: non_empty(args.steam_app_id.as_ref()).or_else(|| non_empty(overlay.and_then(|m| m.steam_app_id.as_ref()))),
            metadata_store_id: crate::gamedb::store_key(args, overlay),
            igdb_id: args.igdb_id,
            lutris_slug: args.lutris_slug.clone(),
            language: args.language.clone(),
            store: overlay.map(|m| m.source.clone()).filter(|s| !s.is_empty()),
            emulated,
            platform: emulation
                .and_then(|m| crate::platforms::resolve(m, record_platforms))
                .map(|p| p.id.to_owned())
                .or_else(|| non_empty(emulation.and_then(|m| m.platform_id.as_ref())).filter(|p| p != "other")),
            year: None,
            file_name: rom_file.clone().or_else(|| overlay.and_then(folder_name)),
            rom_file,
            rom_hashes: BTreeMap::new(),
            fields: None,
        }
    }
}

fn folder_name(m: &LocalGameMeta) -> Option<String> {
    let path = m.windows_install_directory.as_deref()?;
    let name = path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}
