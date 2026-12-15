use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

use crate::steam::{self, install_art, remove_art, user_folders, wrapper_file_name, ArtFiles, GridIds, ShortcutSpec};
use crate::steam_client::{Artwork, ClientShortcut, NewShortcut, SteamClient};
use crate::GameId;

fn matches(s: &ClientShortcut, game: &GameId) -> bool {
    steam::matches_shortcut(&s.exe, "", &s.launch_options, game)
}

fn config_dirs(steam: &Path) -> Vec<PathBuf> {
    let userdata = steam.join("userdata");
    match user_folders(&userdata) {
        Ok(folders) => folders.iter().map(|f| userdata.join(f).join("config")).filter(|d| d.is_dir()).collect(),
        Err(e) => {
            log::warn!("{e}");
            Vec::new()
        }
    }
}

fn art_for_all_users(steam: &Path, ids: &GridIds, art: &ArtFiles, title: &str) -> Option<PathBuf> {
    let mut last = None;
    for config in config_dirs(steam) {
        for e in install_art(&config, ids, art) {
            log::warn!("steam artwork for {title}: {e}");
        }
        last = Some(config.join("grid"));
    }
    last
}

fn grid_files(grid: &Path, ids: &GridIds) -> Vec<(PathBuf, Artwork)> {
    [
        (format!("{}p", ids.other), Artwork::Grid),
        (format!("{}_hero", ids.other), Artwork::Hero),
        (format!("{}_logo", ids.other), Artwork::Logo),
        (ids.other.clone(), Artwork::WideGrid),
    ]
    .into_iter()
    .filter_map(|(stem, kind)| ["jpg", "png"].iter().map(|ext| grid.join(format!("{stem}.{ext}"))).find(|p| p.exists()).map(|p| (p, kind)))
    .collect()
}

/// Adds `game` through the running client and sets its artwork. `Ok(true)`
/// when Steam already had it (the artwork is still refreshed, like Heroic).
pub fn add_with_client(client: &SteamClient, steam: &Path, game: &GameId, spec: &ShortcutSpec, art: &ArtFiles) -> Result<bool> {
    let existing = client.shortcuts()?.into_iter().find(|s| matches(s, game)).map(|s| s.appid);
    let appid = match existing {
        Some(id) => id,
        None => client.add_shortcut(&NewShortcut {
            name: &game.title,
            exe: &spec.exe,
            start_dir: &spec.start_dir,
            launch_options: &spec.launch_options,
            icon: spec.icon.as_deref(),
        })?,
    };
    let ids = GridIds::from_appid(appid);
    if let Some(grid) = art_for_all_users(steam, &ids, art, &game.title) {
        for (file, kind) in grid_files(&grid, &ids) {
            if let Err(e) = client.set_artwork_file(appid, &file, kind) {
                log::warn!("Failed to set Steam artwork from {} with: {e:#}", file.display());
            }
        }
    }
    Ok(existing.is_some())
}

/// Removes `game` through the running client, with its artwork and our
/// wrapper in `wrapper_dir`. `Ok(false)` when Steam did not have it.
pub fn remove_with_client(client: &SteamClient, steam: &Path, game: &GameId, wrapper_dir: &Path) -> Result<bool> {
    let Some(existing) = client.shortcuts()?.into_iter().find(|s| matches(s, game)) else { return Ok(false) };
    client.remove_shortcut(existing.appid)?;
    remove_wrapper(wrapper_dir, game);
    // The id Steam gave it and the one a file-made entry would have.
    let ids = [GridIds::from_appid(existing.appid), GridIds::generate(&existing.exe, &existing.app_name)];
    for config in config_dirs(steam) {
        for id in &ids {
            for e in remove_art(&config, id) {
                log::warn!("steam artwork for {}: {e}", game.title);
            }
        }
    }
    Ok(true)
}

/// `isAddedToSteam` through the running client.
pub fn is_added_with_client(client: &SteamClient, game: &GameId) -> Result<bool> {
    Ok(client.shortcuts()?.iter().any(|s| matches(s, game)))
}

/// How to reach the `steam://` handler of the running client.
#[derive(Debug, Clone)]
pub struct UrlHandler {
    /// The `steam` command; it hands the URL to the running client and exits.
    pub steam_bin: PathBuf,
    /// Where the `.desktop` wrappers live (must outlive the shortcut).
    pub wrapper_dir: PathBuf,
    /// Steam's handler only accepts local paths while this file exists.
    pub sentinel: PathBuf,
    pub poll_attempts: u32,
    pub poll_interval: Duration,
}

impl UrlHandler {
    pub fn new(steam_bin: impl Into<PathBuf>, wrapper_dir: impl Into<PathBuf>) -> Self {
        Self {
            steam_bin: steam_bin.into(),
            wrapper_dir: wrapper_dir.into(),
            sentinel: std::env::temp_dir().join("addnonsteamgamefile"),
            poll_attempts: 20,
            poll_interval: Duration::from_millis(500),
        }
    }
}

const HANDLER_TIMEOUT: Duration = Duration::from_secs(15);

fn escape_desktop_value(v: &str) -> String {
    v.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "\\r").replace('\t', "\\t")
}

