//! What `mods.json` holds for one game: the mods in load order, their
//! switches, where each came from and the game's links to Nexus Mods and
//! Thunderstore.

use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

pub const FORMAT: u32 = 1;

/// Linux deployment strategy, saved per game independently of its loadouts.
/// Kept in the portable list so a Windows edit preserves the user's choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeploymentBackend {
    FuseOverlayfs,
    ConsolidatedFuseOverlayfs,
    KernelOverlayfs,
    #[default]
    #[serde(other)]
    ConsolidatedStaticNlink,
}

impl DeploymentBackend {
    pub fn label(self) -> &'static str {
        match self {
            Self::FuseOverlayfs => "fuse-overlayfs",
            Self::ConsolidatedFuseOverlayfs => "consolidated fuse-overlayfs",
            Self::ConsolidatedStaticNlink => "consolidated + static_nlink",
            Self::KernelOverlayfs => "kernel OverlayFS",
        }
    }
}

/// The mods of one game (`<mods root>/<game key>/mods.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModList {
    pub format: u32,
    /// `runner_appName` of the Collection game.
    pub game_key: String,
    /// The game's title when the list was last saved (logs, link pickers).
    pub title: String,
    /// "Play with mods": false = the game starts vanilla, mods stay installed.
    pub active: bool,
    pub deployment_backend: DeploymentBackend,
    /// Use pak_mods on compatible games even when REFramework isn't detected.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub force_pak_mods: bool,
    /// Packages in installation order. The serialized field predates explicit layers.
    pub mods: Vec<Package>,
    /// Explicit layer order, including disabled options. Empty uses the
    /// original download order and each archive's saved option priorities.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layer_order: Vec<crate::order::LayerId>,
    pub links: GameLinks,
    /// Plugins (`.esp` / `.esm` / `.esl`, lower case) the user turned off;
    /// every other plugin of an enabled mod is active.
    pub disabled_plugins: Vec<String>,
    /// Saved mod selections. Keep the original key for existing lists.
    #[serde(rename = "fluffyPresets", skip_serializing_if = "Vec::is_empty")]
    pub loadouts: Vec<crate::loadout::Loadout>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub paused_groups: BTreeSet<String>,
    /// Archive IDs hidden in the Configure option list.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden_fluffy_archives: BTreeSet<String>,
}

impl ModList {
    pub fn new(game_key: &str, title: &str) -> Self {
        Self { format: FORMAT, game_key: game_key.to_string(), title: title.to_string(), active: true, ..Default::default() }
    }

