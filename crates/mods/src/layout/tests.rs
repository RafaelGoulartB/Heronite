use super::*;
use crate::games::find;
use crate::model::GameLinks;

fn tree(paths: &[&str]) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    for p in paths {
        let full = t.path().join(p);
        if p.ends_with('/') {
            std::fs::create_dir_all(&full).unwrap();
        } else {
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(&full, b"x").unwrap();
        }
    }
    t
}

fn profile(steam_id: &str) -> Profile {
    Profile::of(&GameLinks::default(), find(Some(steam_id), ""))
}

fn map(rules: &[CopyRule]) -> Vec<String> {
    let mut v: Vec<String> = rules.iter().map(|r| format!("{} -> {}", r.source, r.destination)).collect();
    v.sort();
    v
}

const SKYRIM: &str = "489830";

#[test]
fn skyrim_texture_mod_in_a_wrapper_goes_under_data() {
    let c = tree(&["Cool Textures-123-1/textures/a.dds", "Cool Textures-123-1/meshes/b.nif"]);
    let rules = auto(c.path(), &profile(SKYRIM), None, &ModSource::File);
    assert_eq!(map(&rules), ["Cool Textures-123-1/meshes -> Data/meshes", "Cool Textures-123-1/textures -> Data/textures"]);
    assert!(rules.iter().all(|r| r.is_folder));
}

#[test]
fn script_extender_goes_to_the_game_folder() {
    let c = tree(&["skse64_loader.exe", "skse64_1_6_1170.dll", "Data/Scripts/x.pex", "src/readme.txt"]);
    let rules = auto(c.path(), &profile(SKYRIM), None, &ModSource::File);
    assert_eq!(
        map(&rules),
        ["Data -> Data", "skse64_1_6_1170.dll -> skse64_1_6_1170.dll", "skse64_loader.exe -> skse64_loader.exe", "src -> src"]
    );
}

fn ts(namespace: &str, name: &str) -> ModSource {
    ModSource::Thunderstore { community: "valheim".into(), namespace: namespace.into(), name: name.into() }
}

fn valheim() -> Profile {
    profile("892970")
}

#[test]
fn bepinex_pack_goes_to_the_game_folder() {
    let c = tree(&["manifest.json", "icon.png", "README.md", "BepInExPack_Valheim/BepInEx/core/a.dll", "BepInExPack_Valheim/winhttp.dll"]);
    let rules = auto(c.path(), &valheim(), None, &ts("denikson", "BepInExPack_Valheim"));
    assert_eq!(map(&rules), ["BepInExPack_Valheim -> "]);
    let c = tree(&["manifest.json", "BepInEx/core/a.dll", "winhttp.dll", "doorstop_config.ini"]);
    let rules = auto(c.path(), &valheim(), None, &ModSource::File);
    assert_eq!(map(&rules), ["BepInEx -> BepInEx", "doorstop_config.ini -> doorstop_config.ini", "winhttp.dll -> winhttp.dll"]);
}

#[test]
fn thunderstore_plugin_with_plugins_and_config_folders() {
    let c = tree(&["manifest.json", "plugins/a.dll", "config/a.cfg", "patchers/p.dll", "assets/x.bundle"]);
    let rules = auto(c.path(), &valheim(), None, &ts("Author", "Thing"));
    assert_eq!(
        map(&rules),
        [
            "assets -> BepInEx/plugins/Author-Thing/assets",
            "config -> BepInEx/config",
            "patchers -> BepInEx/patchers/Author-Thing",
            "plugins -> BepInEx/plugins/Author-Thing"
        ]
    );
    let c = tree(&["BepInEx/plugins/x/a.dll", "BepInEx/config/a.cfg"]);
    assert_eq!(map(&auto(c.path(), &valheim(), None, &ts("A", "B"))), ["BepInEx -> BepInEx"]);
}

fn cyberpunk() -> Profile {
    profile("1091500")
}

