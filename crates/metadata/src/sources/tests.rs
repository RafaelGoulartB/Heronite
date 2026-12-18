use std::collections::BTreeSet;
use std::sync::Arc;

use heronite_data::models::LocalGameMeta;
use heronite_data::settings::STORE_MEDIA;
use parking_lot::RwLock;

use super::*;
use crate::igdb::Igdb;
use crate::providers::StoreLibraries;
use crate::steam::SteamState;
use crate::types::{MatchedBy, MetadataApplyArgs};

fn registry() -> SourceRegistry {
    SourceRegistry::builtin(Shared {
        igdb: Arc::new(Igdb::new()),
        steam: Arc::new(SteamState::default()),
        stores: Arc::new(StoreLibraries::default()),
        playnite: Arc::new(RwLock::new(None)),
        launchbox: Arc::new(crate::launchbox::LaunchBox::new()),
        gamedb: Arc::new(crate::gamedb::GameDbState::default()),
    })
}

fn ids<'a>(list: impl Iterator<Item = &'a SourceDescriptor>) -> Vec<&'a str> {
    list.map(|d| d.id.as_str()).collect()
}

#[test]
fn lookups_keep_the_provider_order() {
    let reg = registry();
    let lookups: Vec<&str> = reg.lookups().map(|s| s.descriptor().id.as_str()).collect();
    assert_eq!(
        lookups,
        ["igdb", "steam", "store", "storeReviews", "gog", "epic", "lutris", "playnite", "launchbox", "steamgriddb", "libretro", "gamedb"]
    );
    let online: Vec<&str> = reg.lookups().map(|s| s.descriptor()).filter(|d| d.network).map(|d| d.id.as_str()).collect();
    assert_eq!(
        online,
        ["igdb", "steam", "storeReviews", "lutris", "steamgriddb", "libretro", "gamedb"],
        "the sources that use the network"
    );
    let searchable: Vec<&str> = reg.lookups().map(|s| s.descriptor()).filter(|d| d.searchable).map(|d| d.id.as_str()).collect();
    assert_eq!(
        searchable,
        ["igdb", "steam", "gog", "epic", "lutris", "launchbox", "steamgriddb", "gamedb"],
        "the sources a game can be linked to and unlinked from"
    );
    assert_eq!(
        ids(reg.descriptors()),
        [
            "igdb",
            "steam",
            "store",
            "storeReviews",
            "gog",
            "epic",
            "lutris",
            "playnite",
            "launchbox",
            "steamgriddb",
            "libretro",
            "webimages",
            "howlongtobeat",
            "steamtags",
            "protondb",
            "gamedb"
        ]
    );
    assert_eq!(ids(reg.descriptors()), ids(builtin_descriptors().iter()));
    let unique: BTreeSet<_> = reg.descriptors().map(|d| d.id.as_str()).collect();
    assert_eq!(unique.len(), builtin_descriptors().len());
}

fn args(steam: Option<&str>) -> MetadataApplyArgs {
    MetadataApplyArgs {
        app_name: "a".into(),
        runner: "sideload".into(),
        title: "Game".into(),
        steam_app_id: steam.map(Into::into),
        ..Default::default()
    }
}

