//! Fluffy metadata, configuration menus and legacy selection keys.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::model::{ModEntry, ModList};
use crate::paths::GameDirs;

pub(crate) mod game_build;
pub mod loose;
mod package;
pub(crate) mod pak_index;
pub(crate) mod paks;

pub(crate) use package::Payload;
pub use package::{discover, SourcePart};

/// FMM titles supported by this integration. Keep detection tied to a game
/// identity since unrelated games can also ship a file called modinfo.ini.
pub fn supported(steam_id: Option<&str>, title: &str) -> bool {
    // An explicit Steam ID takes precedence over a user-edited title.
    let id = steam_id.map(str::trim).filter(|id| !id.is_empty());
    crate::games::find(id, if id.is_some() { "" } else { title }).is_some_and(|game| game.fluffy)
}

pub(crate) use crate::layers::part_dir;
pub use crate::layers::Component as Part;

impl Part {
    pub fn preview(&self, dirs: &GameDirs, id: &str, index: usize) -> Option<PathBuf> {
        let ext = self.screenshot.as_deref().filter(|ext| package::preview_format(ext))?;
        Some(part_dir(&dirs.mod_dir(id), index).join(format!("preview.{ext}")))
    }
}

pub fn select(entry: &mut ModEntry, key: &str, on: bool) -> bool {
    let Some(parts) = &mut entry.components else { return false };
    let priority = parts.iter().map(|p| p.priority).max().unwrap_or_default().saturating_add(1);
    let Some(part) = parts.iter_mut().find(|p| p.key == key && !p.dummy) else { return false };
    let changed = part.enabled != on || (on && !entry.enabled);
    if on && !part.enabled {
        part.priority = priority;
    }
    part.enabled = on;
    if on {
        entry.enabled = true;
    }
    changed
}

/// Choices in the Installed view only change which slots participate.
pub fn select_part(list: &mut ModList, id: &str, key: &str, on: bool) -> bool {
    let initial_order = list.layer_order.is_empty().then(|| crate::order::installed_ids(list));
    let changed = list.get_mut(id).is_some_and(|entry| select(entry, key, on));
    if changed {
        if let Some(order) = initial_order {
            list.layer_order = order;
        }
    }
    changed
}

#[derive(Clone, Copy)]
pub struct OptionRow<'a> {
    pub entry: &'a ModEntry,
    pub position: usize,
    pub index: usize,
    pub part: &'a Part,
    pub depth: usize,
}

/// Keep visible options attached to their nearest visible ancestor.
pub fn filter_rows<'a>(rows: &[OptionRow<'a>], show: impl Fn(&OptionRow<'_>) -> bool) -> Vec<OptionRow<'a>> {
    let mut ancestors = Vec::new();
    rows.iter()
        .filter_map(|row| {
            ancestors.truncate(row.depth);
            let depth = ancestors.iter().filter(|&&visible| visible).count();
            let visible = show(row);
            ancestors.push(visible);
            visible.then_some(OptionRow { depth, ..*row })
        })
        .collect()
}

pub struct Group<'a> {
    pub name: &'a str,
    pub rows: Vec<OptionRow<'a>>,
    pub(crate) key: GroupKey<'a>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum GroupKey<'a> {
    Bundle(String),
    MissingParent(String),
    Parent(&'a str, &'a str),
    Package(&'a str),
}

impl Group<'_> {
    pub fn id(&self) -> String {
        self.key.id()
    }
}

impl GroupKey<'_> {
    fn id(&self) -> String {
        match self {
            GroupKey::Bundle(name) => format!("fluffy-bundle-{name}"),
            GroupKey::MissingParent(name) => format!("fluffy-missing-parent-{name}"),
            GroupKey::Parent(entry, part) => format!("fluffy-parent-{}-{entry}-{part}", entry.len()),
            GroupKey::Package(entry) => format!("fluffy-package-{entry}"),
        }
    }
}

