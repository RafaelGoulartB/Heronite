use super::*;

const GAME: &str = r"C:\Games\Hades\Hades.exe";

fn ledger() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gpu-preferences.json");
    (dir, file)
}

#[test]
fn only_the_gpu_field_changes_and_the_others_stay_in_order() {
    assert_eq!(with_preference(None, 2), "GpuPreference=2;");
    assert_eq!(with_preference(Some(""), 1), "GpuPreference=1;");
    assert_eq!(with_preference(Some("GpuPreference=0;"), 2), "GpuPreference=2;");
    assert_eq!(
        with_preference(Some("AutoHDREnable=0;SwapEffectUpgradeEnable=1;"), 2),
        "AutoHDREnable=0;SwapEffectUpgradeEnable=1;GpuPreference=2;"
    );
    assert_eq!(
        with_preference(Some("SwapEffectUpgradeEnable=1;gpupreference=1;AutoHDREnable=1"), 2),
        "SwapEffectUpgradeEnable=1;GpuPreference=2;AutoHDREnable=1;"
    );
    assert_eq!(preference_of("AutoHDREnable=1;GpuPreference=2;"), Some(2));
    assert_eq!(preference_of("AutoHDREnable=1;"), None);
}

#[test]
fn a_new_value_is_removed_after_the_game() {
    let (_d, file) = ledger();
    let reg = FakeRegistry::default();
    let applied = apply(&reg, &file, GAME, Preference::HighPerformance).unwrap();
    assert_eq!(applied, Applied::Wrote { data: "GpuPreference=2;".into(), previous: None });
    assert_eq!(reg.get(GAME).as_deref(), Some("GpuPreference=2;"));
    assert_eq!(restore(&reg, &file, GAME).unwrap(), Restored::Removed);
    assert!(reg.is_empty());
    assert_eq!(restore(&reg, &file, GAME).unwrap(), Restored::Nothing);
}

#[test]
fn a_value_that_was_there_is_put_back_with_its_other_fields() {
    let (_d, file) = ledger();
    let before = "AutoHDREnable=1;GpuPreference=1;";
    let reg = FakeRegistry::default().with(GAME, before);
    apply(&reg, &file, GAME, Preference::HighPerformance).unwrap();
    assert_eq!(reg.get(GAME).as_deref(), Some("AutoHDREnable=1;GpuPreference=2;"));
    assert_eq!(restore(&reg, &file, GAME).unwrap(), Restored::PutBack);
    assert_eq!(reg.get(GAME).as_deref(), Some(before));
}

#[test]
fn a_change_made_in_windows_settings_meanwhile_is_never_overwritten() {
    let (_d, file) = ledger();
    let reg = FakeRegistry::default();
    apply(&reg, &file, GAME, Preference::HighPerformance).unwrap();
    reg.set(GAME, "GpuPreference=1;");
    assert_eq!(restore(&reg, &file, GAME).unwrap(), Restored::LeftAlone);
    assert_eq!(reg.get(GAME).as_deref(), Some("GpuPreference=1;"));
    assert_eq!(restore(&reg, &file, GAME).unwrap(), Restored::Nothing);
}

#[test]
fn a_session_that_crashed_still_puts_back_what_was_there_first() {
    let (_d, file) = ledger();
    let reg = FakeRegistry::default().with(GAME, "GpuPreference=1;");
    apply(&reg, &file, GAME, Preference::HighPerformance).unwrap();
    let again = apply(&reg, &file, GAME, Preference::HighPerformance).unwrap();
    assert_eq!(again, Applied::Wrote { data: "GpuPreference=2;".into(), previous: Some("GpuPreference=1;".into()) });
    assert_eq!(restore(&reg, &file, GAME).unwrap(), Restored::PutBack);
    assert_eq!(reg.get(GAME).as_deref(), Some("GpuPreference=1;"));
}

#[test]
fn names_differing_only_in_case_are_the_same_value() {
    let (_d, file) = ledger();
    let reg = FakeRegistry::default().with(&GAME.to_uppercase(), "GpuPreference=1;");
    apply(&reg, &file, GAME, Preference::HighPerformance).unwrap();
    assert_eq!(reg.len(), 1);
    assert_eq!(restore(&reg, &file, &GAME.to_lowercase()).unwrap(), Restored::PutBack);
    assert_eq!(reg.get(GAME).as_deref(), Some("GpuPreference=1;"));
}
