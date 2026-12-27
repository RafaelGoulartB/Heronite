use super::*;
use crate::platforms::PLATFORMS;

#[test]
fn the_platforms_with_and_without_a_folder() {
    let without: Vec<&str> = PLATFORMS.iter().filter(|p| p.names_in(Database::Libretro).is_empty()).map(|p| p.id).collect();
    assert_eq!(
        without,
        [
            "nintendo_switch",
            "nintendo_switch2",
            "sony_playstation3",
            "sony_playstation4",
            "sony_psvita",
            "microsoft_xbox360",
            "arcade",
            "android",
            "pc_dos",
            "pc_windows",
            "pc"
        ]
    );
    assert_eq!(PLATFORMS.len() - without.len(), 43);
    let snes = platforms::by_id("nintendo_super_nes").unwrap();
    assert_eq!(snes.names_in(Database::Libretro)[0], "Nintendo - Super Nintendo Entertainment System");
    assert_eq!(platforms::from_database(Database::Libretro, "Sony - PlayStation").map(|p| p.id), Some("sony_playstation"));
    assert_eq!(platforms::from_database(Database::Libretro, "Nintendo - Game Boy Color").map(|p| p.id), Some("nintendo_gameboy"));
    assert_eq!(platforms::from_database(Database::Libretro, "Sony - PlayStation 3"), None);
}

#[test]
fn the_extension_picks_the_system() {
    let gb = platforms::by_id("nintendo_gameboy").unwrap();
    assert_eq!(systems_for(gb, Some("Tetris (World).gb")), ["Nintendo - Game Boy"]);
    assert_eq!(systems_for(gb, Some("Pokemon - Crystal Version (USA, Europe).GBC")), ["Nintendo - Game Boy Color"]);
    assert_eq!(
        systems_for(gb, Some("Tetris (World).zip")),
        ["Nintendo - Game Boy", "Nintendo - Game Boy Color"],
        "an archive says nothing"
    );
    assert_eq!(systems_for(gb, None), ["Nintendo - Game Boy", "Nintendo - Game Boy Color"]);
    let snes = platforms::by_id("nintendo_super_nes").unwrap();
    assert_eq!(systems_for(snes, Some("Super Metroid (Japan, USA) (En,Ja).sfc")), ["Nintendo - Super Nintendo Entertainment System"]);
    assert_eq!(systems_for(snes, Some("BS Zelda.bs")), ["Nintendo - Satellaview"]);
    let pce = platforms::by_id("nec_turbografx_16").unwrap();
    assert_eq!(systems_for(pce, Some("Bonk's Adventure (USA).pce")), ["NEC - PC Engine - TurboGrafx 16"]);
    assert_eq!(systems_for(pce, Some("Gate of Thunder (USA).chd")).len(), 3, "a disc image says nothing: every system is asked");
    assert_eq!(systems_for(pce, Some("SuperGrafx.sgx")), ["NEC - PC Engine SuperGrafx"]);
    let ps = platforms::by_id("sony_playstation").unwrap();
    assert_eq!(systems_for(ps, Some("Castlevania - Symphony of the Night (USA).cue")), ["Sony - PlayStation"]);
    let ps3 = platforms::by_id("sony_playstation3").unwrap();
    assert!(systems_for(ps3, Some("EBOOT.BIN")).is_empty());
}

#[test]
fn the_shape_decides_the_family() {
    use CoverFamily::*;
    for (w, h, family, what) in [
        (512, 357, Wide, "SNES, N64: landscape boxes"),
        (512, 512, Square, "PlayStation, Game Boy Advance"),
        (512, 504, Square, "Dreamcast"),
        (355, 512, Tall, "NES"),
        (359, 512, Tall, "NES"),
        (512, 731, Tall, "Mega Drive"),
        (483, 680, Tall, "Mega Drive"),
        (512, 883, Tall, "PSP"),
        (512, 724, Tall, "PlayStation 2"),
        (512, 663, Tall, "Amiga"),
        (512, 416, Square, "ratio 1.23: a little wide, still square"),
        (512, 1024, Tall, "very tall"),
        (1000, 1000, Square, ""),
        (1920, 1080, Wide, ""),
    ] {
        assert_eq!(family_of(w, h), family, "{w}x{h} ({what})");
    }
    assert_eq!(family_of(3, 4), Tall);
    assert_eq!(family_of(5, 7), Tall);
    assert_eq!(family_of(100, 118), Tall);
    assert_eq!(family_of(100, 117), Square);
    assert_eq!(family_of(133, 100), Wide);
    assert_eq!(family_of(132, 100), Square);
}
