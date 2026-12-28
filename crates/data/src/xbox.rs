use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::json_store;
use crate::models::{Extra, LocalGameMeta, LocalMetaFile};
use crate::paths::DataPaths;

/// `launchKind` for Windows packages and Xbox PC games on Linux.
pub const LAUNCH_KIND: &str = "xbox";

/// `source` of their Collection entries and the start of their app names
/// (`xbox_microsoft_624f8b84b80_8wekyb3d8bbwe`).
pub const SOURCE: &str = "xbox";

/// In a game's Collection metadata (`local_library/library.json`): its id on
/// Xbox network as its files write it (`79FC11E1`), when they name it.
pub const TITLE_ID_KEY: &str = "xboxTitleId";

/// In a game's Collection metadata: its product id in the Store
/// (`9NKX70BBCDRN`), when its files or the Xbox account name it.
pub const STORE_ID_KEY: &str = "xboxStoreId";

pub fn valid_product_id(id: &str) -> bool {
    id.len() == 12 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The PC product id in an app name. Other Xbox entries use a Windows package family.
pub fn pc_id(app: &str) -> Option<&str> {
    app.strip_prefix("xbox_pc_").filter(|id| valid_product_id(id))
}

/// Only the Linux store's own entries can request an install or launch by
/// product ID. Windows packages and imported metadata may also carry one.
pub fn product_id(meta: &LocalGameMeta) -> Option<&str> {
    let id = meta.extra.get(STORE_ID_KEY)?.as_str()?;
    (meta.runner == "sideload"
        && meta.source == SOURCE
        && meta.launch_kind == LAUNCH_KIND
        && pc_id(&meta.app_name)?.eq_ignore_ascii_case(id)
        && meta.store_game_id.as_deref()?.strip_prefix("pc_")?.eq_ignore_ascii_case(id))
    .then_some(id)
}

/// The streaming client publishes the final container only after all files
/// are written. The old one can still be present during an update.
pub const PC_CONTAINER: &str = ".xodus-streaming.msixvc";
pub const PC_PARTIAL: &str = ".xodus-streaming-tmp.msixvc";

pub fn pc_game_files(dir: &Path) -> bool {
    dir.join(PC_CONTAINER).symlink_metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
        && dir.join(PC_PARTIAL).symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// The tag travels with the files when a removable drive is remounted.
/// A folder name, an inode or a container alone cannot prove ownership.
pub fn pc_marker(dir: &Path, tag: u64) -> PathBuf {
    dir.join(format!(".heronite-xbox-{tag:016x}"))
}

/// Heronite owns the installation record. Both launch and maintenance
/// validate its product ID and location before trusting a game folder.
#[derive(Deserialize, Serialize)]
pub struct PcRecord {
    pub product_id: String,
    pub dir: PathBuf,
    pub reservation: u64,
    pub installed_at: Option<String>,
    /// Package-relative PC entry point, with Windows separators.
    pub executable: Option<String>,
}

impl PcRecord {
    pub fn read(file: &Path, id: &str, installed: bool) -> Result<Option<Self>> {
        let Some(row) = json_store::read::<Option<Self>>(file)? else { return Ok(None) };
        anyhow::ensure!(
            valid_product_id(id)
                && row.product_id.eq_ignore_ascii_case(id)
                && row.installed_at.is_some() == installed
                && row.dir.file_name().and_then(|s| s.to_str()) == Some(id.to_ascii_lowercase().as_str())
                && crate::install_size::walkable(&row.dir, heronite_platform::dirs::home().as_deref()),
            "Invalid Xbox installation"
        );
        Ok(Some(row))
    }

    pub fn owned(&self) -> bool {
        self.dir.symlink_metadata().is_ok_and(|m| m.is_dir())
            && pc_marker(&self.dir, self.reservation).symlink_metadata().is_ok_and(|m| m.is_file())
    }
}

/// In a game's Collection metadata: the minutes Xbox network counted for it
/// (every device, Heronite's sessions included).
pub const MINUTES_KEY: &str = "xboxMinutes";

/// In a game's Collection metadata: when Xbox network last saw it played
/// (RFC 3339).
pub const LAST_PLAYED_KEY: &str = "xboxLastPlayed";

/// In a game's Collection metadata: `{"unlocked", "total", "gamerscore",
/// "totalGamerscore"}` of the Xbox account.
pub const ACHIEVEMENTS_KEY: &str = "xboxAchievements";

/// In a game's Collection metadata: `{"minutes", "xboxMinutes"}`, the play
/// time the user set by hand and the minutes Xbox network had counted then
/// ([`note_playtime_edit`]), so an edit below Xbox's count holds.
pub const PLAYTIME_EDIT_KEY: &str = "xboxPlaytimeEdit";

/// In a game's sideload entry: the package full name its `install_size` was
/// measured for (an update changes it, and the size is measured again).
pub const PACKAGE_KEY: &str = "heroniteXboxPackage";

/// The brand (not translated): the "Library" of a game's details.
pub const NAME: &str = "Xbox";

/// The minutes and the last play the Xbox account counted for a game
/// (its metadata, [`MINUTES_KEY`] / [`LAST_PLAYED_KEY`]); 0 and `None`
/// for games of other sources.
pub fn played(meta: Option<&LocalGameMeta>) -> (u64, Option<String>) {
    let Some(meta) = meta.filter(|m| m.source == SOURCE) else { return (0, None) };
    let mut minutes = meta.extra.get(MINUTES_KEY).and_then(whole_minutes).unwrap_or(0);
    if let Some(edit) = meta.extra.get(PLAYTIME_EDIT_KEY) {
        if let (Some(set), Some(then)) = (edit.get("minutes").and_then(whole_minutes), edit.get("xboxMinutes").and_then(whole_minutes)) {
            minutes = set + minutes.saturating_sub(then);
        }
    }
    let last = meta.extra.get(LAST_PLAYED_KEY).and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_string);
    (minutes, last)
}

fn whole_minutes(v: &serde_json::Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_f64().filter(|m| *m > 0.0).map(|m| m as u64))
}

