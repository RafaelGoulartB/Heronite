use super::*;
use crate::diagnose::pe::tests::pe_with;
use crate::diagnose::pe::MACHINE_X64;
use crate::reshade::fetch;
use crate::reshade::install::install;
use crate::reshade::install::tests::{game, net, ops, request, Game};

fn installed(preset: Option<&str>) -> (Game, crate::net::FakeNet) {
    let g = game();
    let net = net();
    let p = preset.map(|text| {
        let path = g._data.path().join("Machete.ini");
        std::fs::write(&path, text).unwrap();
        path
    });
    install(&ops(&g.paths, &net), &request(&g, p), None).unwrap();
    (g, net)
}

fn trash(into: &Path) -> impl Fn(&Path) -> Result<(), String> + '_ {
    move |p: &Path| std::fs::rename(p, into.join(p.file_name().unwrap())).map_err(|e| e.to_string())
}

#[test]
fn switching_renames_the_dll() {
    let (g, _) = installed(None);
    let dir = g.dir.path();
    let m = set_enabled(&g.paths, "sp", false).unwrap();
    assert!(!m.enabled && !dir.join("dxgi.dll").exists() && dir.join("dxgi.dll.heronite-off").exists());
    set_enabled(&g.paths, "sp", true).unwrap();
    assert!(dir.join("dxgi.dll").exists() && !dir.join("dxgi.dll.heronite-off").exists());
}

#[test]
fn removing_deletes_heronites_files_and_trashes_the_settings() {
    let (g, _) = installed(Some("Techniques=Tonemap@Tonemap.fx\n"));
    let dir = g.dir.path();
    std::fs::write(dir.join("reshade-shaders/Shaders/SweetFX/Curves.fx"), "my edit").unwrap();
    std::fs::write(dir.join("ReShade.log"), "log").unwrap();
    let bin = tempfile::tempdir().unwrap();
    let r = remove(&g.paths, "sp", &trash(bin.path())).unwrap();
    assert!(!dir.join("dxgi.dll").exists());
    assert!(!dir.join("reshade-shaders/Shaders/ReShade.fxh").exists());
    assert_eq!(r.kept, ["reshade-shaders/Shaders/SweetFX/Curves.fx"]);
    assert!(dir.join("reshade-shaders/Shaders/SweetFX/Curves.fx").exists());
    assert!(!dir.join("reshade-shaders/Textures").exists());
    for f in ["ReShade.ini", "Machete.ini", "ReShade.log"] {
        assert!(!dir.join(f).exists() && bin.path().join(f).exists(), "{f}");
    }
    assert!(dir.join("FL_2027.exe").exists());
    assert!(manifest::load(&g.paths, "sp").is_none());
}

#[test]
fn removing_a_package_keeps_shared_and_edited_files() {
    let (g, _) = installed(None);
    let dir = g.dir.path();
    std::fs::write(dir.join("reshade-shaders/Shaders/SweetFX/Curves.fx"), "my edit").unwrap();
    let (m, kept) = remove_source(&g.paths, "sp", "SweetFX").unwrap();
    assert_eq!(kept.files, ["reshade-shaders/Shaders/SweetFX/Curves.fx"]);
    assert!(!dir.join("reshade-shaders/Shaders/SweetFX/Tonemap.fx").exists());
    assert!(dir.join("reshade-shaders/Shaders/ReShade.fxh").exists());
    assert_eq!(m.file("reshade-shaders/Shaders/ReShade.fxh").unwrap().source, ["Standard effects"]);
    assert_eq!(m.packages, ["Standard effects"]);
}

