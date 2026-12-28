use std::path::Path;
use std::sync::atomic::AtomicBool;

use heronite_mods::apply::{apply, ApplyRequest};
use heronite_mods::games::{self, Profile};
use heronite_mods::install::{commit, stage, InstallCtx, Plan, Source};
use heronite_mods::{download, store, thunderstore, ModEntry, ModSource, ModsRoot};

#[test]
#[ignore]
fn thunderstore_package_with_dependencies_mounts_over_the_game() {
    let tmp = tempfile::tempdir().unwrap();
    let game_dir = tmp.path().join("Lethal Company");
    std::fs::create_dir_all(game_dir.join("Lethal Company_Data")).unwrap();
    std::fs::write(game_dir.join("Lethal Company.exe"), b"exe").unwrap();
    let root = ModsRoot::at(tmp.path().join("mods"));
    let key = "sideload_lc";
    let dirs = root.game(key);
    let mut list = store::load_or_new(&root, key, "Lethal Company");
    let known = games::find(Some("1966720"), "Lethal Company");
    list.links.thunderstore = Some("lethal-company".into());
    let profile = Profile::of(&list.links, known);
    let cancel = AtomicBool::new(false);

    let planned = thunderstore::resolve(&list, "notnotnotswipez", "MoreCompany", None, &mut |ns, name| thunderstore::package(ns, name))
        .expect("resolve");
    assert!(planned.len() >= 2, "MoreCompany needs BepInExPack: {planned:?}");
    assert!(thunderstore::is_bepinex_pack(&planned[0].namespace, &planned[0].name), "dependencies first");

    for p in &planned {
        let archive = download::download(&p.version.download_url, &dirs.downloads(), None, &[], &mut |_| {}, &cancel).expect("download");
        let staged = stage(&dirs, &Source::Archive(archive), &cancel).expect("stage");
        let ctx = InstallCtx { dirs: &dirs, game_dir: Some(&game_dir), profile: &profile };
        let entry = ModEntry {
            id: format!("ts-{}-{}", p.namespace, p.name),
            name: p.name.clone(),
            version: Some(p.version.version_number.clone()),
            enabled: true,
            source: ModSource::Thunderstore { community: "lethal-company".into(), namespace: p.namespace.clone(), name: p.name.clone() },
            ..Default::default()
        };
        commit(&ctx, &mut list, &staged, Plan::Auto, entry, None, &cancel).expect("commit");
    }
    let pack = list.mods.iter().find(|m| m.name.starts_with("BepInExPack")).unwrap();
    assert_eq!(pack.dll_overrides, ["winhttp"]);
    assert!(dirs.mod_dir(&pack.id).join("BepInEx/core").is_dir(), "the pack goes to the game root");
    let more = list.mods.iter().find(|m| m.name == "MoreCompany").unwrap();
    assert!(dirs.mod_dir(&more.id).join("BepInEx/plugins/MoreCompany.dll").is_file());

    if cfg!(not(windows)) && (heronite_mods::tool::find(Path::new("/nonexistent")).is_none() || !Path::new("/dev/fuse").exists()) {
        eprintln!("no fuse-overlayfs (set HERONITE_FUSE_OVERLAYFS): mount not checked");
        return;
    }
    let req = ApplyRequest {
        root: &root,
        tools_bin: Path::new("/nonexistent"),
        game_key: key,
        game_dir: &game_dir,
        home: None,
        known,
        loose: Default::default(),
    };
    let applied = apply(&req, &mut |_| {}, &cancel).expect("apply").expect("mods to apply");
    if cfg!(windows) {
        assert!(applied.env.is_empty(), "Windows loads the proxy DLL by itself");
    } else {
        assert_eq!(applied.env, [("WINEDLLOVERRIDES".to_string(), "winhttp=n,b".to_string())]);
    }
    assert!(game_dir.join("winhttp.dll").is_file(), "the loader shows in the game folder");
    assert!(game_dir.join("BepInEx/plugins/MoreCompany.dll").is_file());
    println!("{}", applied.summary);
    drop(applied);
    assert!(!game_dir.join("winhttp.dll").exists(), "the game folder is untouched after");
    assert!(game_dir.join("Lethal Company.exe").is_file());
}
