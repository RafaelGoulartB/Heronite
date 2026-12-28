use heronite_data::collection::Game;
use heronite_i18n::{tr, trc};
use heronite_launch::host::{run_mode, Os, RunMode};
use heronite_launch::native::{effective_platform, Platform};
use heronite_launch::SystemProbe;
use heronite_wine::WineInstallation;
use serde_json::{json, Value};

use crate::icons::Icon;

/// Categories of the game settings, by what the user wants to change (the
/// General one only exists for the global settings). What each holds is
/// `layout::blocks`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Section {
    General,
    Start,
    Compatibility,
    Graphics,
    Performance,
    Controller,
    Saves,
    Sandbox,
}

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Section::General => tr!("General"),
            // The category, not the button ("Start the game").
            Section::Start => trc!("category", "Start"),
            Section::Compatibility => tr!("Compatibility"),
            Section::Graphics => tr!("Graphics"),
            Section::Performance => tr!("Performance"),
            Section::Controller => tr!("Controller"),
            Section::Saves => tr!("Saves"),
            Section::Sandbox => tr!("Sandbox"),
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Section::General => Icon::Settings,
            Section::Start => Icon::PlayArrow,
            Section::Compatibility => Icon::WineBar,
            Section::Graphics => Icon::Image,
            Section::Performance => Icon::BarChart,
            Section::Controller => Icon::SportsEsports,
            Section::Saves => Icon::Save,
            Section::Sandbox => Icon::Lock,
        }
    }
}

/// How a game runs, which decides the tabs it gets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RunKind {
    Wine,
    Native,
    Steam,
    SteamDirect,
    /// A store client starts it in the client's prefix, with the client's
    /// Wine (Linux): the game sets only how its client starts
    /// (`heronite_launch::client_game`).
    Client,
    None,
}

impl RunKind {
    /// Whether ReShade can go into the game (`Some`), and whether Wine or
    /// Proton runs it (`true`: the game needs `WINEDLLOVERRIDES`). A Steam
    /// game on Linux may be its Linux build: the files say, once read
    /// (`heronite_launch::reshade::steam`); under Proton the override goes in
    /// its launch options. Emulated games have none: ReShade goes next to a
    /// program, and the emulator's is every game's it runs.
    pub fn reshade(self) -> Option<bool> {
        match self {
            RunKind::Wine => Some(true),
            RunKind::Steam => Some(cfg!(not(windows))),
            RunKind::SteamDirect | RunKind::Native if cfg!(windows) => Some(false),
            _ => None,
        }
    }
}

/// What the settings need to know about one game.
#[derive(Clone, Debug)]
pub struct GameFacts {
    pub app_name: String,
    pub title: String,
    pub runner: String,
    pub run_kind: RunKind,
    pub cloud_saves: bool,
    /// Steam's app id of a [`RunKind::Steam`] game, or of a
    /// [`RunKind::SteamDirect`] one whose launch options show ([`steam_line`]).
    pub steam_app_id: Option<String>,
    /// The Steam id ProtonDB knows the game by (its own or the metadata's).
    pub protondb_id: Option<String>,
    /// The game itself, to show how it starts.
    pub game: Option<Game>,
    /// The store client of a [`RunKind::Client`] game.
    pub client: Option<heronite_data::clients::Client>,
}