#[test]
fn cyberpunk_archive_with_r6_goes_to_the_root() {
    let game = tree(&["archive/pc/content/a.archive", "bin/x64/Cyberpunk2077.exe", "r6/config/a.xml"]);
    let c = tree(&["archive/pc/mod/m.archive", "r6/scripts/m.reds"]);
    let rules = auto(c.path(), &cyberpunk(), Some(game.path()), &ModSource::File);
    assert_eq!(map(&rules), ["archive -> archive", "r6 -> r6"]);
    let c = tree(&["My Mod 2.0/archive/pc/mod/m.archive"]);
    assert_eq!(map(&auto(c.path(), &cyberpunk(), Some(game.path()), &ModSource::File)), ["My Mod 2.0/archive -> archive"]);
}

#[test]
fn witcher_mod_folder_goes_under_mods() {
    let game = tree(&["bin/x64/witcher3.exe", "content/content0/a.bundle", "dlc/dlc1/a.w3strings", "Mods/"]);
    let witcher = profile("292030");
    let c = tree(&["modFoo/content/scripts/a.ws"]);
    assert_eq!(map(&auto(c.path(), &witcher, Some(game.path()), &ModSource::File)), ["modFoo -> Mods/modFoo"]);
    let c = tree(&["mods/modFoo/content/scripts/a.ws", "readme.txt"]);
    assert_eq!(map(&auto(c.path(), &witcher, Some(game.path()), &ModSource::File)), ["mods -> mods", "readme.txt -> Mods/readme.txt"]);
    let c = tree(&["dlc/dlcFoo/content/a.bundle"]);
    assert_eq!(map(&auto(c.path(), &witcher, Some(game.path()), &ModSource::File)), ["dlc -> dlc"]);
    let c = tree(&["Wrapper v1/mods/modFoo/content/a.bundle"]);
    assert_eq!(map(&auto(c.path(), &witcher, Some(game.path()), &ModSource::File)), ["Wrapper v1/mods -> mods"]);
}

fn auto_file(c: &tempfile::TempDir, p: &Profile, game: Option<&tempfile::TempDir>) -> Vec<String> {
    map(&auto(c.path(), p, game.map(|g| g.path()), &ModSource::File))
}

#[test]
fn markers_of_the_game_keep_its_tree_and_unwrap_around_it() {
    let control = profile("870780");
    let game = tree(&["data/x.rmdp", "Control_DX12.exe"]);
    let c = tree(&["data_pc/textures/videos/intro/startvideos.tex"]);
    assert_eq!(auto_file(&c, &control, Some(&game)), ["data_pc -> data_pc"]);
    let c = tree(&["Intro Pack/data_pc/textures/a.tex"]);
    assert_eq!(auto_file(&c, &control, Some(&game)), ["Intro Pack/data_pc -> data_pc"], "a wrapper around the tree goes");
    let re4 = profile("2050650");
    let game = tree(&["re4.exe", "re_chunk_000.pak"]);
    let c = tree(&["Cool Mod/natives/STM/art/a.tex.1"]);
    assert_eq!(auto_file(&c, &re4, Some(&game)), ["Cool Mod/natives -> natives"]);
    let mhw = profile("582010");
    let c = tree(&["Some Patch/nativePC/common/a.mrl2"]);
    assert_eq!(auto_file(&c, &mhw, None), ["Some Patch/nativePC -> nativePC"]);
}

#[test]
fn generic_wrappers_are_recognized_by_their_contents_or_version_pattern() {
    let wilds = profile("2246340");
    let c = tree(&["CatLib/reframework/autorun/_CatLib/a.lua", "README.md"]);
    assert_eq!(auto_file(&c, &wilds, None), ["CatLib/reframework -> reframework"]);
    let c = tree(&["CatLib/a.lua"]);
    assert_eq!(auto_file(&c, &wilds, None), ["CatLib -> CatLib"]);
    let c = tree(&["CatLib-65-1-14/a.lua"]);
    assert_eq!(auto_file(&c, &wilds, None), ["CatLib-65-1-14/a.lua -> a.lua"]);
    let c = tree(&["reframework/autorun/a.lua", "natives/STM/b.tex"]);
    assert_eq!(map(&custom(c.path(), &wilds, None, "Testing")), ["natives -> Testing/natives", "reframework -> Testing/reframework"]);
}
