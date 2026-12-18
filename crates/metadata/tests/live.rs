use heronite_data::paths::DataPaths;
use heronite_metadata::*;

fn enabled() -> bool {
    std::env::var_os("HERONITE_LIVE").is_some()
}

fn service() -> (tempfile::TempDir, MetadataService) {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    if let Some(root) = std::env::var_os("HERONITE_FIXTURE") {
        let src = std::path::Path::new(&root).join("local_library/settings.json");
        std::fs::create_dir_all(paths.local_library()).unwrap();
        std::fs::copy(src, paths.collection_settings()).unwrap();
    }
    let svc = MetadataService::new(paths);
    (dir, svc)
}

#[test]
fn live_steam_lutris_hltb() {
    if !enabled() {
        return;
    }
    let (_d, svc) = service();
    let d = svc.steam_details("400", Some("en")).expect("steam appdetails");
    assert_eq!(d.name, "Portal");
    assert!(svc.paths.steam_details("400", "english").exists());

    let l = heronite_metadata::lutris::fetch_lutris_metadata(&svc.http, "a", "sideload", "Portal", None).into_option().expect("lutris");
    assert!(l.lutris_slug.as_deref().is_some_and(|s| s.starts_with("portal")));
    assert_eq!(l.title.as_deref(), Some("Portal"));

    let h = svc.how_long_to_beat("Portal 2", None).unwrap();
    let e = h.entry.expect("hltb");
    assert_eq!(e.game_id, Some(7231));
    assert!(e.main_story > 5.0);
    assert!(svc.paths.wiki_game_info().exists());

    let id = heronite_metadata::covers::steam_app_id_from_title(&svc.http, "Portal 2");
    assert_eq!(id.as_deref(), Some("620"));
}
