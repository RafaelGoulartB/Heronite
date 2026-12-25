//! Ludusavi manifest data: per-game save files and registry entries.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use super::game::GameRef;

/// A parsed Ludusavi manifest, keyed by game title.
#[derive(Debug, Clone, Default)]
pub struct Manifest {
    entries: BTreeMap<String, GameEntry>,
    steam_index: HashMap<String, String>,
    gog_index: HashMap<String, String>,
    title_index: HashMap<String, String>,
}

impl Manifest {
    pub fn new(entries: BTreeMap<String, GameEntry>) -> Self {
        let mut steam_index = HashMap::new();
        let mut gog_index = HashMap::new();
        let mut title_index = HashMap::new();
        for (title, entry) in &entries {
            for id in &entry.steam_ids {
                steam_index.entry(id.clone()).or_insert_with(|| title.clone());
            }
            for id in &entry.gog_ids {
                gog_index.entry(id.clone()).or_insert_with(|| title.clone());
            }
            let normalized = normalize_title(title);
            if !normalized.is_empty() {
                title_index.entry(normalized).or_insert_with(|| title.clone());
            }
        }
        Self { entries, steam_index, gog_index, title_index }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &GameEntry)> {
        self.entries.iter().map(|(title, entry)| (title.as_str(), entry))
    }

    pub fn get(&self, title: &str) -> Option<&GameEntry> {
        self.entries.get(title)
    }

    /// Looks up a game by store id first, then by normalized title or app name.
    /// Entries with an `alias` resolve to the entry named by the alias.
    pub fn find(&self, game: &GameRef) -> Option<(&str, &GameEntry)> {
        let title = self.lookup_title(game)?;
        self.resolve_alias(title)
    }

    fn lookup_title<'a>(&'a self, game: &GameRef) -> Option<&'a str> {
        if let Some(id) = non_empty(game.steam_app_id.as_deref()) {
            if let Some(title) = self.steam_index.get(id) {
                return Some(title);
            }
        }
        if let Some(id) = non_empty(game.gog_id.as_deref()) {
            if let Some(title) = self.gog_index.get(id) {
                return Some(title);
            }
        }
        for raw in [game.title.as_str(), game.app_name.as_str()] {
            let normalized = normalize_title(raw);
            if normalized.len() < 3 {
                continue;
            }
            if let Some(title) = self.title_index.get(&normalized) {
                return Some(title);
            }
        }
        None
    }

    fn resolve_alias<'a>(&'a self, title: &'a str) -> Option<(&'a str, &'a GameEntry)> {
        let mut current = title;
        for _ in 0..4 {
            let (key, entry) = self.entries.get_key_value(current)?;
            let alias = entry.alias.as_deref().and_then(non_empty);
            match alias {
                None => return Some((key.as_str(), entry)),
                Some(target) if target == key => return Some((key.as_str(), entry)),
                Some(target) => {
                    current = self.entries.get_key_value(target)?.0.as_str();
                }
            }
        }
        None
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Normalizes a title for matching: lowercase with punctuation and spacing removed.
pub fn normalize_title(text: &str) -> String {
    text.trim().to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// The save locations of one game.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameEntry {
    /// File and folder locations to back up, keyed by the manifest path pattern.
    pub files: BTreeMap<String, FileEntry>,
    /// Registry entries to back up, keyed by the manifest key path.
    pub registry: BTreeMap<String, RegistryEntry>,
    /// `steam.id` followed by any `id.steamExtra` entries.
    pub steam_ids: Vec<String>,
    /// `gog.id` followed by any `id.gogExtra` entries.
    pub gog_ids: Vec<String>,
    /// Another game's title to look up instead of this entry.
    pub alias: Option<String>,
}

impl GameEntry {
    pub fn save_files(&self) -> impl Iterator<Item = (&str, &FileEntry)> {
        self.files.iter().filter(|(_, file)| file.is_save()).map(|(path, file)| (path.as_str(), file))
    }

    pub fn save_registry(&self) -> impl Iterator<Item = (&str, &RegistryEntry)> {
        self.registry.iter().filter(|(_, entry)| entry.is_save()).map(|(path, entry)| (path.as_str(), entry))
    }
}

/// One path pattern in a game's `files` section.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileEntry {
    pub tags: Vec<String>,
    pub when: Vec<FileConstraint>,
}

impl FileEntry {
    /// An entry without tags is a save; `config` alone is not.
    pub fn is_save(&self) -> bool {
        self.tags.is_empty() || self.tags.iter().any(|tag| tag.trim().eq_ignore_ascii_case("save"))
    }
}

/// One `when` condition on a file entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileConstraint {
    pub os: Option<String>,
    pub store: Option<String>,
}

/// One registry key pattern in a game's `registry` section.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RegistryEntry {
    pub tags: Vec<String>,
    pub when: Vec<RegistryConstraint>,
}

impl RegistryEntry {
    /// An entry without tags is a save; `config` alone is not.
    pub fn is_save(&self) -> bool {
        self.tags.is_empty() || self.tags.iter().any(|tag| tag.trim().eq_ignore_ascii_case("save"))
    }
}

/// One `when` condition on a registry entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RegistryConstraint {
    pub store: Option<String>,
}

/// Why manifest text could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError {
    message: String,
}

impl ManifestError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into() }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ManifestError {}