#[test]
fn a_manual_install_is_adopted_as_it_is() {
    let g = game();
    let dir = g.dir.path();
    let dll = pe_with(MACHINE_X64, &[], Some("ReShade"), 0);
    std::fs::write(dir.join("dxgi.dll"), &dll).unwrap();
    std::fs::write(dir.join("ReShade.ini"), "[GENERAL]\nPresetPath=.\\MachetePES21.ini\n").unwrap();
    std::fs::write(dir.join("MachetePES21.ini"), "Techniques=Tonemap@Tonemap.fx\n").unwrap();
    std::fs::create_dir_all(dir.join("reshade-shaders/Shaders")).unwrap();
    std::fs::write(dir.join("reshade-shaders/Shaders/Tonemap.fx"), "t").unwrap();
    std::fs::create_dir_all(dir.join("reshade-shaders/Textures")).unwrap();
    std::fs::write(dir.join("reshade-shaders/Textures/lut.png"), "p").unwrap();
    let m = adopt(&g.paths, "sp", dir, "dxgi.dll").unwrap();
    assert!(m.adopted && m.enabled);
    assert_eq!((m.api.as_str(), m.arch.as_str(), m.preset.as_deref()), ("dxgi", "x64", Some("MachetePES21.ini")));
    assert_eq!(m.extra_sources, [ADOPTED]);
    assert_eq!(m.file("reshade-shaders/Textures/lut.png").unwrap().kind, Kind::Texture);
    assert_eq!(std::fs::read(dir.join("dxgi.dll")).unwrap(), dll);
    set_enabled(&g.paths, "sp", false).unwrap();
    assert!(dir.join("dxgi.dll.heronite-off").exists());
    set_enabled(&g.paths, "sp", true).unwrap();
    let net = net();
    let previous = manifest::load(&g.paths, "sp").unwrap();
    let m = install(&ops(&g.paths, &net), &request(&g, None), Some(&previous)).unwrap();
    assert!(!m.adopted);
    assert!(fetch::validate_dll(&dir.join("dxgi.dll"), Arch::X64).is_ok());
    assert!(std::fs::read_to_string(dir.join("ReShade.ini")).unwrap().contains("PresetPath=.\\MachetePES21.ini"));
}

#[test]
fn the_launch_names_the_dll_only_under_wine_and_when_it_is_on() {
    use crate::reshade::{apply, ReShade};
    let (g, _) = installed(None);
    let on = ReShade { enabled: true, api: "auto".into(), ..Default::default() };
    let mut env = crate::env::Env::new();
    env.insert("WINEDLLOVERRIDES".into(), "winemenubuilder.exe=d".into());
    let line = apply(&mut env, &g.paths, "sp", &on, true).unwrap();
    assert!(line.starts_with("ReShade 6.8.0 (dxgi, x64) at "), "{line}");
    assert_eq!(env["WINEDLLOVERRIDES"], "winemenubuilder.exe=d;dxgi=n,b");
    let mut windows = crate::env::Env::new();
    assert!(apply(&mut windows, &g.paths, "sp", &on, false).is_some());
    assert!(windows.is_empty());
    let mut off = crate::env::Env::new();
    assert!(apply(&mut off, &g.paths, "sp", &ReShade::default(), true).is_none());
    set_enabled(&g.paths, "sp", false).unwrap();
    assert!(apply(&mut off, &g.paths, "sp", &on, true).is_none());
    assert!(off.is_empty());
    assert!(apply(&mut off, &g.paths, "other", &on, true).is_none());
}

#[test]
fn a_trash_that_refuses_files_does_not_leave_reshade_half_removed() {
    let (g, _) = installed(Some("Techniques=Tonemap@Tonemap.fx\n"));
    let dir = g.dir.path();
    let r = remove(&g.paths, "sp", &|_: &Path| Err("no trash on this drive".to_string())).unwrap();
    assert_eq!(r.not_trashed, ["Machete.ini", "ReShade.ini"]);
    assert!(r.trashed.is_empty());
    assert!(dir.join("ReShade.ini").exists() && dir.join("Machete.ini").exists());
    assert!(!dir.join("dxgi.dll").exists() && !dir.join("reshade-shaders").exists());
    assert!(manifest::load(&g.paths, "sp").is_none());
    assert_eq!(recover(&g.paths, "sp"), None);
    assert!(!dir.join("dxgi.dll").exists());
}