/// The user set an Xbox game's play time to `minutes` by hand: what Xbox
/// counted until now no longer raises it, only what it counts from now on
/// ([`PLAYTIME_EDIT_KEY`]). Nothing for other games, or before the Xbox
/// account counted anything for it.
pub fn note_playtime_edit(paths: &DataPaths, app_name: &str, minutes: u64) -> Result<()> {
    note_playtime_edits(paths, [(app_name, minutes)])
}

/// [`note_playtime_edit`] for several games, in one write.
pub fn note_playtime_edits<'a>(paths: &DataPaths, edits: impl IntoIterator<Item = (&'a str, u64)>) -> Result<()> {
    let edits: Vec<(&str, u64)> = edits.into_iter().collect();
    if edits.is_empty() {
        return Ok(());
    }
    json_store::update_if_changed::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        for (app_name, minutes) in edits {
            let Some(meta) = file.games.get_mut(app_name).filter(|m| m.source == SOURCE) else { continue };
            match meta.extra.get(MINUTES_KEY).and_then(whole_minutes) {
                Some(xbox) => meta.extra.insert(PLAYTIME_EDIT_KEY.into(), serde_json::json!({"minutes": minutes, "xboxMinutes": xbox})),
                None => meta.extra.remove(PLAYTIME_EDIT_KEY),
            };
        }
        Ok(())
    })
}

/// The later of two play dates (RFC 3339, or the app's own
/// `2026-11-07T12:00:00.000Z`); one that does not read as a date loses.
pub fn later(ours: Option<String>, theirs: Option<String>) -> Option<String> {
    let parse = |s: &str| chrono::DateTime::parse_from_rfc3339(s).ok();
    match (ours, theirs) {
        (Some(a), Some(b)) => match (parse(&a), parse(&b)) {
            (_, None) => Some(a),
            (None, Some(_)) => Some(b),
            (Some(x), Some(y)) if y > x => Some(b),
            _ => Some(a),
        },
        (a, b) => a.or(b),
    }
}

/// When the games were last brought in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastSync {
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub games: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XboxPrefs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<LastSync>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub removed: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub removed_titles: BTreeSet<String>,
    /// When the Xbox account was last read (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_synced: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl XboxPrefs {
    /// A missing or unreadable file: nothing synced yet.
    pub fn load(paths: &DataPaths) -> Self {
        json_store::read(&paths.xbox()).unwrap_or_default()
    }

    pub fn save(&self, paths: &DataPaths) -> Result<()> {
        json_store::write(&paths.xbox(), self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_later_play_and_the_xbox_minutes() {
        let a = Some("2026-01-05T10:00:00.000Z".to_string());
        let b = Some("2026-03-01T08:30:00Z".to_string());
        assert_eq!(later(a.clone(), b.clone()), b);
        assert_eq!(later(b.clone(), a.clone()), b);
        assert_eq!(later(a.clone(), None), a);
        assert_eq!(later(None, b.clone()), b);
        assert_eq!(later(a.clone(), Some("soon".into())), a);
        assert_eq!(later(Some("".into()).filter(|s: &String| !s.is_empty()), b.clone()), b);

        let mut meta = LocalGameMeta { source: SOURCE.into(), ..Default::default() };
        assert_eq!(played(Some(&meta)), (0, None));
        meta.extra.insert(MINUTES_KEY.into(), serde_json::json!(125));
        meta.extra.insert(LAST_PLAYED_KEY.into(), serde_json::json!("2026-03-01T08:30:00Z"));
        assert_eq!(played(Some(&meta)), (125, b.clone()));
        meta.source = "gog".into();
        assert_eq!(played(Some(&meta)), (0, None), "only the Xbox app's games");
    }
}