fn overlay(f: impl FnOnce(&mut LocalGameMeta)) -> LocalGameMeta {
    let mut m: LocalGameMeta = serde_json::from_str(r#"{"appName":"a","runner":"sideload"}"#).unwrap();
    f(&mut m);
    m
}

#[test]
fn source_game_metadata_identity_requires_the_native_store() {
    let mut a = args(Some("620"));
    assert_eq!(SourceGame::new(&a, None, &[]).metadata_store_id, None, "linked Steam id alone");
    a.app_name = "steam_620".into();
    assert_eq!(SourceGame::new(&a, None, &[]).metadata_store_id.as_deref(), Some("steam-620"));
    let manual = overlay(|m| {
        m.source = "manual".into();
        m.steam_app_id = Some("620".into());
    });
    assert!(SourceGame::new(&a, Some(&manual), &[]).metadata_store_id.is_none(), "overlay overrides inferred native identity");
    let steam = overlay(|m| {
        m.source = "steam".into();
        m.steam_app_id = Some("400".into());
    });
    let game = SourceGame::new(&a, Some(&steam), &[]);
    assert_eq!(game.steam_app_id.as_deref(), Some("620"));
    assert_eq!(game.metadata_store_id.as_deref(), Some("steam-400"), "own overlay id, not a joined id");
    let mut wire = serde_json::to_value(&game).unwrap();
    assert!(wire.get("metadataStoreId").is_none());
    wire["metadataStoreId"] = serde_json::json!("steam-620");
    assert!(serde_json::from_value::<SourceGame>(wire).unwrap().metadata_store_id.is_none());

    a.runner = "gog".into();
    a.app_name = "1259935712".into();
    assert_eq!(SourceGame::new(&a, None, &[]).metadata_store_id.as_deref(), Some("gog-1259935712"));
    for invalid in ["0", "not-a-number", "-1"] {
        a.app_name = invalid.into();
        assert!(SourceGame::new(&a, None, &[]).metadata_store_id.is_none());
    }
    let emulator = overlay(|m| m.launch_kind = "emulator".into());
    a.runner = "steam".into();
    a.app_name = "620".into();
    assert!(SourceGame::new(&a, Some(&emulator), &[]).metadata_store_id.is_none());
}

#[test]
fn gamedb_offers_only_supported_pc_game_metadata() {
    let reg = registry();
    let d = reg.get("gamedb").unwrap();
    assert!(d.searchable && d.network && d.needs == Needs::Nothing);
    assert_eq!(d.applies_to, AppliesTo::Pc);
    assert!(d.about.as_deref().is_some_and(|about| about.starts_with("Data from IGDB via LizardByte GameDB.")));
    assert_eq!(d.finds_by, [MatchedBy::SourceId, MatchedBy::SteamId, MatchedBy::Game, MatchedBy::ExactTitle, MatchedBy::FuzzyTitle]);
    assert_eq!(
        d.provides,
        [
            "description",
            "releaseDate",
            "developers",
            "genres",
            "themes",
            "gameModes",
            "platforms",
            "series",
            heronite_data::reviews::COMMUNITY_RATINGS,
            "ageRatings",
            "cover",
            "hero",
            STORE_MEDIA,
        ]
    );
    assert!(!d.applies_to.matches(&SourceGame { emulated: true, ..Default::default() }));
    assert!(d.applies_to.matches(&SourceGame::default()));
}

struct Ext(SourceDescriptor, SourceHealth);

impl MetadataSource for Ext {
    fn descriptor(&self) -> &SourceDescriptor {
        &self.0
    }
    fn lookup(&self, _: &SourceContext<'_>, _: &SourceGame) -> crate::types::Lookup<crate::types::MetadataCandidate> {
        crate::types::Lookup::NotFound
    }
    fn health(&self) -> SourceHealth {
        self.1.clone()
    }
}

fn ext(id: &str, version: &str, kind: &str, provides: &[&str], health: SourceHealth) -> Arc<dyn MetadataSource> {
    let d: SourceDescriptor = serde_json::from_value(serde_json::json!({
        "id": id, "name": id, "kind": kind, "provides": provides, "network": true, "searchable": true,
        "extension": {"version": version, "author": "x"}
    }))
    .unwrap();
    Arc::new(Ext(d, health))
}

#[test]
fn extensions_are_added_after_the_built_ins_and_never_take_their_ids() {
    let reg = registry();
    let reg = reg.with_source(ext("mydb", "1.0.0", "details", &["description", "series"], SourceHealth::Ok)).unwrap();
    let reg = reg.with_source(ext("pics", "1.0.0", "pictures", &["coverSquare"], SourceHealth::Ok)).unwrap();
    assert_eq!(ids(reg.descriptors()).last().copied(), Some("pics"));
    let reg = reg.with_source(ext("mydb", "2.0.0", "details", &["description", "series"], SourceHealth::Ok)).unwrap();
    assert_eq!(reg.descriptors().filter(|d| d.id == "mydb").count(), 1);
    assert_eq!(reg.get("mydb").unwrap().extension.as_ref().unwrap().version, "2.0.0");
    for taken in ["igdb", "steamgriddb", "protondb", "manual", "keep", "auto", "clear"] {
        assert!(is_reserved_id(taken), "{taken}");
        assert!(reg.with_source(ext(taken, "1.0.0", "details", &["description"], SourceHealth::Ok)).is_err(), "{taken}");
        assert!(reg.without_source(taken).is_none());
    }
    let mut m = heronite_data::settings::normalize_metadata(None);
    assert_eq!(reg.field_order(&m, "series"), ["igdb", "playnite", "mydb"]);
    assert_eq!(reg.field_order(&m, "coverSquare"), ["steamgriddb", "launchbox", "libretro", "pics"]);
    m.field_priority.insert("series".into(), vec!["playnite".into()]);
    assert_eq!(reg.field_order(&m, "series"), ["playnite", "mydb"]);
    assert!(!reg.is_order_customised(&m));
    m.source_order = reg.order_after_move(&m, "mydb", 0).unwrap();
    assert_eq!(reg.field_order(&m, "description").first().map(String::as_str), Some("mydb"));
    let reg = reg.without_source("mydb").unwrap();
    assert!(reg.get("mydb").is_none() && reg.without_source("mydb").is_none());
}

#[test]
fn a_source_that_is_not_healthy_shows_why_and_is_not_searched() {
    let (dir, http) = (tempfile::tempdir().unwrap(), crate::http::Http::default());
    let paths = heronite_data::paths::DataPaths::at(dir.path());
    let broken = SourceHealth::LoadFailed("api = 9".into());
    let reg = registry()
        .with_source(ext("broken", "1.0.0", "details", &["description"], broken.clone()))
        .unwrap()
        .with_source(ext("tired", "1.0.0", "extras", &["features"], SourceHealth::Failing("boom".into())))
        .unwrap();
    assert_eq!(reg.health("broken"), broken);
    assert!(reg.health("igdb").is_ok() && reg.health("unknown").is_ok());
    let m = heronite_data::settings::normalize_metadata(None);
    let rows = reg.rows(&paths, &m, &rows::TestResults::default());
    let row = |id: &str| rows.iter().find(|r| r.descriptor.id == id).unwrap().clone();
    assert_eq!((row("broken").status, row("broken").problem.as_deref()), (SourceStatus::LoadFailed, Some("api = 9")));
    let tired = row("tired");
    assert_eq!((tired.status, tired.problem.as_deref()), (SourceStatus::Failing, Some("boom")));
    assert!(tired.reorderable && tired.fields.iter().all(|f| f.switchable), "an extension's fields feed the merge");
    assert!(row("igdb").problem.is_none());
    let ctx = SourceContext::new(&paths, &http);
    assert!(matches!(reg.search(&ctx, "tired", "x"), crate::types::Lookup::Skipped));
    let mut off = m.clone();
    heronite_data::source_prefs::set_on(&mut off, "tired", false);
    heronite_data::source_prefs::set_on(&mut off, "broken", false);
    let rows = reg.rows(&paths, &off, &rows::TestResults::default());
    let status = |id: &str| rows.iter().find(|r| r.descriptor.id == id).unwrap().status;
    assert_eq!((status("tired"), status("broken")), (SourceStatus::Off, SourceStatus::LoadFailed));
}
