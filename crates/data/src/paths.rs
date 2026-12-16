//! Locations of this app's data.
//!
//! The data folder keeps the layout and the JSON formats of Heroic's config
//! folder (this app grew out of a Heroic fork), but it is this app's own:
//! nothing here is shared with Heroic or Heronite. `migrate` copies an
//! existing Heroic folder in once.

use std::path::{Path, PathBuf};

/// Folder name of this app under the XDG base directories.
pub const APP_DIR: &str = "heronite";
/// Folder name of this app in the user's own folders (Pictures).
pub const APP_TITLE: &str = "Heronite";

/// File-name-safe, at most 48 characters.
fn file_name_safe(s: &str) -> String {
    let out: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).take(48).collect();
    if out.is_empty() || out.chars().all(|c| c == '.') {
        "_".into()
    } else {
        out
    }
}

/// FNV-1a: stable across builds (folder names must not change).
fn fnv32(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

#[derive(Debug, Clone)]
pub struct DataPaths {
    /// `~/.local/share/heronite` on Linux, `%APPDATA%\heronite\data` on Windows.
    pub root: PathBuf,
}

impl DataPaths {
    /// The data folder. `HERONITE_DATA_DIR` overrides it (used by tests and
    /// for pointing at a copy of real data).
    pub fn detect() -> Self {
        if let Some(dir) = std::env::var_os("HERONITE_DATA_DIR") {
            return Self { root: PathBuf::from(dir) };
        }
        Self { root: Self::default_root().unwrap_or_else(|| PathBuf::from(APP_DIR)) }
    }

    /// `$XDG_DATA_HOME/heronite` (`%APPDATA%\heronite\data` on Windows).
    pub fn default_root() -> Option<PathBuf> {
        heronite_platform::dirs::data(APP_DIR)
    }

    /// Whether this is the real data folder (not a fixture or a copy).
    pub fn is_default(&self) -> bool {
        Self::default_root().as_deref() == Some(self.root.as_path())
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn j(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    // Overlay (Collection) sidecar stores.
    pub fn local_library(&self) -> PathBuf {
        self.j("local_library")
    }
    /// Copies of the files a save restore replaced (Ludusavi restore undo).
    pub fn save_restore_undo(&self) -> PathBuf {
        self.j("save-restore-undo")
    }
    pub fn local_meta(&self) -> PathBuf {
        self.j("local_library/library.json")
    }
    /// Which other launchers' games are imported (`launchers::ImportPrefs`).
    pub fn launcher_imports(&self) -> PathBuf {
        self.j("local_library/launcher-imports.json")
    }
    /// External origins of imported store installs (`install_origins`).
    pub fn install_origins(&self) -> PathBuf {
        self.j("local_library/install-origins.json")
    }
    /// Last seen mount points of installed games (`install_health::MountCache`).
    pub fn install_mounts(&self) -> PathBuf {
        self.j("local_library/install-mounts.json")
    }
    /// The store clients' games synced into the Collection (`clients::ClientPrefs`).
    pub fn clients(&self) -> PathBuf {
        self.j("local_library/clients.json")
    }
    /// The Xbox app's games synced into the Collection (`xbox::XboxPrefs`).
    pub fn xbox(&self) -> PathBuf {
        self.j("local_library/xbox.json")
    }
    /// Games of a store or launcher taken out of the Collection (`removed_games`).
    pub fn removed_games(&self) -> PathBuf {
        self.j("local_library/removed-games.json")
    }
    pub fn sessions(&self) -> PathBuf {
        self.j("local_library/sessions.json")
    }
    pub fn statuses(&self) -> PathBuf {
        self.j("local_library/statuses.json")
    }
    pub fn collection_settings(&self) -> PathBuf {
        self.j("local_library/settings.json")
    }
    pub fn metadata(&self) -> PathBuf {
        self.j("local_library/metadata.json")
    }
    /// Renamed, merged and removed names of the library fields (`field_names`).
    pub fn field_names(&self) -> PathBuf {
        self.j("local_library/names.json")
    }
    pub fn art(&self) -> PathBuf {
        self.j("local_library/art.json")
    }
    pub fn art_dir(&self) -> PathBuf {
        self.j("local_library/art")
    }
    pub fn heroes_dir(&self) -> PathBuf {
        self.j("local_library/heroes")
    }
    pub fn metadata_art_dir(&self) -> PathBuf {
        self.j("local_library/metadata-art")
    }
    /// The pictures of `metadata-art` the last bulk metadata job replaced,
    /// kept for its Undo until the next job starts.
    pub fn metadata_undo_dir(&self) -> PathBuf {
        self.j("local_library/metadata-undo")
    }
    /// The games whose metadata waits for the user to pick the match
    /// (`heronite_metadata::review`). Safe to delete.
    pub fn metadata_review(&self) -> PathBuf {
        self.j("local_library/metadata-review.json")
    }
    /// `extensions/metadata/`: installed metadata extensions
    /// (`heronite-metadata-ext`), a folder per extension id with its files
    /// and `install.json`. Other kinds of extensions get a folder of their
    /// own beside `metadata/`.
    pub fn metadata_extensions_dir(&self) -> PathBuf {
        self.j("extensions/metadata")
    }
    /// `extensions/themes/`: installed desktop themes, a folder per theme id
    /// with its files (`heronite-package` installs and replaces them whole).
    /// Backed up with the settings.
    pub fn theme_extensions_dir(&self) -> PathBuf {
        self.j("extensions/themes")
    }
    /// `extensions/console-themes/`: installed console mode themes, a folder
    /// per theme id with its files, installed and replaced whole like the
    /// desktop themes. Backed up with the settings.
    pub fn console_theme_extensions_dir(&self) -> PathBuf {
        self.j("extensions/console-themes")
    }
    /// `extensions/general/`: installed general extensions, one folder per id.
    /// Backed up with the settings.
    pub fn general_extensions_dir(&self) -> PathBuf {
        self.j("extensions/general")
    }
    /// `extensions/data/`: per-extension runtime data (`settings.json`,
    /// secrets, webview storage, caches).
    pub fn general_extensions_data_dir(&self) -> PathBuf {
        self.j("extensions/data")
    }
    /// `local_library/extensions/`: per-library extension data stored with the
    /// Collection.
    pub fn general_extensions_local_dir(&self) -> PathBuf {
        self.j("local_library/extensions")
    }
    pub fn steam_details_dir(&self) -> PathBuf {
        self.j("local_library/steam-details")
    }
    pub fn emulators(&self) -> PathBuf {
        self.j("local_library/emulators.json")
    }
    pub fn rom_scanners(&self) -> PathBuf {
        self.j("local_library/rom-scanners.json")
    }
    pub fn screenshot_thumbnails_dir(&self) -> PathBuf {
        self.j("local_library/screenshot-thumbnails")
    }
    pub fn ratings(&self) -> PathBuf {
        self.j("local_library/ratings.json")
    }
    pub fn journal(&self) -> PathBuf {
        self.j("local_library/journal.json")
    }
    pub fn added(&self) -> PathBuf {
        self.j("local_library/added.json")
    }
    /// Groups of games defined by rules ([`crate::smart_groups`]).
    pub fn smart_groups(&self) -> PathBuf {
        self.j("local_library/groups.json")
    }
    /// When each game's status changed ([`crate::status_history`]).
    pub fn status_history(&self) -> PathBuf {
        self.j("local_library/status-history.json")
    }
    /// Copies of one game from several stores ([`crate::copies`]).
    pub fn copies(&self) -> PathBuf {
        self.j("local_library/copies.json")
    }
    /// The actions users add to their games ([`crate::game_actions`]).
    pub fn game_actions(&self) -> PathBuf {
        self.j("local_library/actions.json")
    }
    /// The local copy of every game's achievements (`heronite_achievements::store`).
    pub fn achievements_dir(&self) -> PathBuf {
        self.j("local_library/achievements")
    }
    /// The RetroAchievements account and the optional Steam Web API key.
    pub fn achievement_accounts(&self) -> PathBuf {
        self.j("local_library/achievement-accounts.json")
    }
    /// What the library sync last published and took in (`heronite_sync::ledger`).
    pub fn sync_ledger(&self) -> PathBuf {
        self.j("local_library/sync-ledger.json")
    }
    /// The Collection's files as they were before the last sync changed them.
    pub fn sync_before_dir(&self) -> PathBuf {
        self.j("local_library/sync-before")
    }

    // Core stores (Heroic's layout and formats).
    pub fn sideload_library(&self) -> PathBuf {
        self.j("sideload_apps/library.json")
    }
    pub fn legendary_library(&self) -> PathBuf {
        self.j("store_cache/legendary_library.json")
    }
    pub fn gog_library(&self) -> PathBuf {
        self.j("store_cache/gog_library.json")
    }
    pub fn nile_library(&self) -> PathBuf {
        self.j("store_cache/nile_library.json")
    }
    /// itch.io's games as the Collection shows them (`heronite_itch::library`).
    pub fn itch_library(&self) -> PathBuf {
        self.j("store_cache/itch_library.json")
    }
    /// The Steam library as the client last showed it (`steam_owned`).
    pub fn steam_owned(&self) -> PathBuf {
        self.j("store_cache/steam_library.json")
    }
    pub fn timestamps(&self) -> PathBuf {
        self.j("store/timestamp.json")
    }
    /// The electron-store style config (`settings`, `games`, `userInfo`...).
    pub fn store_config(&self) -> PathBuf {
        self.j("store/config.json")
    }
    /// The global settings (`defaultSettings`, 2-space JSON).
    pub fn global_config(&self) -> PathBuf {
        self.j("config.json")
    }
    pub fn download_manager(&self) -> PathBuf {
        self.j("store/download-manager.json")
    }
    pub fn wine_downloader_info(&self) -> PathBuf {
        self.j("store/wine-downloader-info.json")
    }
    /// When each Wine Manager source was last checked and GitHub's API budget.
    pub fn wine_release_checks(&self) -> PathBuf {
        self.j("store/wine-release-checks.json")
    }
    /// Custom GitHub Proton sources added in the Wine Manager.
    pub fn wine_sources(&self) -> PathBuf {
        self.j("store/wine-sources.json")
    }
    /// `store_cache/<name>.json`.
    pub fn store_cache(&self, name: &str) -> PathBuf {
        self.j("store_cache").join(format!("{name}.json"))
    }
    /// `store_cache/sources/<id>/`: what a metadata source downloads (a
    /// database it is asked from). A cache: backups leave it out and nothing
    /// syncs it between PCs.
    pub fn source_cache_dir(&self, id: &str) -> PathBuf {
        self.j("store_cache").join("sources").join(id)
    }
    /// `store_cache/extensions/metadata/`: the last good copy of each list of
    /// metadata extensions (`heronite-metadata-ext`), and the files of an
    /// entry while it is checked before installing. A cache.
    pub fn extension_lists_cache_dir(&self) -> PathBuf {
        self.j("store_cache/extensions/metadata")
    }
    /// `store_cache/extensions/themes/`: the last good copy of each list of
    /// desktop themes, and a theme's package while it is checked before
    /// installing. A cache.
    pub fn theme_lists_cache_dir(&self) -> PathBuf {
        self.j("store_cache/extensions/themes")
    }
    /// `store_cache/extensions/console-themes/`: the last good copy of each
    /// list of console themes, and their previews. A cache.
    pub fn console_theme_lists_cache_dir(&self) -> PathBuf {
        self.j("store_cache/extensions/console-themes")
    }
    /// `store_cache/extensions/general/`: cached general extension lists and
    /// package downloads while checked before installing. A cache.
    pub fn general_extensions_cache_dir(&self) -> PathBuf {
        self.j("store_cache/extensions/general")
    }
    /// `gog_store/<name>.json`.
    pub fn gog_store(&self, name: &str) -> PathBuf {
        self.j("gog_store").join(format!("{name}.json"))
    }
    pub fn games_config_dir(&self) -> PathBuf {
        self.j("GamesConfig")
    }
    pub fn game_config(&self, app_name: &str) -> PathBuf {
        self.j("GamesConfig").join(format!("{app_name}.json"))
    }
    pub fn zoom_library(&self) -> PathBuf {
        self.j("store_cache/zoom_library.json")
    }
    pub fn gog_installed(&self) -> PathBuf {
        self.j("gog_store/installed.json")
    }
    /// gogdl's tokens (`--auth-config-path`).
    pub fn gog_auth(&self) -> PathBuf {
        self.j("gog_store/auth.json")
    }
    /// `GOGDL_CONFIG_PATH`: gogdl keeps its manifests and support files in
    /// `heroic_gogdl/` under it.
    pub fn gogdl_config_dir(&self) -> PathBuf {
        self.j("gogdlConfig")
    }
    /// GOG's shared redistributables (`gogdl redist`).
    pub fn gog_redist_dir(&self) -> PathBuf {
        self.j("tools/redist/gog")
    }
    /// The installers of the stores some Epic games need (the EA app,
    /// Ubisoft Connect), downloaded once.
    pub fn legendary_redist_dir(&self) -> PathBuf {
        self.tools_dir().join("redist").join("legendary")
    }
    /// `NILE_CONFIG_PATH`: nile keeps its files in `nile/` under it.
    pub fn nile_config_dir(&self) -> PathBuf {
        self.j("nile_config")
    }
    /// butler's own database (`--dbpath`): the itch.io account, the owned
    /// games' keys and what it installed.
    pub fn itch_db(&self) -> PathBuf {
        self.j("itch_config/butler.db")
    }
    /// `nile_store/<name>.json`.
    pub fn nile_store(&self, name: &str) -> PathBuf {
        self.j("nile_store").join(format!("{name}.json"))
    }
    pub fn zoom_installed(&self) -> PathBuf {
        self.j("zoom_store/installed.json")
    }
    pub fn game_overrides(&self) -> PathBuf {
        self.j("store/game-overrides.json")
    }
    /// `{appId}.{lang}.json` (Steam language name, e.g. `english`).
    pub fn steam_details(&self, steam_app_id: &str, steam_language: &str) -> PathBuf {
        self.j("local_library/steam-details").join(format!("{steam_app_id}.{steam_language}.json"))
    }
    /// Cached Steam review summaries for an app (`{appId}.json`).
    pub fn steam_reviews(&self, steam_app_id: &str) -> PathBuf {
        self.j("local_library/steam-reviews").join(format!("{steam_app_id}.json"))
    }
    /// Cached rating results from a store integration (`provider/id.json`).
    pub fn integration_reviews(&self, provider: &str, external_id: &str) -> PathBuf {
        fn safe_part(value: &str) -> String {
            let mut out = String::new();
            for byte in value.bytes() {
                if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_') {
                    out.push(char::from(byte));
                } else {
                    out.push_str(&format!("%{byte:02X}"));
                }
            }
            out
        }
        self.j("local_library/review-cache").join(safe_part(provider)).join(format!("{}.json", safe_part(external_id)))
    }
    /// Cached Steam hero: `local_library/heroes/{appId}.jpg`.
    pub fn steam_hero(&self, steam_app_id: &str) -> PathBuf {
        self.j("local_library/heroes").join(format!("{steam_app_id}.jpg"))
    }
    /// Steam store tags per app and tag names per language
    /// ([`crate::steam_tags`]).
    pub fn steam_tags(&self) -> PathBuf {
        self.j("store_cache/steam_tags.json")
    }
    pub fn wiki_game_info(&self) -> PathBuf {
        self.j("store_cache/wikigameinfo.json")
    }
    /// HowLongToBeat matches the user picked (or "not on HowLongToBeat"),
    /// by cache key; never expires, unlike `wikigameinfo.json`.
    pub fn hltb_overrides(&self) -> PathBuf {
        self.j("local_library/hltb_overrides.json")
    }
    pub fn images_cache_dir(&self) -> PathBuf {
        self.j("images-cache")
    }
    pub fn legendary_config_dir(&self) -> PathBuf {
        self.j("legendaryConfig/legendary")
    }
    pub fn tools_dir(&self) -> PathBuf {
        self.j("tools")
    }
    /// The home folder the sandbox gives the programs of the Wine prefix
    /// `prefix` (`heronite_launch::sandbox`): `sandbox/prefix-<name>-<hash>`.
    pub fn sandbox_home_of_prefix(&self, prefix: &str) -> PathBuf {
        let prefix = prefix.trim_end_matches('/');
        let name = prefix.rsplit('/').next().unwrap_or("prefix");
        self.j("sandbox").join(format!("prefix-{}-{:08x}", file_name_safe(name), fnv32(prefix)))
    }
    /// The home folder the sandbox gives a Linux game: `sandbox/game-<app>-<hash>`
    /// (the hash: two app names can give the same safe name).
    pub fn sandbox_home_of_game(&self, app_name: &str) -> PathBuf {
        self.j("sandbox").join(format!("game-{}-{:08x}", file_name_safe(app_name), fnv32(app_name)))
    }
    /// The legendary binary this app runs (copied in by `migrate`, or
    /// downloaded): `tools/bin/legendary`, `legendary.exe` on Windows.
    pub fn legendary_bin(&self) -> PathBuf {
        self.tools_dir().join("bin").join(format!("legendary{}", std::env::consts::EXE_SUFFIX))
    }
    pub fn known_fixes(&self) -> PathBuf {
        self.j("known_fixes.json")
    }
    /// Icons of the `.desktop` shortcuts (`<appName>.(jpg|png)`).
    pub fn icons_dir(&self) -> PathBuf {
        self.j("icons")
    }
    /// Launcher, runner and game logs.
    pub fn logs_dir(&self) -> PathBuf {
        self.j("logs")
    }
    /// Copy of areweanticheatyet.com.
    pub fn anticheat(&self) -> PathBuf {
        self.j("areweanticheatyet.json")
    }

    /// The screenshots folder used while none is chosen (see
    /// `heronite_platform::dirs::screenshots`). Only for the real data
    /// folder: fixtures and copies never point into the user's Pictures.
    pub fn default_screenshots(&self) -> Option<PathBuf> {
        self.is_default().then(|| heronite_platform::dirs::screenshots(APP_TITLE)).flatten()
    }

    /// Resolves a `localart://<kind>/<rest>` URL to a file, refusing traversal.
    /// `screenshots` URLs need the configured screenshot folder.
    pub fn resolve_localart(&self, url: &str, screenshots_folder: Option<&Path>) -> Option<PathBuf> {
        let rest = url.strip_prefix("localart://")?;
        let rest = rest.split(['?', '#']).next().unwrap_or(rest);
        let (kind, rel) = rest.split_once('/')?;
        let rel = percent_decode(rel);
        if rel.split('/').any(|seg| seg == "..") || rel.starts_with('/') {
            return None;
        }
        let base = match kind {
            "heroes" => self.heroes_dir(),
            "art" => self.art_dir(),
            "metadata-art" => self.metadata_art_dir(),
            "screenshots" => screenshots_folder?.to_path_buf(),
            _ => return None,
        };
        Some(base.join(rel))
    }
}

/// UI state and caches of this app, next to the data folder.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config: PathBuf,
    pub cache: PathBuf,
}

impl AppPaths {
    pub fn detect() -> Self {
        let config = heronite_platform::dirs::config(APP_DIR).unwrap_or_else(|| PathBuf::from(".").join(APP_DIR));
        let cache = heronite_platform::dirs::cache(APP_DIR).unwrap_or_else(|| PathBuf::from(".").join(APP_DIR));
        Self { config, cache }
    }
    /// The app state that belongs to a data folder: the real one for the
    /// default folder, otherwise (fixtures, `HERONITE_DATA_DIR`, tests) a
    /// sibling `<folder>.heronite/` so state that points into a copy
    /// never leaks into the real config.
    pub fn for_data(data_paths: &DataPaths) -> Self {
        if data_paths.is_default() {
            return Self::detect();
        }
        let name = data_paths.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "data".into());
        let base = data_paths.root.with_file_name(format!("{name}.heronite"));
        Self { config: base.join("config"), cache: base.join("cache") }
    }
    pub fn ui_state(&self) -> PathBuf {
        self.config.join("ui-state.json")
    }
    /// The PIN that guards hidden games (see `heronite_data::hidden_lock`).
    pub fn hidden_lock(&self) -> PathBuf {
        self.config.join("hidden-lock.json")
    }
    /// The getting-started checklist (see `heronite_data::onboarding`).
    pub fn onboarding(&self) -> PathBuf {
        self.config.join("onboarding.json")
    }
    /// Appearance settings specific to this app (see `heronite_data::appearance`).
    pub fn appearance(&self) -> PathBuf {
        self.config.join("appearance.json")
    }
    /// The desktop theme being switched to, written before it is applied
    /// and removed once it is: found at start, the switch did not finish
    /// (the app falls back to the built-in look). Never backed up.
    pub fn theme_activating(&self) -> PathBuf {
        self.config.join("theme-activating.json")
    }
    /// Written as the app starts and removed once it has stayed up or quit:
    /// found at start, the previous start failed (the app's start guard
    /// turns the extensions off for the run). Never backed up.
    pub fn start_guard(&self) -> PathBuf {
        self.config.join("start-guard.json")
    }
    /// The picture of Settings → Appearance → Background → "Your own
    /// picture", copied here so it survives the original moving.
    pub fn custom_background(&self) -> PathBuf {
        self.config.join("background-image")
    }
    /// The picture behind the Collection while no game is selected
    /// (`HomeBackground::Custom`).
    pub fn home_background(&self) -> PathBuf {
        self.config.join("home-background-image")
    }
    /// The graphics card of this app's windows (see `heronite_data::interface_gpu`).
    pub fn interface_gpu(&self) -> PathBuf {
        self.config.join("interface-gpu.json")
    }
    /// Screenshot options specific to this app (see `heronite_data::screenshot_prefs`).
    pub fn screenshot_prefs(&self) -> PathBuf {
        self.config.join("screenshots.json")
    }
    /// Console mode's theme and options (see `heronite_data::console_theme`).
    pub fn console_prefs(&self) -> PathBuf {
        self.config.join("console.json")
    }
    /// Settings → Achievements options (see `heronite_achievements::prefs`).
    pub fn achievement_prefs(&self) -> PathBuf {
        self.config.join("achievements.json")
    }
    /// The user's saved console themes, one JSON file each.
    pub fn console_themes_dir(&self) -> PathBuf {
        self.config.join("console-themes")
    }
    /// In-game overlay options (see `heronite_data::overlay_prefs`).
    pub fn overlay_prefs(&self) -> PathBuf {
        self.config.join("overlay.json")
    }
    /// Replay buffer options (see `heronite_data::replay_prefs`).
    pub fn replay_prefs(&self) -> PathBuf {
        self.config.join("replay.json")
    }
    /// Quick launcher options (see `heronite_data::quick_launch_prefs`).
    pub fn quick_launch_prefs(&self) -> PathBuf {
        self.config.join("quick-launch.json")
    }
    /// Settings → Integrations → Sunshine (see `heronite_sunshine::prefs`).
    pub fn sunshine_prefs(&self) -> PathBuf {
        self.config.join("sunshine.json")
    }
    /// The covers Sunshine shows for Heronite's entries: Sunshine reads them
    /// from here, so they must outlive a cache clean-up (rendered again
    /// when missing).
    pub fn sunshine_covers_dir(&self) -> PathBuf {
        self.config.join("sunshine-covers")
    }
    /// Update switches and the last update check (see `heronite_update::prefs`).
    pub fn update_state(&self) -> PathBuf {
        self.config.join("update.json")
    }
    /// Journal of an Epic install move in progress (see `heronite_epic::moves`).
    pub fn epic_move_journal(&self) -> PathBuf {
        self.config.join("epic-move.json")
    }
    pub fn thumbs_dir(&self) -> PathBuf {
        self.cache.join("thumbs")
    }
    /// The stores' trailers and screenshots lists, and the start of some
    /// trailers (`heronite_metadata::store_media`): deleted when the "Store
    /// media" section is turned off.
    pub fn store_media_dir(&self) -> PathBuf {
        self.cache.join("store-media")
    }
    /// Settings → Sync of this PC: where the library syncs and this PC's id
    /// (see `heronite_sync::prefs`).
    pub fn sync_prefs(&self) -> PathBuf {
        self.config.join("sync.json")
    }
    /// rclone's settings for the sync: the cloud account's token (0600).
    pub fn rclone_conf(&self) -> PathBuf {
        self.config.join("rclone.conf")
    }
    /// What went up to the cloud account last (`heronite_sync::sent`).
    pub fn cloud_sent(&self) -> PathBuf {
        self.config.join("cloud-sent.json")
    }
    /// The other PCs' files, as last downloaded from a cloud account.
    pub fn sync_mirror_dir(&self) -> PathBuf {
        self.cache.join("sync")
    }
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localart_resolves_and_blocks_traversal() {
        let p = DataPaths::at("/cfg");
        assert_eq!(
            p.resolve_localart("localart://art/sideload_x/hero-1.png", None).unwrap(),
            PathBuf::from("/cfg/local_library/art/sideload_x/hero-1.png")
        );
        assert_eq!(
            p.resolve_localart("localart://heroes/My%20Game.jpg?x=1", None).unwrap(),
            PathBuf::from("/cfg/local_library/heroes/My Game.jpg")
        );
        assert!(p.resolve_localart("localart://art/../../etc/passwd", None).is_none());
        assert!(p.resolve_localart("localart://screenshots/a.png", None).is_none());
    }

    #[test]
    fn percent_decode_handles_utf8_after_percent() {
        assert_eq!(percent_decode("100%–done"), "100%–done");
        assert_eq!(percent_decode("%aé%41"), "%aéA");
        assert_eq!(percent_decode("%+a"), "%+a");
    }

    #[test]
    fn general_extension_paths_match_layout() {
        let p = DataPaths::at("/data");
        assert_eq!(p.general_extensions_dir(), PathBuf::from("/data/extensions/general"));
        assert_eq!(p.general_extensions_data_dir(), PathBuf::from("/data/extensions/data"));
        assert_eq!(p.general_extensions_local_dir(), PathBuf::from("/data/local_library/extensions"));
        assert_eq!(p.general_extensions_cache_dir(), PathBuf::from("/data/store_cache/extensions/general"));
    }
}
