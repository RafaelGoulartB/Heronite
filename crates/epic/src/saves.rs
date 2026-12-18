//! Cloud saves (`LegendaryGame.syncSaves` and `getDefaultLegendarySavePath`).

use anyhow::{bail, Result};
use heronite_data::json_store;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::env::setup_wine_env_vars;
use heronite_launch::host::{run_mode, Os, RunMode};
use heronite_launch::settings::load_game_settings;
use heronite_launch::{PlanContext, SystemProbe};
use serde_json::Value;

use crate::cmd::{Cancel, Legendary};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncMode {
    /// Upload and download as needed (`legendary sync-saves`).
    Both,
    ForceDownload,
    ForceUpload,
}

impl SyncMode {
    fn flag(self) -> Option<&'static str> {
        match self {
            SyncMode::Both => None,
            SyncMode::ForceDownload => Some("--force-download"),
            SyncMode::ForceUpload => Some("--force-upload"),
        }
    }
}

/// `sync-saves` arguments (Heroic's order: the mode flag, the path, `-y`).
pub fn sync_args(app_name: &str, saves_path: &str, flag: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = vec!["sync-saves".into(), app_name.into()];
    if let Some(f) = flag.filter(|f| !f.is_empty()) {
        args.push(f.into());
    }
    args.extend(["--save-path".into(), saves_path.into(), "-y".into()]);
    args
}

/// Runs `legendary sync-saves` for `app_name` with `saves_path`; returns
/// legendary's output.
pub fn sync(data_paths: &DataPaths, app_name: &str, saves_path: &str, mode: SyncMode) -> Result<String> {
    sync_flag(data_paths, app_name, saves_path, mode.flag())
}

pub fn sync_flag(data_paths: &DataPaths, app_name: &str, saves_path: &str, flag: Option<&str>) -> Result<String> {
    if saves_path.trim().is_empty() {
        bail!(tr!("No path provided."));
    }
    let legendary = Legendary::locate(data_paths)?;
    sync_with(&legendary, app_name, saves_path, flag)
}

pub(crate) fn sync_with(legendary: &Legendary, app_name: &str, saves_path: &str, flag: Option<&str>) -> Result<String> {
    let args = sync_args(app_name, saves_path, flag);
    let mut output = String::new();
    let out = legendary.run_streaming(&args, &[], &Cancel::new(), |line| {
        output.push_str(line);
        output.push('\n');
    })?;
    let why = out.error_lines();
    if !out.success() || !why.is_empty() {
        log::error!("Failed to sync saves for {app_name}: {why}");
        if why.is_empty() {
            bail!(tr!("legendary exited with {code}", code = format!("{:?}", out.code)));
        }
        bail!(why);
    }
    Ok(output)
}

fn installed_save_path(data_paths: &DataPaths, app_name: &str) -> Option<String> {
    let doc = json_store::read_value(&data_paths.legendary_config_dir().join("installed.json")).ok()?;
    doc.get(app_name)?.get("save_path")?.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

/// Default save location legendary computes for the game in its Wine prefix (Heroic's "Cloud saves" tab auto-detection), if any.
pub fn detect_path(data_paths: &DataPaths, app_name: &str) -> Result<Option<String>> {
    if let Some(path) = installed_save_path(data_paths, app_name) {
        return Ok(Some(path));
    }
    let legendary = Legendary::locate(data_paths)?;
    detect_path_with(data_paths, &legendary, app_name)
}

pub(crate) fn detect_path_with(data_paths: &DataPaths, legendary: &Legendary, app_name: &str) -> Result<Option<String>> {
    // Windows builds run as they are here (Windows): legendary resolves the
    // save folder of this PC itself (`%APPDATA%`, the Documents folder...),
    // with no Wine prefix to map it into.
    if run_mode(Os::Windows) == RunMode::Native {
        let out = legendary.run(&["sync-saves", app_name, "--skip-upload", "--skip-download", "--accept-path"], &[])?;
        if !out.success() {
            log::warn!("Unable to compute the default save path for {app_name}: {}", out.error_lines());
        }
        return Ok(installed_save_path(data_paths, app_name));
    }
    let ctx = PlanContext::load(data_paths);
    let probe = SystemProbe;
    let settings = load_game_settings(data_paths, app_name, &ctx.global, &probe);
    let prefix = settings.wine_prefix.clone();
    if !prefix.is_empty()
        && !std::path::Path::new(&prefix).join("user.reg").exists()
        && !std::path::Path::new(&prefix).join("pfx/user.reg").exists()
    {
        bail!(tr!("The Wine prefix of this game does not exist yet; launch the game once or set the save folder by hand"));
    }
    let env: Vec<(String, String)> = setup_wine_env_vars(&settings, "0", &ctx.runtime_dir(), &probe).into_iter().collect();
    let out = legendary.run(&["sync-saves", app_name, "--skip-upload", "--skip-download", "--accept-path"], &env)?;
    if !out.success() {
        log::warn!("Unable to compute the default save path for {app_name}: {}", out.error_lines());
    }
    Ok(installed_save_path(data_paths, app_name))
}

/// Whether the game supports cloud saves (the library's `cloud_save_enabled`).
pub fn supported(data_paths: &DataPaths, app_name: &str) -> bool {
    let lib = json_store::read_value(&data_paths.legendary_library()).unwrap_or(Value::Null);
    lib.get("library")
        .and_then(Value::as_array)
        .and_then(|l| l.iter().find(|g| g.get("app_name").and_then(Value::as_str) == Some(app_name)))
        .and_then(|g| g.get("cloud_save_enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::cmd::testing::fake;
    use serde_json::json;

    #[test]
    fn detection_runs_legendary_in_the_games_prefix_and_reads_the_result() {
        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path().join("h"));
        std::fs::create_dir_all(data_paths.legendary_config_dir()).unwrap();
        let prefix = dir.path().join("pfx");
        std::fs::create_dir_all(&prefix).unwrap();
        std::fs::write(prefix.join("user.reg"), "").unwrap();
        heronite_data::game_config::set_game_setting(&data_paths, "A", "/home/x", "winePrefix", json!(prefix.to_str().unwrap())).unwrap();
        heronite_data::game_config::set_game_setting(
            &data_paths,
            "A",
            "/home/x",
            "wineVersion",
            json!({"bin": "/w/bin/wine", "name": "Wine", "type": "wine"}),
        )
        .unwrap();
        let inst = data_paths.legendary_config_dir().join("installed.json");
        let body = format!(
            "echo '{{\"A\": {{\"save_path\": \"/pfx/saves\"}}}}' > \"{}\"; echo WINEPREFIX=$WINEPREFIX >> \"{}\"",
            inst.display(),
            dir.path().join("calls.log").display()
        );
        let lg = fake(dir.path(), &body);
        let found = detect_path_with(&data_paths, &lg, "A").unwrap();
        assert_eq!(found.as_deref(), Some("/pfx/saves"));
        let log = std::fs::read_to_string(dir.path().join("calls.log")).unwrap();
        assert!(log.contains("sync-saves A --skip-upload --skip-download --accept-path"), "{log}");
        assert!(log.contains(&format!("WINEPREFIX={}", prefix.display())), "{log}");
    }
}
