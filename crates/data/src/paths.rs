use std::path::{Path, PathBuf};

/// Folder name under XDG base directories.
pub const APP_DIR: &str = "heronite";
/// Folder name in user directories (e.g. Pictures).
pub const APP_TITLE: &str = "Heronite";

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

    pub fn local_library(&self) -> PathBuf {
        self.j("local_library")
    }
    /// Backups of files replaced by a Ludusavi save restore (for undo).
    pub fn save_restore_undo(&self) -> PathBuf {
        self.j("save-restore-undo")
    }
    pub fn local_meta(&self) -> PathBuf {
        self.j("local_library/library.json")
    }
    pub fn launcher_imports(&self) -> PathBuf {
        self.j("local_library/launcher-imports.json")
    }
    pub fn install_origins(&self) -> PathBuf {
        self.j("local_library/install-origins.json")
    }
    pub fn install_mounts(&self) -> PathBuf {
        self.j("local_library/install-mounts.json")
    }
    pub fn clients(&self) -> PathBuf {
        self.j("local_library/clients.json")
    }
    pub fn xbox(&self) -> PathBuf {
        self.j("local_library/xbox.json")
    }
    pub fn software(&self) -> PathBuf {
        self.j("local_library/software.json")
    }
    pub fn removed_games(&self) -> PathBuf {
        self.j("local_library/removed-games.json")
    }
    pub fn scan_hidden(&self) -> PathBuf {
        self.j("local_library/scan-hidden.json")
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
    /// Previous `metadata-art` images kept for Undo until the next bulk job starts.
    pub fn metadata_undo_dir(&self) -> PathBuf {
        self.j("local_library/metadata-undo")
    }
    /// Pending match-review queue; safe to delete.
    pub fn metadata_review(&self) -> PathBuf {
        self.j("local_library/metadata-review.json")
    }
    pub fn metadata_extensions_dir(&self) -> PathBuf {
        self.j("extensions/metadata")
    }
    pub fn theme_extensions_dir(&self) -> PathBuf {
        self.j("extensions/themes")
    }
    pub fn console_theme_extensions_dir(&self) -> PathBuf {
        self.j("extensions/console-themes")
    }
    pub fn general_extensions_dir(&self) -> PathBuf {
        self.j("extensions/general")
    }
    pub fn general_extensions_local_dir(&self) -> PathBuf {
        self.j("local_library/extensions")
    }
    pub fn emulators(&self) -> PathBuf {
        self.j("local_library/emulators.json")
    }
    pub fn recomps(&self) -> PathBuf {
        self.j("local_library/recomps.json")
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
    pub fn custom_fields(&self) -> PathBuf {
        self.j("local_library/custom-fields.json")
    }
    pub fn journal(&self) -> PathBuf {
        self.j("local_library/journal.json")
    }
    pub fn added(&self) -> PathBuf {
        self.j("local_library/added.json")
    }
    pub fn smart_groups(&self) -> PathBuf {
        self.j("local_library/groups.json")
    }
    pub fn status_history(&self) -> PathBuf {
        self.j("local_library/status-history.json")
    }
    pub fn copies(&self) -> PathBuf {
        self.j("local_library/copies.json")
    }
    pub fn game_actions(&self) -> PathBuf {
        self.j("local_library/actions.json")
    }
    pub fn prefix_programs(&self) -> PathBuf {
        self.j("local_library/prefix-programs.json")
    }
    pub fn achievements_dir(&self) -> PathBuf {
        self.j("local_library/achievements")
    }
    pub fn achievement_accounts(&self) -> PathBuf {
        self.j("local_library/achievement-accounts.json")
    }
    pub fn sync_ledger(&self) -> PathBuf {
        self.j("local_library/sync-ledger.json")
    }
    /// Snapshot of Collection files taken before the last sync modified them.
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
    pub fn itch_library(&self) -> PathBuf {
        self.j("store_cache/itch_library.json")
    }
    pub fn itch_collections(&self) -> PathBuf {
        self.j("store_cache/itch_collections.json")
    }
    pub fn steam_owned(&self) -> PathBuf {
        self.j("store_cache/steam_library.json")
    }
    pub fn steam_dlc(&self) -> PathBuf {
        self.j("store_cache/steam_dlc.json")
    }
    pub fn timestamps(&self) -> PathBuf {
        self.j("store/timestamp.json")
    }
    /// Electron-store style config (`settings`, `games`, `userInfo`, ...).
    pub fn store_config(&self) -> PathBuf {
        self.j("store/config.json")
    }
    /// Global settings (`defaultSettings`, 2-space JSON).
    pub fn global_config(&self) -> PathBuf {
        self.j("config.json")
    }
    pub fn download_manager(&self) -> PathBuf {
        self.j("store/download-manager.json")
    }
    pub fn wine_downloader_info(&self) -> PathBuf {
        self.j("store/wine-downloader-info.json")
    }
    pub fn wine_release_checks(&self) -> PathBuf {
        self.j("store/wine-release-checks.json")
    }
    pub fn wine_sources(&self) -> PathBuf {
        self.j("store/wine-sources.json")
    }
    pub fn store_cache(&self, name: &str) -> PathBuf {
        self.j("store_cache").join(format!("{name}.json"))
    }
    /// Downloaded metadata source cache (excluded from backups and sync).
    pub fn source_cache_dir(&self, id: &str) -> PathBuf {
        self.j("store_cache").join("sources").join(id)
    }
    pub fn extension_lists_cache_dir(&self) -> PathBuf {
        self.j("store_cache/extensions/metadata")
    }
    pub fn theme_lists_cache_dir(&self) -> PathBuf {
        self.j("store_cache/extensions/themes")
    }
    pub fn console_theme_lists_cache_dir(&self) -> PathBuf {
        self.j("store_cache/extensions/console-themes")
    }
    pub fn general_extensions_cache_dir(&self) -> PathBuf {
        self.j("store_cache/extensions/general")
    }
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
    /// `GOGDL_CONFIG_PATH`: gogdl writes `heroic_gogdl/` beneath this directory.
    pub fn gogdl_config_dir(&self) -> PathBuf {
        self.j("gogdlConfig")
    }
    pub fn gog_redist_dir(&self) -> PathBuf {
        self.j("tools/redist/gog")
    }
    pub fn legendary_redist_dir(&self) -> PathBuf {
        self.tools_dir().join("redist").join("legendary")
    }
    /// `NILE_CONFIG_PATH`: nile writes `nile/` beneath this directory.
    pub fn nile_config_dir(&self) -> PathBuf {
        self.j("nile_config")
    }
    /// butler's SQLite database (`--dbpath`).
    pub fn itch_db(&self) -> PathBuf {
        self.j("itch_config/butler.db")
    }
    pub fn nile_store(&self, name: &str) -> PathBuf {
        self.j("nile_store").join(format!("{name}.json"))
    }
    pub fn zoom_installed(&self) -> PathBuf {
        self.j("zoom_store/installed.json")
    }
    pub fn game_overrides(&self) -> PathBuf {
        self.j("store/game-overrides.json")
    }
    /// `steam_language` is a Steam language name, e.g. `english`.
    pub fn steam_details(&self, steam_app_id: &str, steam_language: &str) -> PathBuf {
        self.j("local_library/steam-details").join(format!("{steam_app_id}.{steam_language}.json"))
    }
    pub fn steam_hero(&self, steam_app_id: &str) -> PathBuf {
        self.j("local_library/heroes").join(format!("{steam_app_id}.jpg"))
    }

    pub fn steam_tags(&self) -> PathBuf {
        self.j("store_cache/steam_tags.json")
    }
    pub fn protondb(&self) -> PathBuf {
        self.j("store_cache/protondb.json")
    }
    pub fn wiki_game_info(&self) -> PathBuf {
        self.j("store_cache/wikigameinfo.json")
    }
    /// User-picked HowLongToBeat overrides; never expires, unlike `wikigameinfo.json`.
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
    pub fn sandbox_home_of_prefix(&self, prefix: &str) -> PathBuf {
        let prefix = prefix.trim_end_matches('/');
        let name = prefix.rsplit('/').next().unwrap_or("prefix");
        self.j("sandbox").join(format!("prefix-{}-{:08x}", file_name_safe(name), fnv32(prefix)))
    }
    /// Includes a hash because distinct app names can sanitize to the same safe name.
    pub fn sandbox_home_of_game(&self, app_name: &str) -> PathBuf {
        self.j("sandbox").join(format!("game-{}-{:08x}", file_name_safe(app_name), fnv32(app_name)))
    }
    pub fn legendary_bin(&self) -> PathBuf {
        self.tools_dir().join("bin").join(format!("legendary{}", std::env::consts::EXE_SUFFIX))
    }
    pub fn known_fixes(&self) -> PathBuf {
        self.j("known_fixes.json")
    }
    pub fn icons_dir(&self) -> PathBuf {
        self.j("icons")
    }
    pub fn logs_dir(&self) -> PathBuf {
        self.j("logs")
    }
    /// Cached copy of areweanticheatyet.com.
    pub fn anticheat(&self) -> PathBuf {
        self.j("areweanticheatyet.json")
    }

    /// Only returned for the default data folder so fixtures and copies never
    /// point into the user's Pictures directory.
    pub fn default_screenshots(&self) -> Option<PathBuf> {
        self.is_default().then(|| heronite_platform::dirs::screenshots(APP_TITLE)).flatten()
    }

    /// Resolves a `localart://<kind>/<rest>` URL to a file, refusing traversal.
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
    /// Uses the real config/cache for the default data folder; otherwise uses
    /// a sibling `<folder>.heronite/` so fixtures and copies stay isolated.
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
    pub fn hidden_lock(&self) -> PathBuf {
        self.config.join("hidden-lock.json")
    }
    pub fn onboarding(&self) -> PathBuf {
        self.config.join("onboarding.json")
    }
    pub fn appearance(&self) -> PathBuf {
        self.config.join("appearance.json")
    }
    /// Sentinel written before applying a desktop theme and removed after;
    /// if present at startup, the app falls back to the built-in theme. Never backed up.
    pub fn theme_activating(&self) -> PathBuf {
        self.config.join("theme-activating.json")
    }
    /// Sentinel written at startup and removed once stable or on exit; if present
    /// at next startup, extensions are disabled for that run. Never backed up.
    pub fn start_guard(&self) -> PathBuf {
        self.config.join("start-guard.json")
    }
    /// Copied custom background image so it survives the original moving.
    pub fn custom_background(&self) -> PathBuf {
        self.config.join("background-image")
    }
    pub fn home_background(&self) -> PathBuf {
        self.config.join("home-background-image")
    }
    pub fn interface_gpu(&self) -> PathBuf {
        self.config.join("interface-gpu.json")
    }
    pub fn screenshot_prefs(&self) -> PathBuf {
        self.config.join("screenshots.json")
    }
    pub fn console_prefs(&self) -> PathBuf {
        self.config.join("console.json")
    }
    pub fn achievement_prefs(&self) -> PathBuf {
        self.config.join("achievements.json")
    }
    pub fn console_themes_dir(&self) -> PathBuf {
        self.config.join("console-themes")
    }
    pub fn overlay_prefs(&self) -> PathBuf {
        self.config.join("overlay.json")
    }
    pub fn emulator_install_prefs(&self) -> PathBuf {
        self.config.join("emulator-installs.json")
    }
    pub fn replay_prefs(&self) -> PathBuf {
        self.config.join("replay.json")
    }
    pub fn quick_launch_prefs(&self) -> PathBuf {
        self.config.join("quick-launch.json")
    }
    pub fn hooks(&self) -> PathBuf {
        self.config.join("hooks.json")
    }
    pub fn hooks_dir(&self) -> PathBuf {
        self.config.join("hooks")
    }
    pub fn sunshine_prefs(&self) -> PathBuf {
        self.config.join("sunshine.json")
    }
    /// Stored under config (not cache) so Sunshine cover images survive cache cleanup.
    pub fn sunshine_covers_dir(&self) -> PathBuf {
        self.config.join("sunshine-covers")
    }
    pub fn update_state(&self) -> PathBuf {
        self.config.join("update.json")
    }
    pub fn epic_move_journal(&self) -> PathBuf {
        self.config.join("epic-move.json")
    }
    pub fn thumbs_dir(&self) -> PathBuf {
        self.cache.join("thumbs")
    }
    pub fn live_covers_dir(&self) -> PathBuf {
        self.cache.join("live-covers")
    }
    pub fn store_media_dir(&self) -> PathBuf {
        self.cache.join("store-media")
    }
    pub fn sync_prefs(&self) -> PathBuf {
        self.config.join("sync.json")
    }
    /// rclone config holding the cloud sync token (0600).
    pub fn rclone_conf(&self) -> PathBuf {
        self.config.join("rclone.conf")
    }
    pub fn cloud_sent(&self) -> PathBuf {
        self.config.join("cloud-sent.json")
    }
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
}
