//! What the user set per metadata source, as stored in `settings.metadata`.

use crate::models::{MetadataSettings, SourcePrefs};
use crate::settings::{added_sources, default_field_priority, ADDED_SOURCES, DEFAULT_LISTED_EXTENSIONS};

/// Ids of the built-in sources whose state is read outside the metadata
/// service (legacy switches, fetch paths of their own, the app).
pub mod ids {
    pub const IGDB: &str = "igdb";
    pub const STEAMGRIDDB: &str = "steamgriddb";
    pub const WEB_IMAGES: &str = "webimages";
    pub const HOW_LONG_TO_BEAT: &str = "howlongtobeat";
    pub const STEAM_TAGS: &str = "steamtags";
    pub const PROTONDB: &str = "protondb";
    pub const GAMEDB: &str = "gamedb";
}

pub const PROTONDB_LIBRARY_OPT: &str = "libraryRatings";

pub fn protondb_library_enabled(m: &MetadataSettings) -> bool {
    is_on(m, ids::PROTONDB) && option(m, ids::PROTONDB, PROTONDB_LIBRARY_OPT).and_then(|v| v.as_bool()) == Some(true)
}

pub fn protondb_library_on(m: &MetadataSettings) -> bool {
    cfg!(target_os = "linux") && protondb_library_enabled(m)
}

/// Whether source `id` may be asked.
pub fn is_on(m: &MetadataSettings, id: &str) -> bool {
    match id {
        ids::STEAM_TAGS => m.steam_tags,
        ids::HOW_LONG_TO_BEAT => m.how_long_to_beat,
        ids::GAMEDB => m.sources.get(id).and_then(|p| p.enabled) == Some(true),
        _ => m.sources.get(id).and_then(|p| p.enabled) != Some(false),
    }
}

pub fn set_on(m: &mut MetadataSettings, id: &str, on: bool) {
    match id {
        ids::STEAM_TAGS => m.steam_tags = on,
        ids::HOW_LONG_TO_BEAT => m.how_long_to_beat = on,
        // The experimental third-party service is asked only with opt-in.
        ids::GAMEDB => edit(m, id, |p| p.enabled = on.then_some(true)),
        // On is the default: nothing to store.
        _ => edit(m, id, |p| p.enabled = (!on).then_some(false)),
    }
}

/// Whether the merge may take `field` from source `id`.
pub fn is_field_on(m: &MetadataSettings, id: &str, field: &str) -> bool {
    !m.sources.get(id).is_some_and(|p| p.fields_off.iter().any(|f| f == field))
}

pub fn set_field_on(m: &mut MetadataSettings, id: &str, field: &str, on: bool) {
    edit(m, id, |p| {
        p.fields_off.retain(|f| f != field);
        if !on {
            p.fields_off.push(field.to_owned());
        }
    });
}

/// Option `key` of source `id` as stored in `sources.<id>.options` (not the
/// options kept in their own keys, see the module docs).
pub fn option(m: &MetadataSettings, id: &str, key: &str) -> Option<serde_json::Value> {
    m.sources.get(id)?.options.get(key).cloned()
}

/// `None` removes the option.
pub fn set_option(m: &mut MetadataSettings, id: &str, key: &str, value: Option<serde_json::Value>) {
    edit(m, id, |p| match value {
        Some(v) => {
            p.options.insert(key.to_owned(), v);
        }
        None => {
            p.options.remove(key);
        }
    });
}

pub fn is_field_customised(m: &MetadataSettings, field: &str) -> bool {
    m.field_priority.get(field).is_some_and(|saved| {
        let list = without_default_listed(saved);
        let default = default_field_priority(field);
        // The default as each earlier build saved it: without the sources
        // added to the field after it, whichever they are (a source joined
        // a field after a later source did).
        let added = added_sources(field);
        let saved_before = (0..1usize << added.len()).map(|later| {
            let added_after = |id: &str| added.iter().enumerate().any(|(i, a)| later & (1 << i) != 0 && *a == id);
            default.iter().filter(|id| !added_after(id)).cloned().collect::<Vec<String>>()
        });
        saved_before.into_iter().all(|before| list != before)
    })
}

fn without_default_listed(list: &[String]) -> Vec<String> {
    let at_default_place = |i: usize| {
        DEFAULT_LISTED_EXTENSIONS.contains(&list[i].as_str()) && list[i + 1..].iter().all(|id| ADDED_SOURCES.contains(&id.as_str()))
    };
    (0..list.len()).filter(|i| !at_default_place(*i)).map(|i| list[i].clone()).collect()
}

/// Back to the default order for `field`, stored as the default list so
/// every build reads the same.
pub fn reset_field(m: &mut MetadataSettings, field: &str) {
    m.field_priority.insert(field.to_owned(), default_field_priority(field));
}