    pub fn get(&self, id: &str) -> Option<&ModEntry> {
        self.mods.iter().find(|m| m.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut ModEntry> {
        self.mods.iter_mut().find(|m| m.id == id)
    }

    /// The enabled mods in load order (lowest priority first).
    pub fn enabled(&self) -> impl Iterator<Item = &ModEntry> {
        let mut seen = HashSet::new();
        crate::layers::enabled_layers(self).into_iter().map(|layer| layer.entry).filter(move |entry| seen.insert(&entry.id))
    }

    pub fn applies(&self) -> bool {
        self.active && !crate::layers::enabled_layers(self).is_empty()
    }

    /// Display related downloads together without moving their overlay layers.
    pub(crate) fn group_downloads<'a>(
        downloads: impl IntoIterator<Item = (usize, &'a ModEntry)>,
        group_downloads: bool,
    ) -> Vec<Vec<(usize, &'a ModEntry)>> {
        let mut groups = Vec::<Vec<_>>::new();
        let mut projects = std::collections::HashMap::new();
        for (index, entry) in downloads {
            if group_downloads {
                if let Some(project) = entry.source.nexus_project() {
                    let group = *projects.entry(project).or_insert_with(|| {
                        groups.push(Vec::new());
                        groups.len() - 1
                    });
                    groups[group].push((index, entry));
                    continue;
                }
            }
            groups.push(vec![(index, entry)]);
        }
        groups
    }

    /// Installs a replacement in the old position and preserves current
    /// switches, including choices edited while the new files were staged.
    pub fn put_installed(&mut self, mut entry: ModEntry, replace: Option<&str>) {
        crate::order::reconcile(self);
        let index =
            replace.and_then(|id| self.mods.iter().position(|m| m.id == id)).or_else(|| self.mods.iter().position(|m| m.id == entry.id));
        let Some(index) = index else {
            self.mods.push(entry);
            crate::order::reconcile(self);
            return;
        };
        crate::fluffy::migrate_pauses(self, index, &entry);
        let old = &self.mods[index];
        if (old.id != entry.id || entry.components.is_none()) && self.hidden_fluffy_archives.remove(&old.id) && entry.components.is_some() {
            self.hidden_fluffy_archives.insert(entry.id.clone());
        }
        entry.enabled = old.enabled;
        for part in entry.components.iter_mut().flatten() {
            if let Some(previous) = old.components.iter().flatten().find(|p| p.key == part.key) {
                part.enabled = !part.dummy && previous.enabled;
                part.priority = previous.priority;
            }
        }
        let legacy_part = if old.components.is_none() {
            let mut selectable = entry.components.iter_mut().flatten().filter(|part| !part.dummy);
            match (selectable.next(), selectable.next()) {
                (Some(part), None) => {
                    part.enabled = old.enabled;
                    Some(part.key.clone())
                }
                _ => None,
            }
        } else {
            None
        };
        let became_plain = old.components.is_some() && entry.components.is_none();
        if old.id != entry.id || legacy_part.is_some() || became_plain {
            // Replacement IDs and flat/component conversions must migrate
            // every saved order, including ones with different interleaving.
            for order in std::iter::once(&mut self.layer_order).chain(self.loadouts.iter_mut().map(|l| &mut l.layer_order)) {
                let mut plain_slot = true;
                order.retain_mut(|layer| {
                    if layer.mod_id != old.id {
                        return true;
                    }
                    layer.mod_id.clone_from(&entry.id);
                    if became_plain {
                        layer.option = None;
                        return std::mem::take(&mut plain_slot);
                    }
                    if layer.option.is_none() {
                        layer.option.clone_from(&legacy_part);
                    }
                    true
                });
            }
        }
        if old.id != entry.id || legacy_part.is_some() {
            for loadout in &mut self.loadouts {
                if let Some(mut selection) = loadout.mods.remove(&old.id) {
                    if let Some(key) = legacy_part.as_ref().filter(|_| selection.enabled) {
                        selection.parts = vec![key.clone()];
                    }
                    loadout.mods.insert(entry.id.clone(), selection);
                }
            }
        }
        self.mods[index] = entry;
        crate::order::reconcile(self);
    }

    pub fn remove_entries(&mut self, ids: &[String]) {
        self.mods.retain(|entry| !ids.contains(&entry.id));
        self.layer_order.retain(|layer| !ids.contains(&layer.mod_id));
        self.hidden_fluffy_archives.retain(|id| !ids.contains(id));
    }
}

/// Where the game is on the mod sites.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GameLinks {
    /// Nexus Mods game domain (`skyrimspecialedition`).
    pub nexus_domain: Option<String>,
    /// Thunderstore community identifier (`lethal-company`).
    pub thunderstore: Option<String>,
    /// Folder (relative to the game folder) loose mod files go to, overriding
    /// the known-games table (`Data`, `BepInEx/plugins`, `Mods`).
    pub mod_root: Option<String>,
    /// Manually selected game installation directory for mod deployment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_dir: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Package {
    /// Folder name under `mods/`: `nexus-<modId>-<fileId>`,
    /// `ts-<namespace>-<name>`, `file-<slug>`; unique in the list.
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub author: Option<String>,
    pub summary: Option<String>,
    pub picture: Option<String>,
    pub enabled: bool,
    pub source: ModSource,
    pub installed_at: String,
    /// Files and bytes in the mod folder.
    pub files: u64,
    pub size: u64,
    /// Archive kept in `downloads/` (file name), for reinstalling.
    pub archive: Option<String>,
    /// Game-relative destination for this mod's generic payload.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_folder: Option<String>,
    /// Absent on legacy installs. Infer authored layouts conservatively.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<crate::providers::Provider>,
    /// Display name of this particular download on the mod page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_title: Option<String>,
    /// Choices made in the FOMOD wizard, to preselect them on reinstall.
    pub fomod: Option<FomodChoices>,
    /// Newer version seen online (Nexus files, Thunderstore latest).
    pub update: Option<UpdateInfo>,
    /// Thunderstore dependencies (`Namespace-Name`), installed with it.
    pub depends_on: Vec<String>,
    /// Plugins (`.esp` / `.esm` / `.esl`) at the root of its `Data`, as named.
    pub plugins: Vec<String>,
    /// Proxy DLLs at the game folder's root that need `WINEDLLOVERRIDES`
    /// (`winhttp`, `version`, `dinput8`, …), lower case without `.dll`.
    pub dll_overrides: Vec<String>,
    /// A flat package contributes one layer. Multi-component packages
    /// store one tree per selectable component. Preserve the legacy JSON key.
    #[serde(rename = "fluffy", skip_serializing_if = "Option::is_none")]
    pub components: Option<Vec<crate::layers::Component>>,
}

/// Compatibility name for callers and existing serialized package records.
pub type ModEntry = Package;

impl Package {
    /// The package switch preserves every option. A standalone single-option
    /// mod has just one switch, so enabling it also selects that option.
    pub fn set_enabled(&mut self, on: bool, standalone: bool) -> bool {
        let mut changed = self.enabled != on;
        self.enabled = on;
        if standalone && on {
            if let Some([part]) = self.components.as_deref_mut() {
                if !part.dummy && !part.enabled {
                    part.enabled = true;
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn download_name(&self) -> &str {
        if let Some(title) = self.file_title.as_deref().filter(|title| !title.is_empty() && *title != self.name) {
            return title;
        }
        if let Some([part]) = self.components.as_deref() {
            return &part.name;
        }
        let Some(archive) = &self.archive else { return &self.name };
        let stem = std::path::Path::new(archive).file_stem().and_then(|stem| stem.to_str()).unwrap_or(archive);
        if let ModSource::Nexus { mod_id, .. } = &self.source {
            if let Some((title, _)) = stem.rsplit_once(&format!("-{mod_id}-")) {
                return title;
            }
        }
        stem
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum ModSource {
    /// Added from an archive or a folder on disk.
    #[default]
    File,
    Nexus {
        domain: String,
        mod_id: u64,
        file_id: u64,
    },
    Thunderstore {
        community: String,
        namespace: String,
        name: String,
    },
}

impl ModSource {
    pub fn nexus_project(&self) -> Option<(String, u64)> {
        match self {
            Self::Nexus { domain, mod_id, .. } => Some((domain.to_ascii_lowercase(), *mod_id)),
            _ => None,
        }
    }

    pub fn page_url(&self) -> Option<String> {
        match self {
            ModSource::File => None,
            ModSource::Nexus { domain, mod_id, .. } => Some(format!("https://www.nexusmods.com/{domain}/mods/{mod_id}")),
            ModSource::Thunderstore { community, namespace, name } => {
                Some(format!("https://thunderstore.io/c/{community}/p/{namespace}/{name}/"))
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdateInfo {
    pub version: String,
    /// Nexus file to download for the update (None: Thunderstore, or Nexus
    /// with no single newer main file).
    pub file_id: Option<u64>,
    pub checked_at: String,
}

/// The options picked in a FOMOD installer, by step / group / plugin name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FomodChoices {
    pub steps: Vec<FomodStepChoice>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FomodStepChoice {
    pub step: String,
    pub groups: Vec<FomodGroupChoice>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FomodGroupChoice {
    pub group: String,
    pub plugins: Vec<String>,
}

/// One copy of an installer's result: `source` (relative to the extracted
/// archive) to `destination` (relative to the mod root of the game, see
/// [`GameLinks::mod_root`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyRule {
    pub source: String,
    pub destination: String,
    pub is_folder: bool,
    pub priority: i64,
}

/// Progress of a long job (download, extract, copy), for the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    pub done: u64,
    /// 0 = unknown.
    pub total: u64,
}

impl Progress {
    /// 0.0..=1.0, `None` while the total is unknown.
    pub fn fraction(self) -> Option<f32> {
        (self.total > 0).then(|| (self.done as f64 / self.total as f64).clamp(0.0, 1.0) as f32)
    }
}

#[cfg(test)]
mod project_tests {
    use super::*;

    #[test]
    fn repeated_nexus_downloads_group_without_renaming_or_reordering_layers() {
        let nexus = |id: &str, domain: &str, mod_id, file_id| ModEntry {
            id: id.into(),
            name: "Shared title".into(),
            source: ModSource::Nexus { domain: domain.into(), mod_id, file_id },
            enabled: true,
            ..Default::default()
        };
        let mut list = ModList::new("g", "Rise");
        list.mods = vec![
            nexus("base", "monsterhunterrise", 5, 10),
            nexus("unrelated", "monsterhunterrise", 9, 10),
            ModEntry { archive: Some("Color option-5-1-0-123456.zip".into()), ..nexus("option", "MonsterHunterRise", 5, 11) },
            nexus("different-domain", "anothergame", 5, 11),
        ];
        let groups = ModList::group_downloads(list.mods.iter().enumerate(), true);
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].iter().map(|(position, m)| (*position, m.id.as_str())).collect::<Vec<_>>(), [(0, "base"), (2, "option")]);
        assert_eq!(groups[0][1].1.download_name(), "Color option");
        assert_eq!(ModList::group_downloads(list.mods.iter().enumerate(), false).len(), 4);
        assert_eq!(list.enabled().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["base", "unrelated", "option", "different-domain"]);
    }
}
