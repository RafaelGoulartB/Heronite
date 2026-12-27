//! Settings → Achievements options, in the app state (`achievements.json`).

use anyhow::Result;
use heronite_data::{json_store, paths::AppPaths};
use serde::{Deserialize, Serialize};

/// Automatic captures are an opt-in independent of notices and manual shortcuts.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MomentMode {
    Screenshot,
    Replay,
    #[default]
    #[serde(other)]
    Off,
}

impl MomentMode {
    /// Keep a saved choice from another platform without substituting a different capture.
    pub fn available(self) -> bool {
        self != Self::Replay || (cfg!(target_os = "linux") && heronite_platform::supported(heronite_platform::Feature::Replay))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Prefs {
    /// A desktop notification for the new unlocks that do not show over the
    /// game: the ones a refresh finds, and a running game's when
    /// `overlay_notices` is off.
    pub notify: bool,
    /// While a game runs, its sources are checked and new unlocks show over
    /// the game; where the overlay cannot draw (off, no layer-shell,
    /// exclusive fullscreen) they become desktop notifications instead.
    pub overlay_notices: bool,
    /// The live check also reads the Steam client's stats files (off by
    /// default: Steam's own overlay already announces them).
    pub live_steam: bool,
    /// The live check also asks Epic Games for the account's unlocks every
    /// [`crate::live::NETWORK_POLL`] (Epic keeps them only on its servers).
    pub live_epic: bool,
    pub moments: MomentMode,
    pub rare_moments_only: bool,
    /// The achievements of each day on the Timeline.
    pub timeline: bool,
    /// Secret achievements keep their name and description hidden until
    /// they are unlocked.
    pub hide_secrets: bool,
    /// The RetroAchievements login is written into the emulators that
    /// support it (`emulators`).
    pub emulators: bool,
    /// The emulators play in hardcore mode (no save states, rewind or
    /// cheats; hardcore points).
    pub hardcore: bool,
    /// Read existing achievements.json or achievements.ini saves. Disabled
    /// by default, since the App ID can be used to ask Steam for metadata.
    pub game_files: bool,
    /// Comet stands in for GOG Galaxy's service while a GOG game runs, so
    /// its achievements unlock on the GOG account (`heronite_launch::galaxy`),
    /// and they show while it runs (its database, `sources::comet`).
    pub gog_comet: bool,
    /// The trophies RPCS3 and shadPS4 and the achievements Xenia keep of
    /// the console games they play (only read).
    pub emulator_trophies: bool,
    /// What the notices over the game show besides the name.
    pub notice: NoticeFields,
}

/// The optional lines of an achievement's notice over the game; each one
/// shows only when the source gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NoticeFields {
    /// The description, on one line.
    pub description: bool,
    /// The share of players that have it (and its tier's colour).
    pub rarity: bool,
    /// RetroAchievements points, Epic Games XP.
    pub points: bool,
    /// Steam's Achievement Set (base game or a DLC's), for a game with more
    /// than one.
    pub group: bool,
    /// RetroAchievements' type (Progression, Win condition, Missable).
    pub kind: bool,
    /// A RetroAchievements unlock in hardcore mode.
    pub hardcore: bool,
}

impl Default for NoticeFields {
    fn default() -> Self {
        Self { description: true, rarity: true, points: true, group: true, kind: true, hardcore: true }
    }
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            notify: false,
            overlay_notices: true,
            live_steam: false,
            live_epic: true,
            moments: MomentMode::Off,
            rare_moments_only: false,
            timeline: true,
            hide_secrets: true,
            emulators: true,
            hardcore: false,
            game_files: false,
            gog_comet: true,
            emulator_trophies: true,
            notice: NoticeFields::default(),
        }
    }
}

pub fn read(app: &AppPaths) -> Prefs {
    heronite_data::json_store::read(&app.achievement_prefs()).unwrap_or_default()
}

pub fn write(app: &AppPaths, prefs: &Prefs) -> Result<()> {
    let serde_json::Value::Object(fields) = serde_json::to_value(prefs)? else { unreachable!("Prefs is an object") };
    let path = app.achievement_prefs();
    let result = json_store::update_value(&path, |doc| {
        if let Some(old) = doc.as_object_mut() {
            old.extend(fields);
        } else {
            *doc = serde_json::Value::Object(fields);
        }
        Ok(())
    });
    // Reading malformed preferences uses the disabled default. Recover on
    // the next explicit save, keeping the original for troubleshooting.
    if result.as_ref().is_err_and(|e| e.is::<serde_json::Error>()) {
        let backup = path.with_extension(format!("json.broken-{}", chrono::Utc::now().timestamp_millis()));
        std::fs::copy(&path, &backup)?;
        return json_store::write(&path, prefs);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_files_take_the_defaults_of_what_they_lack() {
        let p: Prefs = serde_json::from_str(r#"{"notify":true}"#).unwrap();
        assert_eq!(p, Prefs { notify: true, ..Prefs::default() });
        let p: Prefs = serde_json::from_str(r#"{"gameFiles":true}"#).unwrap();
        assert!(p.gog_comet);
        assert!(p.emulator_trophies, "on for files from before the option");
        assert!(p.live_epic, "on for files from before the option");
        let n = NoticeFields::default();
        assert!(n.description && n.rarity && n.points && n.group && n.kind && n.hardcore);
        let p: Prefs = serde_json::from_str(r#"{"overlayNotices":true}"#).unwrap();
        assert_eq!(p.notice, NoticeFields::default());
        let p: Prefs = serde_json::from_str(r#"{"notice":{"rarity":false}}"#).unwrap();
        assert_eq!(p.notice, NoticeFields { rarity: false, ..NoticeFields::default() });
    }

    #[test]
    fn broken_preferences_stay_off_and_the_next_explicit_choice_persists_with_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_data(&heronite_data::DataPaths::at(dir.path().join("data")));
        let path = paths.achievement_prefs();
        let parent = path.parent().unwrap();
        std::fs::create_dir_all(parent).unwrap();
        let broken = br#"{"moments":"screenshot","#;
        std::fs::write(&path, broken).unwrap();
        assert_eq!(read(&paths).moments, MomentMode::Off);
        let prefs = Prefs { moments: MomentMode::Replay, ..Prefs::default() };
        write(&paths, &prefs).unwrap();
        assert_eq!(read(&paths), prefs);
        assert!(std::fs::read_dir(parent).unwrap().flatten().any(|e| std::fs::read(e.path()).is_ok_and(|b| b == broken)));
    }

    #[test]
    fn automatic_captures_need_a_choice_even_after_an_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_data(&heronite_data::DataPaths::at(dir.path().join("data")));
        assert_eq!(read(&paths).moments, MomentMode::Off);
        heronite_data::json_store::write(
            &paths.achievement_prefs(),
            &serde_json::json!({"notify":true,"liveSteam":true,"extraSetting":42}),
        )
        .unwrap();
        let mut p = read(&paths);
        assert!(p.notify && p.live_steam);
        assert_eq!(p.moments, MomentMode::Off);
        for mode in [MomentMode::Screenshot, MomentMode::Replay, MomentMode::Off] {
            p.moments = mode;
            p.rare_moments_only = !p.rare_moments_only;
            write(&paths, &p).unwrap();
            assert_eq!(read(&paths), p);
            assert_eq!(heronite_data::json_store::read_value(&paths.achievement_prefs()).unwrap()["extraSetting"], 42);
        }
        let unknown: Prefs = serde_json::from_str(r#"{"moments":"unrecognized","notify":true}"#).unwrap();
        assert_eq!(unknown.moments, MomentMode::Off);
        assert!(unknown.notify);
    }
}
