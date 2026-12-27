use heronite_data::game_config::{load_global, Settings};
use heronite_data::DataPaths;
use serde_json::Value;

/// Heronite's: show the window again once the game that minimized it ends.
pub const KEY_RESTORE_AFTER_GAME: &str = "heroniteRestoreAfterGame";
pub const KEY_CLOSE_ON_LAUNCH: &str = "heroniteCloseOnLaunch";
pub const KEY_MINIMIZE_ON_LAUNCH: &str = "minimizeOnLaunch";

/// Games running inside Heronite's Flatpak sandbox would end with it.
pub fn can_close_on_launch() -> bool {
    !heronite_platform::flatpak::active()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OnGameStart {
    #[default]
    StayOpen,
    Minimize,
    Close,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SysSettings {
    /// Closing the window keeps the app in the tray.
    pub exit_to_tray: bool,
    /// Start without a window when started with the session (`--autostart`, needs the tray).
    pub start_in_tray: bool,
    pub no_tray_icon: bool,
    pub on_game_start: OnGameStart,
    /// Open the window again when the games it was closed for end.
    pub restore_after_game: bool,
    pub dark_tray_icon: bool,
    pub hide_window_on_protocol_launch: bool,
    /// Keep an XDG autostart entry (see `system::autostart`).
    pub start_with_system: bool,
    /// Entries of the tray's recent games (Heroic: `maxRecentGames || 5`).
    pub max_recent: usize,
}

impl SysSettings {
    pub fn from_map(m: &Settings) -> Self {
        let flag = |k: &str| m.get(k).and_then(Value::as_bool).unwrap_or(false);
        let max_recent = m.get("maxRecentGames").and_then(Value::as_f64).filter(|n| *n >= 1.).map(|n| n as usize).unwrap_or(5);
        Self {
            exit_to_tray: flag("exitToTray"),
            start_in_tray: flag("startInTray"),
            no_tray_icon: flag("noTrayIcon"),
            on_game_start: if flag(KEY_CLOSE_ON_LAUNCH) && can_close_on_launch() {
                OnGameStart::Close
            } else if flag(KEY_MINIMIZE_ON_LAUNCH) {
                OnGameStart::Minimize
            } else {
                OnGameStart::StayOpen
            },
            restore_after_game: flag(KEY_RESTORE_AFTER_GAME),
            dark_tray_icon: flag("darkTrayIcon"),
            hide_window_on_protocol_launch: flag("hideWindowOnProtocolLaunch"),
            start_with_system: flag("startWithSystem"),
            max_recent,
        }
    }

    pub fn load(data_paths: &DataPaths) -> Self {
        let home = dirs::home_dir().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default();
        Self::from_map(&load_global(data_paths, &home))
    }
}

/// The games the tray lists (Linux, Windows), from `store/config.json`, as `(appName, title)`; the games in `games.hidden` are left out, and [`shown`](Self::shown) leaves out those no longer in the library.
#[cfg(any(test, target_os = "linux", windows))]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayGames {
    /// `games.recent`, most recent first; at most `max_recent` once
    /// [`shown`](Self::shown).
    pub recent: Vec<(String, String)>,
    /// `games.favourites`, by title (as the A-Z sorts compare them).
    pub favourites: Vec<(String, String)>,
}

#[cfg(any(test, target_os = "linux", windows))]
impl TrayGames {
    pub fn load(data_paths: &DataPaths) -> Self {
        let doc = heronite_data::json_store::read_value(&data_paths.store_config()).unwrap_or(Value::Null);
        let list = |key: &str| doc.get("games").and_then(|g| g.get(key)).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        fn app_name(e: &Value) -> Option<&str> {
            e.get("appName").and_then(Value::as_str).filter(|s| !s.is_empty())
        }
        let hidden: std::collections::HashSet<&str> = list("hidden").iter().filter_map(app_name).collect();
        let games = |key: &str| {
            list(key).iter().filter_map(|e| {
                let app = app_name(e).filter(|a| !hidden.contains(a))?;
                let title = e.get("title").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(app);
                Some((app.to_string(), title.to_string()))
            })
        };
        let recent = games("recent").collect();
        let mut seen = std::collections::HashSet::new();
        let mut favourites: Vec<(String, String)> = games("favourites").filter(|(app, _)| seen.insert(app.clone())).collect();
        favourites.sort_by_cached_key(|(_, title)| heronite_data::organize::sort_name(title).to_lowercase());
        Self { recent, favourites }
    }

    /// What the menu shows: the games `in_library` knows (a removed game, or a store's game gone with its uninstall, stays in `games.recent` and `games.favourites` as a row that launches nothing), then at most `max_recent` recent ones.
    pub fn shown(mut self, max_recent: usize, in_library: impl Fn(&str) -> bool) -> Self {
        self.recent.retain(|(app, _)| in_library(app));
        self.recent.truncate(max_recent);
        self.favourites.retain(|(app, _)| in_library(app));
        self
    }

    /// Every game listed, recent ones first, each once (Windows draws their pictures).
    #[cfg(any(test, windows))]
    pub fn app_names(&self) -> Vec<&str> {
        let mut seen = std::collections::HashSet::new();
        self.recent.iter().chain(&self.favourites).map(|(app, _)| app.as_str()).filter(|app| seen.insert(*app)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_on_launch_is_opt_in_and_takes_priority_over_the_tray() {
        let mut settings = Settings::new();
        let action = |m: &Settings| SysSettings::from_map(m).on_game_start;
        assert_eq!(action(&settings), OnGameStart::StayOpen);
        settings.insert("exitToTray".into(), true.into());
        settings.insert(KEY_MINIMIZE_ON_LAUNCH.into(), true.into());
        assert_eq!(action(&settings), OnGameStart::Minimize);
        settings.insert(KEY_CLOSE_ON_LAUNCH.into(), true.into());
        assert_eq!(action(&settings), if can_close_on_launch() { OnGameStart::Close } else { OnGameStart::Minimize });
    }

    #[test]
    fn recent_games_are_read_in_order_and_limited() {
        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path());
        std::fs::create_dir_all(dir.path().join("store")).unwrap();
        std::fs::write(
            data_paths.store_config(),
            r#"{"games":{"recent":[{"appName":"a","title":"A"},{"appName":"b"},{"title":"no app"},{"appName":"c","title":"C"}]}}"#,
        )
        .unwrap();
        let recent = |limit| TrayGames::load(&data_paths).shown(limit, |_| true).recent;
        assert_eq!(recent(5), vec![("a".into(), "A".into()), ("b".into(), "b".into()), ("c".into(), "C".into())]);
        assert_eq!(recent(1).len(), 1);
        assert_eq!(TrayGames::load(&DataPaths::at(dir.path().join("none"))), TrayGames::default());
    }

    #[test]
    fn favourites_are_all_listed_by_title_without_the_hidden_ones() {
        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path());
        std::fs::create_dir_all(dir.path().join("store")).unwrap();
        std::fs::write(
            data_paths.store_config(),
            r#"{"games":{
                "recent":[{"appName":"z","title":"Zork"}],
                "favourites":[
                    {"appName":"z","title":"Zork"},
                    {"appName":"h","title":"Hidden"},
                    {"appName":"w","title":"the Witness"},
                    {"appName":"ff9","title":"Final Fantasy IX"},
                    {"appName":"ff7","title":"Final Fantasy VII"},
                    {"appName":"z","title":"Zork again"},
                    {"appName":"n"}
                ],
                "hidden":[{"appName":"h","title":"Hidden"}]
            }}"#,
        )
        .unwrap();
        let games = TrayGames::load(&data_paths).shown(1, |_| true);
        let titles: Vec<&str> = games.favourites.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(titles, ["Final Fantasy VII", "Final Fantasy IX", "n", "the Witness", "Zork"]);
        assert_eq!(games.app_names(), ["z", "ff7", "ff9", "n", "w"]);
    }

    #[test]
    fn games_no_longer_in_the_library_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let data_paths = DataPaths::at(dir.path());
        std::fs::create_dir_all(dir.path().join("store")).unwrap();
        std::fs::write(
            data_paths.store_config(),
            r#"{"games":{
                "recent":[{"appName":"demo","title":"Demo"},{"appName":"a","title":"A"},{"appName":"b","title":"B"}],
                "favourites":[{"appName":"demo","title":"Demo"},{"appName":"a","title":"A"}]
            }}"#,
        )
        .unwrap();
        // The limit counts the games that are shown: a removed one does not
        // take a place.
        let games = TrayGames::load(&data_paths).shown(2, |app| app != "demo");
        assert_eq!(games.recent, vec![("a".into(), "A".into()), ("b".into(), "B".into())]);
        assert_eq!(games.favourites, vec![("a".into(), "A".into())]);
    }
}
