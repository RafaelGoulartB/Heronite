use serde_json::{json, Value};

use super::*;

const HEADER: &str = "(21:04:41) [INFO]:    Launching \"Calluna\" (sideload)\n(21:04:41) [INFO]:    Native? false\n";

fn log(output: &str) -> String {
    format!("{HEADER}(21:04:42) [INFO]:    Launching Calluna: umu-run game.exe\n(21:04:42) [INFO]:    Game Output:\n{output}\n(21:04:44) [INFO]:    Game process exited with code 53\n")
}

fn settings(v: Value) -> GameSettings {
    GameSettings::from_map(v.as_object().unwrap(), "/home/u")
}

fn proton() -> GameSettings {
    settings(json!({"wineVersion": {"bin": "/t/GE-Proton10/proton", "name": "GE-Proton10", "type": "proton"}}))
}

fn wine() -> GameSettings {
    settings(json!({"wineVersion": {"bin": "/usr/bin/wine", "name": "Wine", "type": "wine"}}))
}

struct Case {
    log: String,
    kind: RunKind,
    settings: GameSettings,
    imports: Vec<String>,
    winetricks: Vec<String>,
    anticheat: Option<AntiCheatInfo>,
    system: System,
    failed: bool,
    can_repair: bool,
}

impl Case {
    fn new(output: &str) -> Self {
        Case {
            log: log(output),
            kind: RunKind::Proton,
            settings: proton(),
            imports: Vec::new(),
            winetricks: Vec::new(),
            anticheat: None,
            system: System { max_map_count: Some(MAX_MAP_COUNT), ..Default::default() },
            failed: true,
            can_repair: false,
        }
    }

    fn run(&self) -> Vec<Finding> {
        diagnose(&Inputs {
            log: Some(&self.log),
            kind: self.kind,
            settings: &self.settings,
            imports: &self.imports,
            winetricks: &self.winetricks,
            anticheat: self.anticheat.as_ref(),
            system: &self.system,
            failed: self.failed,
            can_repair: self.can_repair,
        })
    }
}

fn problems(f: &[Finding]) -> Vec<&Problem> {
    f.iter().map(|f| &f.problem).collect()
}

#[test]
fn missing_visual_cpp_offers_its_redistributable() {
    let c = Case::new(
        r#"0024:err:module:import_dll Library MSVCP140.dll (which is needed by L"C:\\Games\\Calluna\\Calluna.exe") not found
0024:err:module:import_dll Library VCRUNTIME140_1.dll (which is needed by L"C:\\Games\\Calluna\\Calluna.exe") not found
0024:err:module:loader_init Importing dlls for L"C:\\Games\\Calluna\\Calluna.exe" failed, status c0000135"#,
    );
    let f = c.run();
    assert_eq!(f.len(), 1);
    assert_eq!(
        f[0].problem,
        Problem::MissingDlls { dlls: vec!["MSVCP140.dll".into(), "VCRUNTIME140_1.dll".into()], verbs: vec!["vcrun2022".into()] }
    );
    assert_eq!(f[0].fixes, [Fix::Winetricks(vec!["vcrun2022".into()])]);
    assert_eq!(f[0].evidence.len(), 2);
    assert!(f[0].actionable());
    assert!(opens_by_itself(&f));
}

#[test]
fn the_header_and_settings_are_not_read_as_game_output() {
    let mut c = Case::new("ready");
    c.log = format!("{HEADER}\"eacRuntime\": false, \"Unhandled exception\"\n(21:04:42) [INFO]:    Game Output:\nok\n");
    c.failed = false;
    assert!(c.run().is_empty());
}

#[test]
fn a_crash_without_a_known_cause_offers_another_proton() {
    let f = Case::new("wine: Unhandled page fault on read access to 0000000000000000 at address 0000000140001000").run();
    assert_eq!(problems(&f), [&Problem::Crash]);
    assert_eq!(f[0].fixes, [Fix::OtherProton]);
    assert!(!f[0].sure);
    assert!(!opens_by_itself(&f));
    let mut c = Case::new("wine: Unhandled page fault");
    c.kind = RunKind::Wine;
    c.settings = wine();
    assert_eq!(c.run()[0].fixes, [Fix::UseProton(Vec::new())]);
}

fn anticheat(status: &str, names: &[&str]) -> Option<AntiCheatInfo> {
    Some(AntiCheatInfo { status: status.into(), anticheats: names.iter().map(|s| s.to_string()).collect() })
}

#[test]
fn a_supported_anticheat_turns_its_runtime_on() {
    let mut c = Case::new("");
    c.failed = false;
    c.anticheat = anticheat("Supported", &["Easy Anti-Cheat"]);
    let f = c.run();
    assert_eq!(f[0].problem, Problem::AntiCheat { names: vec!["Easy Anti-Cheat".into()], status: AntiCheatStatus::Works });
    assert_eq!(f[0].fixes, [Fix::Settings(vec![("eacRuntime", Value::Bool(true))])]);
    assert!(opens_by_itself(&f));
    c.kind = RunKind::Wine;
    c.settings = wine();
    assert_eq!(c.run()[0].fixes, [Fix::UseProton(vec![("eacRuntime", Value::Bool(true))])]);
    let mut c = Case::new("");
    c.failed = false;
    c.settings = settings(json!({"wineVersion": {"bin": "/t/p/proton", "type": "proton"}, "eacRuntime": true}));
    c.anticheat = anticheat("Running", &["Easy Anti-Cheat"]);
    assert!(c.run().is_empty());
}

#[test]
fn vulkan_failures_offer_the_drivers_of_the_distribution() {
    let mut c = Case::new("err:   DxvkInstance: Failed to create instance\nerr:   vkCreateInstance failed: VK_ERROR_INCOMPATIBLE_DRIVER");
    c.system.distro = Distro::Arch;
    c.system.gpu = Some(crate::gpu::Vendor::Amd);
    let f = c.run();
    assert_eq!(problems(&f), [&Problem::Vulkan]);
    assert_eq!(
        f[0].fixes,
        [Fix::Terminal("sudo pacman -S --needed vulkan-icd-loader lib32-vulkan-icd-loader vulkan-radeon lib32-vulkan-radeon".into())]
    );
    assert_eq!(f[0].evidence.len(), 2);
}

#[test]
fn what_can_be_fixed_comes_first() {
    let mut c = Case::new("0124:err:d3d12:d3d12_create_device Failed to create device");
    c.kind = RunKind::Wine;
    c.settings = wine();
    c.anticheat = anticheat("Denied", &["BattlEye"]);
    c.imports = vec!["d3d12.dll".into()];
    let f = c.run();
    assert_eq!(f[0].problem, Problem::Dx12WithoutVkd3d);
    assert!(matches!(f[1].problem, Problem::AntiCheat { .. }));
    assert!(opens_by_itself(&f));
}