/// How Heronite starts an installed game by itself, not through Steam or a
/// store client. Reads the first bytes of the program of a sideloaded game.
pub fn own_run_kind(game: &Game) -> RunKind {
    if game.installed && game.is_xbox_pc() {
        return RunKind::Wine;
    }
    let g = &game.game;
    let platform = g.install.platform.clone().unwrap_or_default().to_ascii_lowercase();
    let launch_kind = game.launch_kind.as_deref().unwrap_or("");
    if !game.installed
        || matches!(
            launch_kind,
            "emulator"
                | "steam-uri"
                | heronite_data::launchers::LAUNCH_KIND
                | heronite_data::clients::LAUNCH_KIND
                | heronite_data::xbox::LAUNCH_KIND
                | heronite_data::software::LAUNCH_KIND
        )
        || platform == "browser"
        || g.rest.get("browserUrl").is_some_and(|v| !v.is_null() && v != "")
    {
        RunKind::None
    } else if g.runner == "sideload" || g.runner == "zoom" {
        let exe = g.install.executable.clone().unwrap_or_default();
        // On Windows a Windows program is the native one, and a Linux
        // one does not run at all.
        match effective_platform(g, game.meta.as_deref(), &exe, &SystemProbe) {
            Platform::Linux if cfg!(windows) => RunKind::None,
            Platform::Windows if cfg!(windows) => RunKind::Native,
            Platform::Linux => RunKind::Native,
            Platform::Windows => RunKind::Wine,
        }
    } else if platform.contains("linux") || (platform.is_empty() && g.is_linux_native == Some(true)) {
        // The installed build decides: a GOG game with a Linux build may
        // be installed as its Windows build. Linux builds do not run on Windows.
        if cfg!(windows) {
            RunKind::None
        } else {
            RunKind::Native
        }
    } else if platform.contains("mac") || platform == "osx" {
        RunKind::None
    } else if cfg!(windows) {
        // A store's Windows build runs as it is on Windows.
        RunKind::Native
    } else {
        RunKind::Wine
    }
}

impl GameFacts {
    /// Reads what is needed from a Collection game. Touches the disk lightly
    /// (the first bytes of the executable of sideloaded games).
    pub fn of(game: &Game) -> Self {
        let g = &game.game;
        let launch_kind = game.launch_kind.as_deref().unwrap_or("");
        let steam_app_id = game.steam_launch_id.clone().filter(|_| game.installed && launch_kind == "steam-uri");
        // On Windows the client runs as it is: nothing of its start is Heronite's.
        let client = game.client().filter(|_| game.installed && run_mode(Os::Windows) == RunMode::Wine);
        let run_kind = if steam_app_id.is_some() {
            steam_run_kind(
                heronite_steam::PROTON,
                heronite_platform::supported(heronite_platform::Feature::SteamGameSettings),
                heronite_launch::steam_extras::supported(),
            )
        } else if client.is_some() {
            RunKind::Client
        } else {
            own_run_kind(game)
        };
        let cloud_saves = if game.runner == "gog" {
            // Two small files, no network: the tab list is built on the UI thread.
            run_kind != RunKind::None && heronite_gog::saves::supported(&heronite_data::DataPaths::detect(), &game.app_name)
        } else {
            g.rest.get("cloud_save_enabled").and_then(Value::as_bool).unwrap_or(false)
        };
        let protondb_id = [steam_app_id.as_deref(), game.steam_app_id.as_deref(), game.metadata_steam_id()]
            .into_iter()
            .flatten()
            .find(|s| !s.is_empty())
            .map(str::to_owned);
        // Only a game whose settings (or launch options) are Steam's reads them from Steam.
        let steam_app_id = steam_app_id.filter(|_| run_kind == RunKind::Steam || (run_kind == RunKind::SteamDirect && steam_line()));
        Self {
            app_name: game.app_name.clone(),
            title: game.title.clone(),
            runner: game.runner.clone(),
            run_kind,
            cloud_saves,
            protondb_id,
            steam_app_id,
            game: Some(game.clone()),
            client,
        }
    }

    pub fn is_gog(&self) -> bool {
        self.runner == "gog"
    }

    pub fn is_sideload(&self) -> bool {
        self.runner == "sideload" || self.runner == "zoom"
    }

    /// Tabs shown for this game, in Heroic's order (`GamesSettings`).
    pub fn sections(&self) -> Vec<Section> {
        let mut sections = sections_for(self.run_kind, &self.runner, self.cloud_saves);
        if self.game.as_ref().is_some_and(|g| g.is_xbox_pc()) {
            sections.retain(|s| *s != Section::Sandbox);
        }
        sections
    }

