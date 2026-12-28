use super::tests::setup;
use super::*;
use crate::fluffy::{game_build, pak_index::sample};
use std::fs;

#[test]
fn wilds_overlaps_follow_asset_ids_and_order_across_fluffy_parts() {
    let (_t, dirs, mut list) = setup(&[("pack", true, &[]), ("hat", true, &[]), ("off", false, &[])]);
    list.title = "Monster Hunter Wilds".into();
    list.mods[0].components = Some(vec![
        fluffy::Part { name: "Base".into(), bundle: Some("Outfit".into()), key: "a".into(), enabled: true, ..Default::default() },
        fluffy::Part { name: "Extra".into(), bundle: Some("Outfit".into()), key: "b".into(), enabled: false, ..Default::default() },
    ]);
    for (index, ids) in [(0, &[1u64, 2, 3][..]), (1, &[9][..])] {
        let root = fluffy::part_dir(&dirs.mod_dir("pack"), index).join("files/pak_mods");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("A.PAK"), sample(4, ids)).unwrap();
    }
    fs::write(dirs.mod_dir("hat").join("other.pak"), sample(4, &[1, 2, 2, 0x100000003])).unwrap();
    fs::write(dirs.mod_dir("off").join("off.pak"), b"invalid").unwrap();
    let group = crate::catalog::installed_mods(&list).iter().find(|g| g.name() == "Outfit").unwrap().id();
    let c = compute(&dirs, &list);
    assert!(c.compatibility_warnings.is_empty());
    let pack = &c.per_mod["pack"];
    assert_eq!(pack.overridden_by, [("hat".to_owned(), 2)]);
    assert!(!pack.fully_overridden);
    assert!(pack.pak_files.contains("pak_mods/A.PAK"));
    assert_eq!(c.per_group[&group].overridden_by, pack.overridden_by);
    let layers = crate::layers::enabled_layers(&list);
    let (base, hat) = (layers[0].id(), layers[1].id());
    assert_eq!(c.per_layer[&hat].overrides, [(base.clone(), 2)]);
    let overlap = &c.files[pack.files[0]];
    assert_eq!(overlap.layers, [base.clone(), hat.clone()]);
    assert!(overlap.path.contains("A.PAK") && overlap.path.contains("other.pak"));
    list.layer_order = vec![hat, base];
    assert_eq!(compute(&dirs, &list).per_mod["hat"].overridden_by, [("pack".into(), 2)]);
}

#[test]
fn same_layer_overlaps_count_once_and_unreadable_paks_are_not_lost() {
    let (_t, dirs, mut list) = setup(&[("a", true, &[]), ("b", true, &[])]);
    list.title = "Monster Hunter Rise".into();
    for (id, file) in [("a", "first.pak"), ("a", "second.pak"), ("b", "first.pak")] {
        fs::write(dirs.mod_dir(id).join(file), sample(4, &[1])).unwrap();
    }
    let c = compute(&dirs, &list);
    assert_eq!(c.per_mod["b"].overrides, [("a".into(), 1)]);
    assert!(c.per_mod["a"].fully_overridden);
    assert!(c.compatibility_warnings.iter().any(|s| s.contains("second.pak") && s.contains("first.pak")));
    fs::write(dirs.mod_dir("a").join("broken.pak"), b"x").unwrap();
    let c = compute(&dirs, &list);
    assert!(!c.per_mod["a"].fully_overridden);
    assert!(c.compatibility_warnings.iter().any(|s| s.contains("broken.pak")));
    list.mods[0].install_folder = Some(".".into());
    let c = compute(&dirs, &list);
    assert!(c.compatibility_warnings.is_empty());
    assert!(c.per_mod["b"].overrides.is_empty());
}

#[test]
fn mixed_pak_and_loose_precedence_is_not_inferred_from_layer_order() {
    let (_t, dirs, list) = setup(&[("pack", true, &[]), ("loose", true, &["natives/STM/pl/a.tex.28"])]);
    fs::write(dirs.mod_dir("pack").join("armor.pak"), sample(4, &[0xbb99b87c4d9e6840])).unwrap();
    let game = games::find(Some("1446780"), "");
    let c = compute_for(&dirs, &list, game, loose::Layout::RiseGamePass, None);
    assert!(c.per_mod["pack"].overridden_by.is_empty());
    assert!(c.compatibility_warnings.iter().any(|s| s.contains("armor.pak") && s.contains("a.tex.143221028")));
    assert!(compute_for(&dirs, &list, game, loose::Layout::Original, None).compatibility_warnings.is_empty());
}

#[test]
fn forced_directory_checks_the_effective_config_and_game_version_without_writing() {
    let (t, dirs, mut list) = setup(&[("armor", true, &[])]);
    let game = t.path().join("game");
    fs::create_dir(&game).unwrap();
    let check = |list: &ModList, id| {
        compute_for(&dirs, list, games::find(Some(id), ""), loose::Layout::Original, Some(&game)).compatibility_warnings
    };
    let wilds = "2246340";
    fs::write(game.join("re_chunk_000.pak"), sample(4, &[42])).unwrap();
    fs::write(dirs.mod_dir("armor").join("armor.pak"), sample(2, &[42])).unwrap();
    let issues = check(&list, wilds);
    assert_eq!(issues.len(), 1);
    assert!(issues[0].contains("armor.pak"));
    list.force_pak_mods = true;
    assert_eq!(check(&list, wilds).len(), 2);
    assert!(check(&list, "582010").is_empty());
    fs::write(dirs.mod_dir("armor").join("armor.pak"), sample(4, &[42])).unwrap();
    assert!(check(&list, "1446780").is_empty());
    fs::write(game.join("dinput8.dll"), "loader").unwrap();
    fs::write(game.join("re2_fw_config.txt"), "IntegrityCheckBypass_LoadPakDirectory=false").unwrap();
    assert_eq!(check(&list, wilds).len(), 1);
    fs::create_dir_all(dirs.overwrite()).unwrap();
    fs::write(dirs.overwrite().join("re2_fw_config.txt"), "IntegrityCheckBypass_LoadPakDirectory=true").unwrap();
    assert!(check(&list, wilds).is_empty());
    assert_eq!(fs::read_to_string(game.join("re2_fw_config.txt")).unwrap(), "IntegrityCheckBypass_LoadPakDirectory=false");
    assert_eq!(fs::read(game.join("re_chunk_000.pak")).unwrap(), sample(4, &[42]));
}

#[test]
fn update_notice_compares_the_last_modded_build_for_world_and_wilds() {
    for (id, filename) in [("582010", "MonsterHunterWorld.exe"), ("2246340", "re_chunk_000.pak")] {
        let (t, dirs, list) = setup(&[("armor", true, &["armor.bin"])]);
        let known = games::find(Some(id), "").unwrap();
        let game = t.path().join("game");
        fs::create_dir(&game).unwrap();
        let check = || compute_for(&dirs, &list, Some(known), loose::Layout::Original, Some(&game)).compatibility_warnings;
        let save = || game_build::record(&dirs, &game_build::snapshot(known, &dirs, &game).unwrap());
        fs::write(game.join(filename), "before").unwrap();
        assert!(check().is_empty());
        save();
        fs::write(game.join("settings.ini"), "new").unwrap();
        assert!(check().is_empty());
        fs::write(game.join(filename), "updated").unwrap();
        assert_eq!(check().len(), 1);
        save();
        assert!(check().is_empty());
    }
}