fn edit(m: &mut MetadataSettings, id: &str, f: impl FnOnce(&mut SourcePrefs)) {
    let p = m.sources.entry(id.to_owned()).or_default();
    f(p);
    if p.is_empty() {
        m.sources.shift_remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json_store;
    use crate::models::CollectionSettingsFile;
    use crate::paths::DataPaths;
    use crate::settings::{self, normalize_metadata, METADATA_FIELDS};
    use serde_json::{json, Value};

    fn read(json: &str) -> MetadataSettings {
        let file: CollectionSettingsFile = serde_json::from_str(json).unwrap();
        normalize_metadata(file.metadata.as_ref())
    }

    fn write(m: &MetadataSettings) -> Value {
        serde_json::to_value(m).unwrap()
    }

    #[test]
    fn an_older_file_reads_as_before_and_writes_no_new_keys() {
        let m = read(r#"{"metadata":{"igdbClientId":"id","steamTags":false,"fieldPriority":{"cover":["steam","igdb"]}}}"#);
        assert!(m.sources.is_empty() && m.source_order.is_empty());
        assert!(!is_on(&m, ids::STEAM_TAGS) && is_on(&m, ids::HOW_LONG_TO_BEAT) && is_on(&m, "igdb"));
        assert!(is_field_customised(&m, "cover") && !is_field_customised(&m, "hero"));
        let out = write(&m);
        assert!(out.get("sources").is_none() && out.get("sourceOrder").is_none());
        for field in METADATA_FIELDS {
            assert!(is_field_on(&m, "igdb", field));
        }
        let m =
            read(r#"{"metadata":{"fieldPriority":{"cover":["igdb","steam","lutris","playnite","store"],"hero":["exampledb","igdb"]}}}"#);
        assert!(!is_field_customised(&m, "cover") && is_field_customised(&m, "hero"));
        let m = read(
            r#"{"metadata":{"fieldPriority":{"cover":["igdb","steam","lutris","playnite","store","launchbox"],
                "coverSquare":["steamgriddb","launchbox"],"coverWide":["steam","store","steamgriddb"]}}}"#,
        );
        assert!(["cover", "coverSquare", "coverWide"].iter().all(|f| !is_field_customised(&m, f)));
        assert_eq!(m.field_priority["coverWide"], ["steam", "store", "steamgriddb"], "the saved list is kept as it is");
        let m = read(r#"{"metadata":{"fieldPriority":{"coverWide":["steamgriddb","steam","store"]}}}"#);
        assert!(is_field_customised(&m, "coverWide"));
        let m = read(r#"{"metadata":{"fieldPriority":{"coverWide":["steam","store","steamgriddb","libretro"]}}}"#);
        assert!(!is_field_customised(&m, "coverWide"));
        let m = read(r#"{"metadata":{"fieldPriority":{"coverWide":["steam","store","libretro","steamgriddb"]}}}"#);
        assert!(is_field_customised(&m, "coverWide"), "reordered by the user");
        let m = read(
            r#"{"metadata":{"fieldPriority":{"cover":["igdb","steam","lutris","playnite","store","vndb","launchbox","libretro"],
                "hero":["igdb","steam","lutris","playnite","vndb","launchbox"],"themes":["igdb","playnite","vndb"],
                "description":["igdb","steam","store","lutris","playnite","vndb"]}}}"#,
        );
        assert!(["cover", "hero", "themes", "description"].iter().all(|f| !is_field_customised(&m, f)));
        assert_eq!(m.field_priority["themes"], ["igdb", "playnite", "vndb"], "the saved list is kept as it is");
        let m = read(
            r#"{"metadata":{"fieldPriority":{"themes":["vndb","igdb","playnite"],"hero":["igdb","steam","lutris","vndb","playnite","launchbox"]}}}"#,
        );
        assert!(is_field_customised(&m, "themes") && is_field_customised(&m, "hero"));
        for saved in [r#"["igdb","gamedb","steam"]"#, r#"["igdb","steam"]"#] {
            let m = read(&format!(r#"{{"metadata":{{"fieldPriority":{{"ageRatings":{saved}}}}}}}"#));
            assert!(!is_field_customised(&m, "ageRatings"), "{saved}");
        }
        let m = read(r#"{"metadata":{"fieldPriority":{"ageRatings":["steam","igdb","gamedb"]}}}"#);
        assert!(is_field_customised(&m, "ageRatings"));
        for (field, saved) in [
            ("criticScore", r#"["igdb","gamedb","steam","launchbox"]"#),
            ("criticScore", r#"["igdb","steam","launchbox"]"#),
            ("gameModes", r#"["igdb","gamedb","launchbox"]"#),
            ("gameModes", r#"["igdb","launchbox"]"#),
        ] {
            let m = read(&format!(r#"{{"metadata":{{"fieldPriority":{{"{field}":{saved}}}}}}}"#));
            assert!(!is_field_customised(&m, field), "{field}: {saved}");
        }
        let m = read(r#"{"metadata":{"fieldPriority":{"criticScore":["steam","igdb","gamedb","launchbox"]}}}"#);
        assert!(is_field_customised(&m, "criticScore"));
        let m = read(r#"{"metadata":{"fieldPriority":{"themes":["igdb","gamedb"]}}}"#);
        assert!(is_field_customised(&m, "themes"));
        let m = read("{}");
        assert!(METADATA_FIELDS.iter().all(|f| !is_field_customised(&m, f)));
    }

    #[test]
    fn unknown_ids_and_keys_survive_a_round_trip() {
        let m = read(
            r#"{"metadata":{"fieldPriority":{"description":["exampledb","igdb"," "]},"sourceOrder":["exampledb","igdb","exampledb",""],
                "sources":{"exampledb":{"enabled":false,"options":{"lang":"ja"},"fieldsOff":["cover","cover"],"later":1},"empty":{}},
                "laterKey":{"a":1}}}"#,
        );
        assert_eq!(m.field_priority["description"], ["exampledb", "igdb"]);
        assert_eq!(m.source_order, ["exampledb", "igdb"]);
        assert!(!is_on(&m, "exampledb") && !is_field_on(&m, "exampledb", "cover"));
        assert_eq!(option(&m, "exampledb", "lang"), Some(json!("ja")));
        assert!(!m.sources.contains_key("empty"));
        let out = write(&m);
        assert_eq!(out["sources"]["exampledb"], json!({"enabled": false, "options": {"lang": "ja"}, "fieldsOff": ["cover"], "later": 1}));
        assert_eq!(out["laterKey"], json!({"a": 1}));
        let again = normalize_metadata(Some(&serde_json::from_value(out.clone()).unwrap()));
        assert_eq!(write(&again), out);
        let m = read(r#"{"metadata":{"fieldPriority":{"series":["exampledb"]}}}"#);
        assert_eq!(m.field_priority["series"], ["exampledb"]);
        let m = read(r#"{"metadata":{"fieldPriority":{"series":[]}}}"#);
        assert_eq!(m.field_priority["series"], default_field_priority("series"));
    }

    #[test]
    fn protondb_library_ratings_require_opt_in_and_an_enabled_source() {
        let mut m = read("{}");
        assert!(!protondb_library_enabled(&m));
        set_option(&mut m, ids::PROTONDB, PROTONDB_LIBRARY_OPT, Some(json!("true")));
        assert!(!protondb_library_enabled(&m));
        set_option(&mut m, ids::PROTONDB, PROTONDB_LIBRARY_OPT, Some(json!(true)));
        assert!(protondb_library_enabled(&m));
        assert_eq!(protondb_library_on(&m), cfg!(target_os = "linux"));
        set_on(&mut m, ids::PROTONDB, false);
        assert!(!protondb_library_enabled(&m));
        assert_eq!(option(&m, ids::PROTONDB, PROTONDB_LIBRARY_OPT), Some(json!(true)));
    }

    #[test]
    fn legacy_switches_stay_where_they_are() {
        let mut m = read("{}");
        set_on(&mut m, ids::STEAM_TAGS, false);
        set_on(&mut m, ids::HOW_LONG_TO_BEAT, false);
        assert!(!m.steam_tags && !m.how_long_to_beat && m.sources.is_empty());
        set_on(&mut m, ids::STEAM_TAGS, true);
        assert!(m.steam_tags && is_on(&m, ids::STEAM_TAGS));

        set_on(&mut m, ids::PROTONDB, false);
        assert_eq!(m.sources[ids::PROTONDB].enabled, Some(false));
        set_on(&mut m, ids::PROTONDB, true);
        assert!(m.sources.is_empty(), "back to the default leaves nothing behind");

        set_field_on(&mut m, "steam", "cover", false);
        set_field_on(&mut m, "steam", "cover", false);
        assert_eq!(m.sources["steam"].fields_off, ["cover"]);
        set_field_on(&mut m, "steam", "cover", true);
        assert!(m.sources.is_empty());
    }

    #[test]
    fn update_metadata_touches_only_the_metadata_section() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        std::fs::create_dir_all(paths.local_library()).unwrap();
        std::fs::write(paths.collection_settings(), r#"{"zzz":{"keep":1},"metadata":{"steamTags":true,"other":2}}"#).unwrap();
        let s = settings::update_metadata(&paths, |m| set_on(m, ids::STEAM_TAGS, false)).unwrap();
        assert!(!s.metadata.steam_tags);
        let v = json_store::read_value(&paths.collection_settings()).unwrap();
        assert_eq!(v["zzz"]["keep"], 1);
        assert_eq!(v["metadata"]["steamTags"], false);
        assert_eq!(v["metadata"]["other"], 2);
        assert!(v["metadata"].get("sources").is_none());

        let s = settings::update_metadata(&paths, |m| {
            m.field_priority.insert("cover".into(), vec!["steam".into()]);
        })
        .unwrap();
        assert!(is_field_customised(&s.metadata, "cover"));
        let s = settings::update_metadata(&paths, |m| reset_field(m, "cover")).unwrap();
        assert!(!is_field_customised(&s.metadata, "cover"));
    }
}