    /// The category the game settings open on (Heroic's `getStartingTab`).
    pub fn start_section(&self) -> Option<Section> {
        match self.run_kind {
            RunKind::Wine | RunKind::Steam => Some(Section::Compatibility),
            RunKind::Native if !wrappers() => Some(Section::Start),
            RunKind::SteamDirect | RunKind::Client => Some(Section::Start),
            RunKind::Native => Some(Section::Performance),
            RunKind::None => None,
        }
    }
}

/// Whether the launch extras exist here (`heronite_platform::Feature::LaunchExtras`):
/// scripts, programs alongside the game and presets.
pub fn extras() -> bool {
    heronite_platform::supported(heronite_platform::Feature::LaunchExtras)
}

fn steam_run_kind(proton: bool, settings: bool, extras: bool) -> RunKind {
    match (proton, settings) {
        (true, true) => RunKind::Steam,
        (false, true) => RunKind::SteamDirect,
        _ if extras => RunKind::SteamDirect,
        _ => RunKind::None,
    }
}

/// Whether a [`RunKind::SteamDirect`] game shows Steam's launch options
/// (`heronite_platform::Feature::SteamGameSettings` on Windows): the line
/// Steam adds to the game's command, edited as text. No compatibility tool:
/// Steam starts Windows games as they are.
pub fn steam_line() -> bool {
    !heronite_steam::PROTON && heronite_platform::supported(heronite_platform::Feature::SteamGameSettings)
}

/// Whether Linux's wrappers exist here (`heronite_platform::Feature::Wrappers`):
/// without them a native game has no overlays, limiters or gamescope.
pub fn wrappers() -> bool {
    heronite_platform::supported(heronite_platform::Feature::Wrappers)
}

/// Whether the graphics card row picks Windows' per-program GPU preference instead of
/// Linux's variables (`heronite_launch::gpu::preference`): Windows, where
/// Heronite starts the game's program itself.
pub fn windows_gpu() -> bool {
    cfg!(windows)
}

/// Whether a game gets cloud saves: an Epic or GOG game with cloud
/// saves whose Windows build runs through Wine, or as it is on Windows (the
/// stores resolve the save folders of this PC then).
pub fn saves_tab(run_kind: RunKind, runner: &str, cloud_saves: bool) -> bool {
    cloud_saves && matches!(runner, "legendary" | "gog") && (run_kind == RunKind::Wine || (run_kind == RunKind::Native && cfg!(windows)))
}

/// The panel's sections of a game, in order.
pub fn sections_for(run_kind: RunKind, runner: &str, cloud_saves_tab: bool) -> Vec<Section> {
    use Section::*;
    let mut out = match run_kind {
        RunKind::None => return Vec::new(),
        // Steam starts it: what is left is ReShade and what runs beside it.
        RunKind::SteamDirect => {
            let mut v = vec![Start];
            v.extend(run_kind.reshade().map(|_| Graphics));
            v.extend(heronite_launch::steam_extras::supported().then_some(Controller));
            return v;
        }
        // The prefix and its Wine are the client's (Stores → the client).
        RunKind::Client => return vec![Start, Graphics, Performance, Controller],
        RunKind::Steam | RunKind::Wine => vec![Start, Compatibility, Graphics, Performance, Controller],
        RunKind::Native => vec![Start, Graphics, Performance, Controller],
    };
    if saves_tab(run_kind, runner, cloud_saves_tab) {
        out.push(Saves);
    }
    // Steam starts its games itself: they cannot run in the sandbox.
    if heronite_launch::sandbox::supported() && run_kind != RunKind::Steam && !(run_kind == RunKind::Native && !wrappers()) {
        out.push(Sandbox);
    }
    out
}

/// Categories of the global "Game defaults" editor. Its one controller
/// setting is in Compatibility: Settings has a Controller page of its own.
pub fn default_sections() -> &'static [Section] {
    use Section::*;
    if heronite_launch::sandbox::supported() {
        &[Start, Compatibility, Graphics, Performance, Sandbox]
    } else {
        &[Start, Compatibility, Graphics, Performance]
    }
}