/// Archive-derived menu IDs follow a replacement, including in saved loadouts.
pub(crate) fn migrate_pauses(list: &mut ModList, index: usize, replacement: &ModEntry) {
    let old = &list.mods[index];
    if old.id == replacement.id {
        return;
    }
    let mut menu_ids = vec![(GroupKey::Package(&old.id).id(), GroupKey::Package(&replacement.id).id())];
    if old.source.nexus_project().is_none() && replacement.source.nexus_project().is_none() {
        menu_ids.push((format!("download-{}", old.id), format!("download-{}", replacement.id)));
    }
    for part in replacement.components.iter().flatten() {
        menu_ids.push((GroupKey::Parent(&old.id, &part.key).id(), GroupKey::Parent(&replacement.id, &part.key).id()));
    }
    for pauses in std::iter::once(&mut list.paused_groups).chain(list.loadouts.iter_mut().map(|loadout| &mut loadout.paused_groups)) {
        for (previous, current) in &menu_ids {
            if pauses.remove(previous) {
                pauses.insert(current.clone());
            }
        }
    }
}

/// Group add-ons under their original metadata names. Prefer a parent from
/// the same archive or Nexus project when multiple mods have the same name.
pub fn groups(list: &ModList) -> Vec<Group<'_>> {
    let options: Vec<_> = list
        .mods
        .iter()
        .enumerate()
        .flat_map(|(position, entry)| {
            entry.components.iter().flatten().enumerate().map(move |(index, part)| OptionRow { entry, position, index, part, depth: 0 })
        })
        .collect();
    let projects: Vec<_> = list.mods.iter().map(|entry| entry.source.nexus_project()).collect();
    let names: Vec<_> = options.iter().map(|row| row.part.name.to_lowercase()).collect();
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, name) in names.iter().enumerate() {
        by_name.entry(name.clone()).or_default().push(i);
    }
    let parents: Vec<_> = options
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let mut candidates = by_name.get(&row.part.addon_for.as_ref()?.to_lowercase())?.iter().copied().filter(|&parent| parent != i);
            let first = candidates.next()?;
            let project = &projects[row.position];
            let score = |parent: usize| {
                let pos = options[parent].position;
                (pos == row.position, project.is_some() && &projects[pos] == project)
            };
            let mut best = Some(first);
            let mut best_score = score(first);
            for parent in candidates {
                let rank = score(parent);
                match rank.cmp(&best_score) {
                    std::cmp::Ordering::Greater => {
                        best = Some(parent);
                        best_score = rank;
                    }
                    std::cmp::Ordering::Equal => best = None,
                    std::cmp::Ordering::Less => {}
                }
            }
            best
        })
        .collect();
    let has_addons: HashSet<_> = parents.iter().filter_map(|&parent| parent).collect();
    let mut groups: Vec<Group<'_>> = Vec::new();
    let mut indices = HashMap::new();
    let mut tree_order = Vec::new();
    for (i, row) in options.iter().enumerate() {
        if row.part.dummy && row.part.bundle.is_none() && !has_addons.contains(&i) {
            continue;
        }
        let mut ancestors = vec![i];
        while let Some(parent) = parents[*ancestors.last().unwrap()] {
            if ancestors.contains(&parent) {
                ancestors.truncate(1);
                break;
            }
            ancestors.push(parent);
        }
        ancestors.reverse();
        let root = options[ancestors[0]];
        let parent_key = GroupKey::Parent(&root.entry.id, &root.part.key);
        let (key, name) = if let Some(bundle) = &root.part.bundle {
            (GroupKey::Bundle(bundle.to_lowercase()), bundle.as_str())
        } else if let Some(parent) = &root.part.addon_for {
            (GroupKey::MissingParent(parent.to_lowercase()), parent.as_str())
        } else if has_addons.contains(&ancestors[0]) || (!list.paused_groups.is_empty() && list.paused_groups.contains(&parent_key.id())) {
            (parent_key, root.part.name.as_str())
        } else {
            let name = if root.entry.components.as_ref().is_some_and(|parts| parts.len() > 1) { &root.entry.name } else { &root.part.name };
            (GroupKey::Package(&root.entry.id), name.as_str())
        };
        let group = *indices.entry(key).or_insert_with_key(|key| {
            groups.push(Group { name, rows: Vec::new(), key: key.clone() });
            groups.len() - 1
        });
        tree_order.push((group, OptionRow { depth: ancestors.len() - 1, ..*row }, ancestors));
    }
    // Sort siblings for display while walking each tree parent-first.
    let mut menu_order: Vec<_> = (0..options.len()).collect();
    menu_order.sort_by_key(|&i| (std::cmp::Reverse(options[i].part.menu_priority), &names[i]));
    let mut order = vec![0; options.len()];
    for (rank, option) in menu_order.into_iter().enumerate() {
        order[option] = rank;
    }
    tree_order.sort_by(|(a, _, path_a), (b, _, path_b)| {
        a.cmp(b).then_with(|| path_a.iter().map(|&i| order[i]).cmp(path_b.iter().map(|&i| order[i])))
    });
    for (group, row, _) in tree_order {
        groups[group].rows.push(row);
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{installed_mods, InstalledMod as InstalledGroup};
    use crate::layers::{enabled_layers, Layer};
    use crate::loadout::Loadout;

    #[test]
    fn only_supported_games_get_the_fluffy_installer() {
        assert!(supported(Some("1446780"), "Custom title"));
        assert!(supported(Some("2246340"), "Monster Hunter Wilds"));
        assert!(supported(None, "MONSTER HUNTER RISE"));
        assert!(supported(Some("582010"), "Custom title"));
        assert!(supported(None, "Monster Hunter: World"));
        assert!(supported(None, "Monster Hunter World: Iceborne"));
        assert!(!supported(Some("489830"), "Monster Hunter: World"));
        assert!(!supported(Some("489830"), "Monster Hunter Rise"));
        assert!(!supported(None, "Stardew Valley"));
    }

    #[test]
    fn relative_packages_do_not_enable_re_engine_placement() {
        for (id, title) in [("21690", "Resident Evil 5"), ("221040", "Resident Evil 6"), ("582010", "Monster Hunter World")] {
            assert!(supported(Some(id), "Custom title"));
            assert!(supported(None, title));
            assert!(!supported(Some("unknown"), title));
            let game = crate::games::find(Some(id), "").unwrap();
            assert!(game.paks.is_none());
            assert!(!loose::needs_loader(game, "natives/STM/test.mesh"));
        }
    }

    #[test]
    fn separately_imported_addons_share_a_group_but_do_not_require_the_parent() {
        let mut list = ModList::new("g", "Rise");
        let entry = |id: &str, part: Part| ModEntry { id: id.into(), enabled: true, components: Some(vec![part]), ..Default::default() };
        list.mods.push(entry(
            "left",
            Part { name: "Left sleeve".into(), addon_for: Some("Costume".into()), enabled: true, ..Default::default() },
        ));
        list.mods.push(entry("main", Part { name: "Costume".into(), bundle: Some("Costume options".into()), ..Default::default() }));
        list.mods.push(entry(
            "trim",
            Part {
                name: "Trim".into(),
                addon_for: Some("Left sleeve".into()),
                requirements: vec!["Costume".into()],
                enabled: true,
                ..Default::default()
            },
        ));
        let groups = groups(&list);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].name, "Costume options");
        assert_eq!(
            groups[0].rows.iter().map(|row| (row.part.name.as_str(), row.depth)).collect::<Vec<_>>(),
            [("Costume", 0), ("Left sleeve", 1), ("Trim", 2)]
        );
        let visible = filter_rows(&groups[0].rows, |row| row.entry.id != "main");
        assert_eq!(visible.iter().map(|row| (row.part.name.as_str(), row.depth)).collect::<Vec<_>>(), [("Left sleeve", 0), ("Trim", 1)],);
        assert_eq!(enabled_layers(&list).iter().map(Layer::name).collect::<Vec<_>>(), ["Left sleeve"]);
        assert!(select(&mut list.mods[1], "", true));
        assert_eq!(enabled_layers(&list).iter().map(Layer::name).collect::<Vec<_>>(), ["Left sleeve", "Costume", "Trim"]);
    }

    #[test]
    fn installed_menus_follow_metadata_before_download_source() {
        use crate::model::ModSource;
        let bundled = |name: &str, bundle: &str| Part {
            key: name.into(),
            name: name.into(),
            bundle: Some(bundle.into()),
            enabled: true,
            ..Default::default()
        };
        let entry = |id: &str, file_id, parts: Vec<Part>| ModEntry {
            id: id.into(),
            name: id.into(),
            enabled: true,
            source: ModSource::Nexus { domain: "monsterhunterrise".into(), mod_id: 42, file_id },
            components: (!parts.is_empty()).then_some(parts),
            ..Default::default()
        };
        let mut list = ModList::new("g", "Rise");
        list.mods = vec![
            entry("two menus", 1, vec![bundled("Blue", "Costumes"), bundled("Helmet", "Armor")]),
            ModEntry { id: "local".into(), enabled: true, components: Some(vec![bundled("Black", "Costumes")]), ..Default::default() },
            entry("plain", 2, vec![]),
            entry("plain option", 3, vec![]),
        ];
        let groups = installed_mods(&list);
        let [InstalledGroup::Fluffy { options: costumes, downloads: costume_files }, InstalledGroup::Fluffy { options: armor, downloads: armor_files }, InstalledGroup::Downloads(plain_files)] =
            groups.as_slice()
        else {
            panic!("expected the two author-defined menus and the Nexus fallback");
        };
        assert_eq!(costumes.name, "Costumes");
        assert_eq!(costumes.rows.iter().map(|row| row.part.name.as_str()).collect::<Vec<_>>(), ["Black", "Blue"]);
        assert_eq!(armor.name, "Armor");
        assert_eq!(armor.rows[0].part.name, "Helmet");
        assert_eq!(costume_files.iter().map(|(_, entry)| entry.id.as_str()).collect::<Vec<_>>(), ["two menus", "local"]);
        assert!(armor_files.is_empty(), "every download has only one set of file actions");
        assert_eq!(plain_files.iter().map(|(_, entry)| entry.id.as_str()).collect::<Vec<_>>(), ["plain", "plain option"]);

        let costume_menu = groups[0].id();
        let download_menu = groups[2].id();
        let layers = |list: &ModList| enabled_layers(list).into_iter().map(|layer| layer.name().to_string()).collect::<Vec<_>>();
        let all_layers = layers(&list);
        list.paused_groups.extend([costume_menu, download_menu]);
        assert_eq!(layers(&list), ["Helmet"], "pausing a menu keeps other parts of the same archive active");
        let paused = Loadout::capture("Paused".to_string(), &list);
        list.paused_groups.clear();
        assert_eq!(layers(&list), all_layers, "resuming restores the original overlay order and individual choices");
        paused.apply(&mut list);
        assert_eq!(layers(&list), ["Helmet"], "saved loadouts restore which groups were paused");
    }

    #[test]
    fn an_addon_uses_the_parent_from_its_project_when_names_collide() {
        use crate::model::ModSource;
        let entry = |id: &str, mod_id, file_id, part| ModEntry {
            id: id.into(),
            source: ModSource::Nexus { domain: "monsterhunterrise".into(), mod_id, file_id },
            components: Some(vec![part]),
            ..Default::default()
        };
        let mut list = ModList::new("g", "Rise");
        let base = Part { name: "Costume".into(), ..Default::default() };
        list.mods = vec![
            entry("other", 1, 1, base.clone()),
            entry("base", 2, 1, base),
            entry("option", 2, 2, Part { name: "Sleeves".into(), addon_for: Some("Costume".into()), ..Default::default() }),
        ];
        let groups = installed_mods(&list);
        let [InstalledGroup::Downloads(other), InstalledGroup::Fluffy { options, .. }] = groups.as_slice() else {
            panic!("expected an independent download and an add-on menu");
        };
        assert_eq!(other[0].1.id, "other");
        assert_eq!(options.rows.iter().map(|row| (row.entry.id.as_str(), row.depth)).collect::<Vec<_>>(), [("base", 0), ("option", 1)]);
    }

    #[test]
    fn replacing_an_archive_preserves_a_paused_addon_menu_and_its_loadout() {
        let mut list = ModList::new("g", "Rise");
        list.mods = vec![
            ModEntry {
                id: "costume-1".into(),
                enabled: true,
                components: Some(vec![Part { key: "base".into(), name: "Costume".into(), enabled: true, ..Default::default() }]),
                ..Default::default()
            },
            ModEntry {
                id: "sleeves".into(),
                enabled: true,
                components: Some(vec![Part {
                    name: "Sleeves".into(),
                    addon_for: Some("Costume".into()),
                    enabled: true,
                    ..Default::default()
                }]),
                ..Default::default()
            },
        ];
        let group = installed_mods(&list)[0].id();
        list.paused_groups.insert(group);
        list.loadouts.push(Loadout::capture("Paused".into(), &list));
        let replacement = ModEntry { id: "costume-2".into(), ..list.mods[0].clone() };
        list.put_installed(replacement, Some("costume-1"));
        assert!(enabled_layers(&list).is_empty());

        list.paused_groups.clear();
        assert_eq!(enabled_layers(&list).len(), 2);
        list.loadouts[0].clone().apply(&mut list);
        assert!(enabled_layers(&list).is_empty());
    }
}
