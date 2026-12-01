//! Host-owned options catalogs for Settings Schema v2 (`options_from` and
//! `rows_from`: `heronite:statuses|categories|platforms|stores|smart_groups`
//! and `setting:<list_key>`). Always loaded off the UI thread.

use std::collections::BTreeMap;

use heronite_data::categories::Categories;
use heronite_data::smart_groups::SmartGroups;
use heronite_data::DataPaths;
use heronite_ext::schema::{Choice, OptionsSource};
use serde_json::Value;

/// Canonical `(id, display_label)` options loaded from Heronite's data files.
#[derive(Clone, Debug, Default)]
pub(super) struct HostOptionsCatalog {
    pub statuses: Vec<(String, String)>,
    pub categories: Vec<(String, String)>,
    pub platforms: Vec<(String, String)>,
    pub stores: Vec<(String, String)>,
    pub smart_groups: Vec<(String, String)>,
}

/// Loads all `heronite:*` option lists from `paths`. Blocking: run on a worker thread.
pub(super) fn load_catalog(paths: &DataPaths) -> HostOptionsCatalog {
    let statuses = heronite_data::status::load_statuses(paths)
        .unwrap_or_else(|_| heronite_data::status::default_statuses())
        .into_iter()
        .map(|s| (s.id, heronite_data::status::status_label(&s.name).to_owned()))
        .collect();
    let categories = Categories::load(paths).names().map(|n| (n.to_owned(), n.to_owned())).collect();
    let smart_groups = SmartGroups::load(paths).groups.into_iter().map(|g| (g.id, g.name)).collect();
    let stores = vec![
        ("steam".into(), "Steam".into()),
        ("epic".into(), "Epic Games".into()),
        ("gog".into(), "GOG".into()),
        ("amazon".into(), "Amazon Games".into()),
        ("xbox".into(), "Xbox".into()),
        ("battlenet".into(), "Battle.net".into()),
        ("ea".into(), "EA app".into()),
        ("ubisoft".into(), "Ubisoft Connect".into()),
        ("rockstar".into(), "Rockstar Games".into()),
        ("sideload".into(), "Sideload".into()),
    ];
    let platforms = vec![
        ("linux".into(), "Linux".into()),
        ("windows".into(), "Windows".into()),
        ("macos".into(), "macOS".into()),
        ("dos".into(), "DOS".into()),
        ("ps1".into(), "PlayStation".into()),
        ("ps2".into(), "PlayStation 2".into()),
        ("ps3".into(), "PlayStation 3".into()),
        ("psp".into(), "PSP".into()),
        ("switch".into(), "Nintendo Switch".into()),
        ("wiiu".into(), "Wii U".into()),
        ("wii".into(), "Wii".into()),
        ("gamecube".into(), "GameCube".into()),
        ("3ds".into(), "Nintendo 3DS".into()),
        ("nds".into(), "Nintendo DS".into()),
        ("gba".into(), "Game Boy Advance".into()),
        ("snes".into(), "SNES".into()),
        ("nes".into(), "NES".into()),
        ("n64".into(), "Nintendo 64".into()),
        ("dreamcast".into(), "Dreamcast".into()),
        ("xbox".into(), "Xbox".into()),
        ("xbox360".into(), "Xbox 360".into()),
    ];
    HostOptionsCatalog { statuses, categories, platforms, stores, smart_groups }
}

/// Resolves static `options` + dynamic `options_from` into `(stored_id, display_label)`.
pub(super) fn resolve_choices(
    static_options: &[Choice],
    from: Option<&OptionsSource>,
    catalog: &HostOptionsCatalog,
    draft_values: &BTreeMap<String, Value>,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> =
        static_options.iter().map(|c| (c.value.clone(), c.label.clone().unwrap_or_else(|| c.value.clone()))).collect();
    if let Some(src) = from {
        for (id, label) in resolve_source(src, catalog, draft_values) {
            if !out.iter().any(|(existing, _)| existing == &id) {
                out.push((id, label));
            }
        }
    }
    out
}

/// Resolves `src` into `(stored_id, display_label)` pairs.
pub(super) fn resolve_source(
    src: &OptionsSource,
    catalog: &HostOptionsCatalog,
    draft_values: &BTreeMap<String, Value>,
) -> Vec<(String, String)> {
    match src {
        OptionsSource::Statuses => catalog.statuses.clone(),
        OptionsSource::Categories => catalog.categories.clone(),
        OptionsSource::Platforms => catalog.platforms.clone(),
        OptionsSource::Stores => catalog.stores.clone(),
        OptionsSource::SmartGroups => catalog.smart_groups.clone(),
        OptionsSource::Setting(key) => draft_values
            .get(key)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .enumerate()
                    .filter_map(|(i, item)| {
                        let obj = item.as_object()?;
                        let id = obj
                            .get("id")
                            .or_else(|| obj.get("name"))
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("{}", i + 1));
                        let label = obj
                            .get("name")
                            .or_else(|| obj.get("label"))
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .unwrap_or_else(|| id.clone());
                        Some((id, label))
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}