/// Wine name as Heroic lists it (`WineVersionListItem`).
pub fn display_wine_name(name: &str) -> String {
    for prefix in ["Proton-GE-Proton", "Proton-GE"] {
        if let Some(i) = name.find(prefix) {
            return format!("{}GE-Proton{}", &name[..i], &name[i + prefix.len()..]);
        }
    }
    name.to_string()
}

/// Heroic's `defaultWineVersion` (shown when nothing is configured).
pub fn default_wine() -> WineInstallation {
    WineInstallation { bin: "/usr/bin/wine".into(), name: "Wine Default".into(), kind: "wine".into(), ..Default::default() }
}

/// `wineVersion` of a settings map.
pub fn wine_of(settings: &serde_json::Map<String, Value>) -> WineInstallation {
    settings
        .get("wineVersion")
        .and_then(|v| serde_json::from_value::<WineInstallation>(v.clone()).ok())
        .filter(|w| !w.name.is_empty() || !w.bin.is_empty())
        .unwrap_or_else(default_wine)
}

/// The Wine list plus the configured version when it is not in it (Heroic
/// adds it when it is still valid), in the order of [`wine_group`].
pub fn wine_options(list: &[WineInstallation], current: &WineInstallation) -> Vec<WineInstallation> {
    let mut out = list.to_vec();
    if !out.iter().any(|w| w.name == current.name || (!w.bin.is_empty() && w.bin == current.bin)) {
        out.push(current.clone());
    }
    out.sort_by_key(wine_group_rank);
    out
}

fn wine_group_rank(w: &WineInstallation) -> u8 {
    match w.kind.as_str() {
        "proton" if w.bin.contains("/steamapps/common/") => 1,
        "proton" => 0,
        "wine" => 2,
        _ => 3,
    }
}

/// Heading of the menu group `w` is listed under: the Proton builds you
/// installed (GE-Proton...), Valve's, Wine builds, the rest.
pub fn wine_group(w: &WineInstallation) -> &'static str {
    match wine_group_rank(w) {
        0 => tr!("Your versions"),
        1 => "Valve",
        2 => "Wine",
        _ => tr!("Other"),
    }
}

pub fn wine_to_value(w: &WineInstallation) -> Value {
    serde_json::to_value(w).unwrap_or_else(|_| json!({}))
}

pub fn validate_env_key(key: &str) -> &'static str {
    let key = key.trim();
    if key.is_empty() {
        tr!("Variable names can't be empty")
    } else if key.contains('=') {
        tr!("Variable names can't contain the \"=\" sign")
    } else if key.contains(' ') {
        tr!("Variable names can't contain spaces")
    } else {
        ""
    }
}

/// The variables as text, one `NAME=value` per line (the bulk editor).
pub fn env_block(rows: &[(String, String)]) -> String {
    rows.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\n")
}

/// Reads variables pasted as text: one `NAME=value` per line, or several on
/// a line the way launch options are written (`A=1 B=2 %command%`, as
/// ProtonDB reports show them). `export` and blank or `#` lines are skipped;
/// a later line wins over an earlier one with the same name. `Err` names
/// the first line that is not an assignment.
pub fn parse_env_block(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut put = |k: String, v: String| match out.iter().position(|(n, _)| *n == k) {
        Some(i) => out[i].1 = v,
        None => out.push((k, v)),
    };
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        let line = line.strip_prefix("export ").map(str::trim).unwrap_or(line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Several assignments on one line (everything up to %command%).
        let words: Vec<String> = shlex::split(line).unwrap_or_default();
        let before_command: Vec<&String> = words.iter().take_while(|w| !w.contains("%command%")).collect();
        let several = words.len() > 1
            && !before_command.is_empty()
            && before_command.iter().all(|w| w.split_once('=').is_some_and(|(k, _)| validate_env_key(k).is_empty()));
        if several {
            for w in before_command {
                let (k, v) = w.split_once('=').expect("checked above");
                put(k.to_string(), v.to_string());
            }
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(tr!("Line {n}: \"{line}\" is not NAME=value", n = n + 1, line));
        };
        let k = k.trim();
        let err = validate_env_key(k);
        if !err.is_empty() {
            return Err(format!("{} {err}", tr!("Line {n}:", n = n + 1)));
        }
        put(k.to_string(), remove_quotes(v.trim()).to_string());
    }
    Ok(out)
}

