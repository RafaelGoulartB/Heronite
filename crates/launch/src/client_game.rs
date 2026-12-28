//! What a game of a store client (`heronite_data::clients`) sets for itself.
//!
//! The client starts the game, in the client's prefix and with the client's Wine, and the game
//! gets the environment the client was started with. So a game can only change how the client is
//! started for it: variables, wrappers, the tools of Performance and Graphics. A client that
//! already runs with other settings is closed and started again (see `runtime::client`).

use anyhow::Result;
use heronite_data::clients::Client;
use heronite_data::game_config::{self, Settings};
use heronite_data::DataPaths;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{fps_limit, gpu, lsfg, mako};

/// In a game's section: the keys of its client's start the game sets itself. Its file may hold a
/// copy of every default from an older version, so a value there says nothing by itself.
pub const KEY: &str = "heroniteOwnSettings";

/// In the environment of a client started with a game's own settings: which ones ([`mark`]).
pub const MARK_VAR: &str = "HERONITE_CLIENT_SETTINGS";

/// What Heronite runs around the game, whoever starts it: always the game's own.
pub const AROUND: [&str; 5] =
    ["beforeLaunchScriptPath", "afterLaunchScriptPath", crate::companions::KEY, crate::antimicrox::KEY, crate::keep_awake::KEY];

const START: [&str; 19] = [
    "enviromentOptions",
    "wrapperOptions",
    "verboseLogs",
    "showFps",
    "showMangohud",
    fps_limit::KEY_MANGOHUD_HIDDEN,
    fps_limit::KEY_LIMIT,
    fps_limit::KEY_METHOD,
    fps_limit::KEY_SMOOTH,
    fps_limit::KEY_NO_FOCUS,
    fps_limit::LEGACY_DXVK.0,
    fps_limit::LEGACY_DXVK.1,
    fps_limit::LEGACY_MANGOHUD,
    "enableFSR",
    "maxSharpness",
    "gamescope",
    "useGameMode",
    crate::env::KEY_PREFER_SDL,
    gpu::KEY_PRIME,
];

/// Whether `key` is part of how the client is started, which a game may set for itself. The prefix,
/// the Wine build and what is installed in the prefix are the client's alone.
pub fn of_start(key: &str) -> bool {
    START.contains(&key) || lsfg::INHERITED_KEYS.contains(&key) || mako::INHERITED_KEYS.contains(&key) || gpu::INHERITED_KEYS.contains(&key)
}

/// A setting as a launch reads it: off, empty and missing are the same.
fn meaning(v: Option<&Value>) -> Option<Value> {
    match v? {
        Value::Null | Value::Bool(false) => None,
        Value::String(s) if s.trim().is_empty() => None,
        Value::String(s) => Some(Value::String(s.trim().to_string())),
        Value::Number(n) if n.as_f64() == Some(0.0) => None,
        Value::Number(n) => Some(Value::String(n.to_string())),
        Value::Array(a) if a.is_empty() => None,
        Value::Object(o) if o.is_empty() => None,
        v => Some(v.clone()),
    }
}

fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    meaning(a) == meaning(b)
}

fn listed(section: &Settings) -> Vec<&str> {
    section.get(KEY).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default()
}

/// The game's own values of its client's start: the keys `section` (the game's) lists, where they
/// differ from the client's settings.
pub fn own(section: &Settings, client: &Settings) -> Settings {
    listed(section)
        .into_iter()
        .filter(|k| of_start(k))
        .filter_map(|k| section.get(k).filter(|v| !same(Some(v), client.get(k))).map(|v| (k.to_string(), v.clone())))
        .collect()
}