/// `encodeURIComponent`.
pub fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn wrapper_content(game: &GameId, spec: &ShortcutSpec) -> String {
    let icon = spec.icon.as_deref().map(|i| format!("Icon={}\n", escape_desktop_value(i))).unwrap_or_default();
    format!(
        "[Desktop Entry]\nType=Application\nName={}\nExec={} {}\nPath={}\n{icon}Terminal=false\nNoDisplay=true\n",
        escape_desktop_value(&game.title),
        spec.exe,
        spec.launch_options,
        escape_desktop_value(&spec.start_dir.replace('"', "")),
    )
}

fn remove_wrapper(wrapper_dir: &Path, game: &GameId) {
    let file = wrapper_dir.join(wrapper_file_name(game));
    if file.exists() {
        if let Err(e) = fs::remove_file(&file) {
            log::warn!("Failed to remove {} with: {e}", file.display());
        }
    }
}

fn hand_to_steam(bin: &Path, url: &str) -> Result<()> {
    let mut child = Command::new(bin)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("running {}", bin.display()))?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                bail!("{} exited with {status}", bin.display());
            }
            return Ok(());
        }
        if started.elapsed() > HANDLER_TIMEOUT {
            bail!("{} did not finish in {} s", bin.display(), HANDLER_TIMEOUT.as_secs());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Adds `game` through `steam://addnonsteamgame/<wrapper>`, then waits for
/// Steam to flush the entry to learn its id and place the artwork. `Ok(None)`
/// when the entry did not show up in time (the shortcut still exists, without
/// artwork).
pub fn add_with_url_handler(h: &UrlHandler, steam: &Path, game: &GameId, spec: &ShortcutSpec, art: &ArtFiles) -> Result<Option<u32>> {
    fs::create_dir_all(&h.wrapper_dir).with_context(|| format!("creating {}", h.wrapper_dir.display()))?;
    let wrapper = h.wrapper_dir.join(wrapper_file_name(game));
    fs::write(&wrapper, wrapper_content(game, spec)).with_context(|| format!("writing {}", wrapper.display()))?;
    fs::write(&h.sentinel, "").with_context(|| format!("writing {}", h.sentinel.display()))?;
    let url = format!("steam://addnonsteamgame/{}", encode_uri_component(&wrapper.to_string_lossy()));
    hand_to_steam(&h.steam_bin, &url)?;
    log::info!("Added {} to Steam via the addnonsteamgame url handler.", game.title);

    for attempt in 0..h.poll_attempts {
        if let Some(appid) = steam::find_appid(steam, game) {
            art_for_all_users(steam, &GridIds::from_appid(appid), art, &game.title);
            return Ok(Some(appid));
        }
        if attempt + 1 < h.poll_attempts {
            std::thread::sleep(h.poll_interval);
        }
    }
    log::warn!("Could not find the Steam shortcut of {} to set its artwork.", game.title);
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steam_client::testing::start;
    #[cfg(unix)]
    use serde_json::json;

    fn game() -> GameId {
        GameId { runner: "legendary".into(), app_name: "Quail".into(), title: "Cool Game".into() }
    }

    fn spec() -> ShortcutSpec {
        ShortcutSpec {
            exe: "\"/opt/heronite-rs/heronite-rs\"".into(),
            start_dir: "\"/opt/heronite-rs\"".into(),
            launch_options: "--no-gui \"heronite://launch?appName=Quail&runner=legendary\"".into(),
            icon: Some("/icons/Quail.png".into()),
            last_play_time: Some(1),
        }
    }

    fn steam_dir(root: &Path) -> PathBuf {
        let steam = root.join("Steam");
        fs::create_dir_all(steam.join("userdata/1234/config")).unwrap();
        fs::create_dir_all(steam.join("userdata/5678/config")).unwrap();
        steam
    }

    fn art(root: &Path) -> ArtFiles {
        let cover = root.join("cover.jpg");
        fs::write(&cover, b"\xff\xd8cover").unwrap();
        ArtFiles { cover: Some(cover), ..Default::default() }
    }

    #[test]
    fn client_add_sets_artwork_for_every_user() {
        let dir = tempfile::tempdir().unwrap();
        let steam = steam_dir(dir.path());
        let fake = start(Box::new(|expr| {
            if expr.contains("allApps") {
                json!([])
            } else if expr.contains("AddShortcut") {
                json!(3_000_000_001u64)
            } else {
                json!(true)
            }
        }));
        let client = SteamClient::new(&fake.addr);
        let already = add_with_client(&client, &steam, &game(), &spec(), &art(dir.path())).unwrap();
        assert!(!already);
        for user in ["1234", "5678"] {
            let grid = steam.join(format!("userdata/{user}/config/grid"));
            assert_eq!(fs::read(grid.join("3000000001p.jpg")).unwrap(), b"\xff\xd8cover");
            assert!(grid.join("3000000001_logo.jpg").exists());
        }
        let seen = fake.expressions.lock().unwrap().clone();
        assert!(seen[1].contains("AddShortcut(\"Cool Game\""));
        assert!(seen.iter().any(|e| e.contains("SetCustomArtworkForApp(3000000001,") && e.ends_with("\"jpg\", 0); return true })()")));
        assert!(seen.iter().any(|e| e.contains("\"png\", 2)")));
    }
}
