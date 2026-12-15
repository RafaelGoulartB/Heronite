//! The play sessions Game Activity recorded: the Playnite add-on that logs
//! each session (Lacro59's `playnite-gameactivity-plugin`). It keeps one JSON
//! file per game, named after the game's id, in
//! `<Playnite's settings>/ExtensionsData/<its id>/GameActivity/`; each item
//! of its `Items` is a session: `DateSession` (when it started, UTC),
//! `ElapsedSeconds` and `GameActionName`. Without the add-on there are none.

use std::path::{Path, PathBuf};

use chrono::{DateTime, NaiveDateTime, Utc};
use heronite_data::models::LocalGameSession;
use serde::Deserialize;

/// Game Activity's add-on id.
const ADD_ON: &str = "afbb1a0d-04a1-4d0c-9afa-c6e42ca855b4";

/// The longest session taken: a year (a longer one is a broken record).
const LONGEST: u64 = 366 * 86_400;

/// A game's file, only what is read: the rest (hardware samples, which can
/// make it large) is skipped as it is parsed.
#[derive(Deserialize)]
struct File {
    #[serde(rename = "Items", default)]
    items: Vec<Item>,
}

/// A session; a field of another kind is none, so one odd item never hides
/// the others.
#[derive(Deserialize)]
struct Item {
    #[serde(rename = "DateSession", default, deserialize_with = "lenient")]
    date: Option<String>,
    #[serde(rename = "ElapsedSeconds", default, deserialize_with = "lenient")]
    seconds: Option<u64>,
    #[serde(rename = "GameActionName", default, deserialize_with = "lenient")]
    action: Option<String>,
}

fn lenient<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(d: D) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).ok())
}

/// Where Game Activity keeps its sessions, when it is there.
#[derive(Debug, Default)]
pub(super) struct Activity(Option<PathBuf>);

impl Activity {
    /// The add-on's sessions of the Playnite whose settings are in `config`.
    pub(super) fn of(config: &Path) -> Self {
        let dir = config.join("ExtensionsData").join(ADD_ON).join("GameActivity");
        Activity(dir.is_dir().then_some(dir))
    }

    /// The sessions of the game whose id is `id`, as this app keeps them
    /// (source `playnite`). One with no time played, or that cannot be read,
    /// is left out.
    pub(super) fn sessions(&self, id: &str) -> Vec<LocalGameSession> {
        let Some(dir) = &self.0 else { return Vec::new() };
        let file = dir.join(format!("{id}.json"));
        let Ok(text) = std::fs::read_to_string(&file) else { return Vec::new() };
        let doc: File = match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
            Ok(doc) => doc,
            Err(e) => {
                log::debug!("Reading {}: {e}", file.display());
                return Vec::new();
            }
        };
        doc.items.into_iter().filter_map(session).collect()
    }
}

/// One of Game Activity's items as a session.
fn session(item: Item) -> Option<LocalGameSession> {
    let start = started(item.date.as_deref()?)?;
    let seconds = item.seconds.filter(|s| (1..=LONGEST).contains(s))?;
    let mut s = heronite_data::sessions::session_from(start, seconds, "playnite");
    s.game_action_name = item.action.map(|n| n.trim().to_string()).filter(|n| !n.is_empty() && !default_action(n));
    Some(s)
}

/// Whether `name` is the name Playnite gives a game's play action it did
/// not name ("Default action", in the languages it is used in most): it
/// tells nothing, so a session of it has no action's name.
fn default_action(name: &str) -> bool {
    const NAMES: [&str; 8] = [
        "default action",
        "ação padrão",
        "acción predeterminada",
        "standardaktion",
        "action par défaut",
        "azione predefinita",
        "действие по умолчанию",
        "默认操作",
    ];
    let name = name.trim().to_lowercase();
    NAMES.contains(&name.as_str())
}

/// `DateSession`: UTC, with its zone (`…Z`) or without it.
fn started(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim();
    DateTime::parse_from_rfc3339(text)
        .map(|t| t.with_timezone(&Utc))
        .ok()
        .or_else(|| NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f").ok().map(|t| t.and_utc()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_sessions_are_read_from_the_games_file() {
        let d = tempfile::tempdir().unwrap();
        let config = d.path();
        assert!(Activity::of(config).sessions("abc").is_empty(), "without the add-on");
        let dir = config.join("ExtensionsData").join(ADD_ON).join("GameActivity");
        std::fs::create_dir_all(&dir).unwrap();
        let file = serde_json::json!({
            "Id": "abc",
            "Name": "Celeste",
            "Items": [
                {"DateSession": "2024-03-01T20:15:30.1234567Z", "ElapsedSeconds": 5400, "GameActionName": "Play", "IdConfiguration": 0},
                {"DateSession": "2024-03-02T09:00:00", "ElapsedSeconds": 60, "GameActionName": null},
                {"DateSession": "2024-03-05T09:00:00Z", "ElapsedSeconds": 60, "GameActionName": "Default action"},
                {"DateSession": "2024-03-06T09:00:00Z", "ElapsedSeconds": 60, "GameActionName": " Ação padrão "},
                {"DateSession": "2024-03-03T09:00:00Z", "ElapsedSeconds": 0},
                {"DateSession": "2024-03-04T09:00:00Z", "ElapsedSeconds": 18_446_744_073_709_551_615u64},
                {"DateSession": "soon", "ElapsedSeconds": 60},
                {"ElapsedSeconds": 60},
                {"DateSession": 7, "ElapsedSeconds": -1, "Details": [{"FPS": 60}]}
            ]
        });
        std::fs::write(dir.join("abc.json"), format!("\u{feff}{file}")).unwrap();
        std::fs::write(dir.join("broken.json"), "{").unwrap();

        let activity = Activity::of(config);
        let sessions = activity.sessions("abc");
        let got: Vec<_> =
            sessions.iter().map(|s| (s.started_at.as_str(), s.ended_at.as_str(), s.elapsed_seconds.get(), s.source.as_str())).collect();
        assert_eq!(
            got,
            [
                ("2024-03-01T20:15:30.123Z", "2024-03-01T21:45:30.123Z", 5400.0, "playnite"),
                ("2024-03-02T09:00:00.000Z", "2024-03-02T09:01:00.000Z", 60.0, "playnite"),
                ("2024-03-05T09:00:00.000Z", "2024-03-05T09:01:00.000Z", 60.0, "playnite"),
                ("2024-03-06T09:00:00.000Z", "2024-03-06T09:01:00.000Z", 60.0, "playnite"),
            ]
        );
        assert_eq!(sessions[0].game_action_name.as_deref(), Some("Play"));
        // None, or the name Playnite gives an action it did not name: none.
        let names: Vec<_> = sessions[1..].iter().map(|s| s.game_action_name.as_deref()).collect();
        assert_eq!(names, [None, None, None]);
        assert!(activity.sessions("broken").is_empty() && activity.sessions("none").is_empty());
    }
}