/// [`own`] of the settings a panel shows (`settings`), against what the game would have without
/// its own (`inherited`).
pub fn own_of(settings: &Settings, inherited: &Settings) -> Settings {
    settings.iter().filter(|(k, v)| of_start(k) && !same(Some(v), inherited.get(*k))).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// Names a game's own settings, for [`MARK_VAR`]: the same settings give the same mark, in any
/// order. `None` without any: the client's alone.
pub fn mark(own: &Settings) -> Option<String> {
    if own.is_empty() {
        return None;
    }
    let mut pairs: Vec<(&String, &Value)> = own.iter().collect();
    pairs.sort_by_key(|(k, _)| *k);
    let digest = Sha256::digest(serde_json::to_vec(&pairs).unwrap_or_default());
    Some(digest.iter().take(8).map(|b| format!("{b:02x}")).collect())
}

/// What the settings panel of a client's game shows.
pub struct Shown {
    pub settings: Settings,
    /// The same without the game's own values: the client's settings, and the defaults for
    /// [`AROUND`].
    pub inherited: Settings,
}

fn put(into: &mut Settings, key: &str, value: Option<&Value>) {
    match value {
        Some(v) => into.insert(key.to_string(), v.clone()),
        None => into.remove(key),
    };
}

/// The settings of the game `app_name` of `client`: the client's, with the game's own over them.
pub fn load(paths: &DataPaths, client: Client, app_name: &str, home: &str) -> Shown {
    let of_client = game_config::load_game(paths, client.config_app(), home);
    let of_game = game_config::load_game(paths, app_name, home);
    let defaults = game_config::default_game_settings(&game_config::load_global(paths, home), false, home);
    let mut inherited = of_client.clone();
    let mut settings = of_client.clone();
    for key in AROUND {
        put(&mut inherited, key, defaults.get(key));
        put(&mut settings, key, of_game.get(key));
    }
    settings.extend(own(&game_config::game_overrides(paths, app_name), &of_client));
    Shown { settings, inherited }
}

/// Saves `changes` in the game's own file. A key of the client's start is the game's own while its
/// value differs from the client's; set back to the client's value, it follows the client again.
pub fn save(paths: &DataPaths, client: Client, app_name: &str, home: &str, changes: &[(String, Value)]) -> Result<()> {
    let of_client = game_config::load_game(paths, client.config_app(), home);
    let mut list: Vec<String> = listed(&game_config::game_overrides(paths, app_name)).into_iter().map(str::to_owned).collect();
    // Both switches of a selector must stay listed when the client later
    // changes just the switch that happened to match at save time.
    let differs = |k: &str, v: &Value| !v.is_null() && !same(Some(v), of_client.get(k));
    let selectors = [[lsfg::KEY_ENABLED, mako::KEY_ENABLED], [gpu::KEY_DEVICE, gpu::KEY_PRIME]];
    for (key, value) in changes.iter().filter(|(k, _)| of_start(k)) {
        list.retain(|k| k != key);
        let paired = selectors
            .iter()
            .any(|pair| pair.contains(&key.as_str()) && changes.iter().any(|(k, v)| pair.contains(&k.as_str()) && differs(k, v)));
        if differs(key, value) || (paired && !value.is_null()) {
            list.push(key.clone());
        }
    }
    let mut all = changes.to_vec();
    all.push((KEY.to_string(), Value::from(list)));
    game_config::set_game_settings(paths, app_name, home, &all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(v: Value) -> Settings {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn only_listed_keys_of_the_start_that_differ_are_the_games_own() {
        let client = map(json!({"showMangohud": true, "enviromentOptions": [{"key": "A", "value": "1"}], "winePrefix": "/pfx/ea"}));
        // Old files hold a copy of every default: only the listed keys count.
        let section = map(json!({
            "showMangohud": false, "enviromentOptions": [], "useGameMode": true, "winePrefix": "/other", "showFps": false,
            KEY: ["useGameMode", "winePrefix", "showFps", "showMangohud"],
        }));
        let own = own(&section, &client);
        assert_eq!(own, map(json!({"useGameMode": true, "showMangohud": false})), "not the prefix, nor a value like the client's");
        assert_eq!(super::own(&map(json!({"useGameMode": true})), &client), Settings::new(), "not listed");
    }

    #[test]
    fn the_mark_names_the_settings_whatever_their_order() {
        let a = map(json!({"useGameMode": true, "showFps": true}));
        let b = map(json!({"showFps": true, "useGameMode": true}));
        assert_eq!(mark(&a), mark(&b));
        assert_ne!(mark(&a), mark(&map(json!({"useGameMode": true}))));
        assert_eq!(mark(&Settings::new()), None);
        assert_eq!(mark(&a).unwrap().len(), 16);
    }

    #[test]
    fn a_client_cannot_switch_the_games_frame_generator() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let game = "ea_sims4";
        let choice = crate::frame_gen::Method::Lsfg.select().map(|(key, value)| (key.to_owned(), value));
        save(&paths, Client::Ea, game, "/h", &choice).unwrap();
        game_config::set_game_setting(&paths, Client::Ea.config_app(), "/h", mako::KEY_ENABLED, json!(true)).unwrap();
        assert_eq!(crate::frame_gen::Method::of(&load(&paths, Client::Ea, game, "/h").settings), crate::frame_gen::Method::Lsfg);
    }

    #[test]
    fn a_game_shows_its_clients_settings_and_keeps_only_what_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let home = "/home/u";
        let ea = Client::Ea.config_app();
        let env = json!([{"key": "DXVK_HUD", "value": "fps"}]);
        game_config::set_game_settings(&paths, ea, home, &[("showMangohud".into(), json!(true)), ("winePrefix".into(), json!("/pfx/ea"))])
            .unwrap();

        let shown = load(&paths, Client::Ea, "ea_sims4", home);
        assert_eq!(shown.settings, shown.inherited, "nothing of its own yet");
        assert_eq!(shown.settings["showMangohud"], json!(true));
        assert_eq!(shown.settings["winePrefix"], json!("/pfx/ea"));

        let changes = [
            ("enviromentOptions".to_string(), env.clone()),
            ("showMangohud".to_string(), json!(false)),
            ("beforeLaunchScriptPath".to_string(), json!("/s/before.sh")),
        ];
        save(&paths, Client::Ea, "ea_sims4", home, &changes).unwrap();
        let shown = load(&paths, Client::Ea, "ea_sims4", home);
        assert_eq!(shown.settings["enviromentOptions"], env);
        assert_eq!(shown.settings["showMangohud"], json!(false));
        assert_eq!(shown.settings["beforeLaunchScriptPath"], json!("/s/before.sh"));
        assert_eq!(shown.settings["winePrefix"], json!("/pfx/ea"), "the prefix stays the client's");
        assert_eq!(own_of(&shown.settings, &shown.inherited), map(json!({"enviromentOptions": env, "showMangohud": false})));
        let section = game_config::game_overrides(&paths, "ea_sims4");
        assert_eq!(section[KEY], json!(["enviromentOptions", "showMangohud"]), "a script is the game's without being listed");

        // Back to the client's value: the game follows the client again.
        save(&paths, Client::Ea, "ea_sims4", home, &[("showMangohud".to_string(), json!(true))]).unwrap();
        game_config::set_game_setting(&paths, ea, home, "showMangohud", json!(false)).unwrap();
        let shown = load(&paths, Client::Ea, "ea_sims4", home);
        assert_eq!(shown.settings["showMangohud"], json!(false));
        assert_eq!(own_of(&shown.settings, &shown.inherited), map(json!({"enviromentOptions": env})));
    }
}