fn remove_quotes(v: &str) -> &str {
    for q in ['"', '\''] {
        if v.len() >= 2 && v.starts_with(q) && v.ends_with(q) {
            return &v[1..v.len() - 1];
        }
    }
    v
}

pub fn launcher_args_error(args: &str) -> &'static str {
    if args.contains("%command") {
        tr!("The %command% syntax from Steam is not valid as game arguments.")
    } else if has_env_assignment(args) {
        tr!("Environment variables must be configured in the table below.")
    } else {
        ""
    }
}

fn has_env_assignment(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_uppercase() || b[i] == b'_' {
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_uppercase() || b[j] == b'_') {
                j += 1;
            }
            if j + 1 < b.len() && b[j] == b'=' && !b[j + 1].is_ascii_whitespace() {
                return true;
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    false
}

/// Digits only (gamescope sizes and limits).
pub fn digits_only(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

/// Value of the `env` / `wrapper` list entries as `(first, second)` pairs.
pub fn pairs(v: Option<&Value>, k1: &str, k2: &str) -> Vec<(String, String)> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|e| {
                    let s = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                    (s(k1), s(k2))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn pairs_to_value(items: &[(String, String)], k1: &str, k2: &str) -> Value {
    Value::Array(items.iter().map(|(a, b)| json!({ k1: a, k2: b })).collect())
}

/// Steam Runtime ids and names (`SteamRuntime`).
pub const STEAM_RUNTIMES: [(&str, &str); 4] = [
    ("umu-scout", "Steam Linux Runtime 1.0 (scout)"),
    ("umu-soldier", "Steam Linux Runtime 2.0 (soldier)"),
    ("umu-sniper", "Steam Linux Runtime 3.0 (sniper)"),
    ("umu-steamrt4", "Steam Linux Runtime 4.0"),
];

/// Whether the Wine version offers the DXVK toggles (`AutoDXVK`).
pub fn offers_dxvk(w: &WineInstallation) -> bool {
    w.kind == "wine" && !w.bin.contains("toolkit") && !w.name.ends_with("-DXMT")
}

/// `PreferSystemLibs`: only for custom (non-system, non-Proton) Wine.
pub fn offers_system_libs(w: &WineInstallation) -> bool {
    w.kind != "proton" && w.kind != "crossover" && !w.bin.starts_with("/usr")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wine(name: &str, bin: &str, kind: &str) -> WineInstallation {
        WineInstallation { name: name.into(), bin: bin.into(), kind: kind.into(), ..Default::default() }
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn only_an_installed_xbox_pc_copy_gets_wine_settings() {
        use heronite_xbox::pc;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let paths = heronite_data::DataPaths::at(dir.path());
        pc::add(&paths, pc::Product { id: "9NKX70BBCDRN".into(), name: "Test".into(), ..Default::default() }).unwrap();
        let lib = heronite_data::Library::load(&paths).unwrap();
        let mut game = lib.get("sideload_xbox_pc_9nkx70bbcdrn").unwrap().clone();
        assert_eq!(own_run_kind(&game), RunKind::None);
        Arc::make_mut(&mut game).installed = true;
        let facts = GameFacts::of(&game);
        assert_eq!(facts.start_section(), Some(Section::Compatibility));
        assert!(!facts.sections().contains(&Section::Sandbox));
        Arc::make_mut(&mut game).via_steam = true;
        assert_eq!(own_run_kind(&game), RunKind::None);
    }

    #[test]
    fn sections_follow_gamessettings() {
        use Section::*;
        let wine = [Start, Compatibility, Graphics, Performance, Controller];
        let sandbox: &[Section] = if heronite_launch::sandbox::supported() { &[Sandbox] } else { &[] };
        assert_eq!(default_sections().contains(&Sandbox), !sandbox.is_empty());
        assert_eq!(sections_for(RunKind::Wine, "legendary", true), [&wine[..], &[Saves], sandbox].concat());
        assert_eq!(sections_for(RunKind::Wine, "sideload", true), [&wine[..], sandbox].concat());
        assert_eq!(sections_for(RunKind::Steam, "sideload", true), wine);
        let native = [Start, Graphics, Performance, Controller];
        let sandbox: &[Section] = if wrappers() { sandbox } else { &[] };
        assert_eq!(sections_for(RunKind::Native, "sideload", false), [&native[..], sandbox].concat());
        assert!(sections_for(RunKind::None, "legendary", true).is_empty());
        let direct: &[Section] = if cfg!(windows) { &[Start, Graphics, Controller] } else { &[Start] };
        assert_eq!(sections_for(RunKind::SteamDirect, "sideload", true), direct);
        assert_eq!(sections_for(RunKind::Client, "sideload", true), native, "the prefix is the client's");
        assert_eq!(steam_run_kind(true, true, false), RunKind::Steam);
        assert_eq!(steam_run_kind(true, false, false), RunKind::None);
        assert_eq!(steam_run_kind(false, true, true), RunKind::SteamDirect);
        assert_eq!(steam_run_kind(false, false, false), RunKind::None);
    }

    #[test]
    fn dxvk_and_system_libs_rules() {
        assert!(offers_dxvk(&wine("W", "/w/wine", "wine")));
        assert!(!offers_dxvk(&wine("W", "/w/proton", "proton")));
        assert!(!offers_dxvk(&wine("W-DXMT", "/w/wine", "wine")));
        assert!(offers_system_libs(&wine("W", "/home/u/w/wine", "wine")));
        assert!(!offers_system_libs(&wine("W", "/usr/bin/wine", "wine")));
    }

    #[test]
    fn env_text_reads_lines_and_protondb_launch_options() {
        let pairs = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let text = "# from ProtonDB\nPROTON_USE_WINED3D=1\n\nexport DXVK_ASYNC=1\nWINEDLLOVERRIDES=\"winmm,version=n,b\"\nMY_PATH=/a b/c";
        assert_eq!(
            parse_env_block(text).unwrap(),
            pairs(&[("PROTON_USE_WINED3D", "1"), ("DXVK_ASYNC", "1"), ("WINEDLLOVERRIDES", "winmm,version=n,b"), ("MY_PATH", "/a b/c")])
        );
        assert_eq!(
            parse_env_block("PROTON_NO_ESYNC=1 PROTON_NO_FSYNC=1 %command% -dx11").unwrap(),
            pairs(&[("PROTON_NO_ESYNC", "1"), ("PROTON_NO_FSYNC", "1")])
        );
        assert_eq!(parse_env_block("A=1\nA=2").unwrap(), pairs(&[("A", "2")]), "the last one wins");
        assert!(parse_env_block("A=1\njust words").unwrap_err().contains("Line 2"));
        assert_eq!(env_block(&pairs(&[("A", "1"), ("B", "x y")])), "A=1\nB=x y");
        assert_eq!(validate_env_key(" "), "Variable names can't be empty");
        assert!(validate_env_key("A=B").contains("="));
        assert_eq!(validate_env_key("PROTON_LOG"), "");
        assert!(launcher_args_error("%command% -x").contains("%command%"));
        assert!(launcher_args_error("-a FOO=bar").contains("Environment"));
        assert_eq!(launcher_args_error("-windowed -w=800"), "");
    }
}
