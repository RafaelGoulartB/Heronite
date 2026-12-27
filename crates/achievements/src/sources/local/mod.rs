//! Game files. These sources only read existing saves. The game's
//! definitions and the player's progress are often in different folders.

pub mod gbe;
mod ini;
pub mod locate;

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use heronite_launch::probe::SystemProbe;
use heronite_launch::settings::{load_game_settings, GlobalSettings};

use self::gbe::Earned;
use self::locate::{Located, Places};
use super::steam::{self, web};
use super::{Ctx, Fetch};
use crate::model::{AchievementSet, LocalPin, Progress, Source};
use crate::target::LocalTarget;

const FILE_BYTES: u64 = 16 * 1024 * 1024;

fn timestamp(n: i64) -> Option<DateTime<Utc>> {
    match n {
        ..=0 => None,
        10_000_000_000.. => DateTime::from_timestamp_millis(n),
        _ => DateTime::from_timestamp(n, 0),
    }
}

fn read_file(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > max {
        return Err("not a regular file or too large".into());
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > max {
        return Err("file grew past the size limit".into());
    }
    Ok(bytes)
}

pub fn places(ctx: &Ctx, target: &LocalTarget) -> Places {
    let settings = load_game_settings(ctx.paths, &target.app_name, &GlobalSettings::load(ctx.paths), &SystemProbe);
    let mut places = Places { roots: locate::native_roots(), ..Default::default() };
    if cfg!(windows) {
        places.public_documents = std::env::var_os("PUBLIC").map(|p| PathBuf::from(p).join("Documents"));
    } else {
        let prefix = target.launcher_prefix.clone().unwrap_or_else(|| PathBuf::from(&settings.wine_prefix));
        if prefix.is_absolute() {
            locate::add_prefix(&mut places, &prefix);
        }
    }
    places.env_app_id =
        settings.env_options.iter().filter(|(k, _)| k == "SteamAppId" || k == "SteamGameId").find_map(|(_, v)| locate::app_id(v));
    places.gse_saves = settings
        .env_options
        .iter()
        .find(|(k, _)| k == "GseSavePath")
        .map(|(_, v)| PathBuf::from(v))
        .or_else(|| std::env::var_os("GseSavePath").map(PathBuf::from))
        .filter(|p| p.is_absolute());
    places
}

/// The result of the last read, for this PC only. Paths and diagnostics
/// never go into the achievements index, extension API or a Steam request.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub found: Located,
    pub issue: Option<Issue>,
    pub cached_list: bool,
    pub unmatched: usize,
    /// A change of profile failed. Keep the last working copy on disk and
    /// show the error only while the user is looking at these inputs.
    pub unsaved: Option<LocalPin>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Issue {
    Disabled,
    MissingId,
    AppIdChanged,
    FolderUnavailable,
    NoFiles,
    InvalidState,
    ListAsSave,
    InvalidSchema,
    NoSteamList,
    NoMatch,
    SaveFailed,
}

pub fn fetch(ctx: &Ctx, target: &LocalTarget) -> Fetch {
    scan(ctx, target, None, false).0
}

pub(crate) fn scan(ctx: &Ctx, target: &LocalTarget, previous: Option<&AchievementSet>, live: bool) -> (Fetch, Report) {
    if target.pin.as_ref().is_some_and(|p| p.off) {
        return (Fetch::None, Report { issue: Some(Issue::Disabled), ..Report::default() });
    }
    let found = locate::locate(target, &places(ctx, target));
    let mut report = Report { found, ..Default::default() };
    let folder = target.pin.as_ref().and_then(|pin| pin.folder.as_deref());
    let result = if folder.is_some_and(|p| !p.is_absolute() || std::fs::read_dir(p).is_err()) {
        Err((Issue::FolderUnavailable, None))
    } else {
        read(ctx, &mut report, previous, live)
    };
    match result {
        Ok(set) => (Fetch::Set(set), report),
        Err((issue, error)) => {
            report.issue = Some(issue);
            (error.map_or(Fetch::None, Fetch::Failed), report)
        }
    }
}

fn state_of(file: &Path) -> Result<HashMap<String, Earned>, String> {
    let bytes = read_file(file, FILE_BYTES)?;
    if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("ini")) {
        ini::parse_state(&bytes)
    } else {
        gbe::parse_state(&bytes)
    }
}

/// Reuse the last complete list for live checks and when Steam is offline.
/// Never reuse another game's names, even if its achievement IDs overlap.
fn read(ctx: &Ctx, report: &mut Report, previous: Option<&AchievementSet>, live: bool) -> Result<AchievementSet, (Issue, Option<String>)> {
    let found = &report.found;
    if found.schema.is_some() && found.state == found.schema {
        return Err((Issue::ListAsSave, None));
    }
    let Some((app_id, from)) = &found.app_id else { return Err((Issue::MissingId, None)) };
    // An automatic match can change after an update or a new store link.
    // Protect partial counters too, including before the first unlock.
    if let Some(old) = previous.filter(|s| s.achievements.iter().any(|a| a.unlocked || a.progress.is_some_and(|p| p.current > 0))) {
        if *from != locate::AppIdFrom::Pin && old.external_id != *app_id {
            return Err((Issue::AppIdChanged, None));
        }
        // The definitions alone cannot tell us that a counter reset.
        if found.state.is_none() {
            return Err((Issue::NoFiles, None));
        }
    }
    if found.state.is_none() && found.schema.is_none() {
        return Err((Issue::NoFiles, None));
    }
    // Try older candidates only within the chosen scope. Bound the
    // number of files parsed, even in a prefix with many users.
    let mut saves = found.state.iter().chain(&found.alternatives).take(8).map(|file| (file, state_of(file)));
    let mut state = match saves.next() {
        None => None,
        Some((file, Ok(state))) => Some((file, state)),
        Some((file, Err(e))) => Some(
            saves.find_map(|(p, s)| Some((p, s.ok()?))).ok_or_else(|| (Issue::InvalidState, Some(format!("{}: {e}", file.display()))))?,
        ),
    };
    let previous = previous.filter(|set| set.external_id == *app_id && !set.achievements.is_empty());
    let mut set = if let Some(file) = &found.schema {
        let (schema, rarity) = read_file(file, FILE_BYTES)
            .and_then(|b| gbe::parse_schema(&b, ctx.lang, file.parent().unwrap_or(Path::new(""))))
            .map_err(|e| (Issue::InvalidSchema, Some(format!("{}: {e}", file.display()))))?;
        if schema.entries.is_empty() {
            return Err((Issue::InvalidSchema, Some(format!("{}: empty list", file.display()))));
        }
        let rarity = if !rarity.is_empty() {
            rarity
        } else if live {
            previous.into_iter().flat_map(|set| &set.achievements).filter_map(|a| Some((a.id.clone(), a.rarity?))).collect()
        } else {
            web::rarity(ctx.http, steam::API_BASE, app_id)
        };
        steam::build(Source::Local, app_id, &schema, None, &rarity, steam::CDN_BASE)
    } else {
        let list = if live && previous.is_some() { Ok(None) } else { steam::schema_of(ctx, app_id) };
        match (list, previous) {
            (Ok(Some(schema)), _) => {
                let rarity = web::rarity(ctx.http, steam::API_BASE, app_id);
                steam::build(Source::Local, app_id, &schema, None, &rarity, steam::CDN_BASE)
            }
            (_, Some(old)) => {
                report.cached_list = true;
                let mut set = old.clone();
                set.fetched_at = Utc::now();
                // Reuse the definitions only. A manual scan can point at a
                // different player's save. The usual merge restores history
                // only when we are still reading the same profile.
                for a in &mut set.achievements {
                    a.unlocked = false;
                    a.unlocked_at = None;
                    a.noticed_at = None;
                    a.progress = None;
                }
                set
            }
            (result, None) => return Err((Issue::NoSteamList, Some(result.err().unwrap_or_else(|| "no Steam list".into())))),
        }
    };
    if !report.cached_list {
        set.lang = Some(ctx.lang.to_string());
    }
    while let Some((file, progress)) = state {
        let (unmatched, matched) = apply_state(&mut set, &progress);
        if progress.is_empty() || matched != 0 {
            report.unmatched = unmatched;
            report.found.state = Some(file.clone());
            break;
        }
        state = saves.find_map(|(p, s)| Some((p, s.ok()?)));
        if state.is_none() {
            return Err((Issue::NoMatch, Some("no achievement IDs match the list".into())));
        }
    }
    Ok(set)
}

/// Some saves contain two spellings of the same ID. A locked twin must
/// never hide an unlock. Prefer the earliest known unlock time.
fn apply_state(set: &mut AchievementSet, state: &HashMap<String, Earned>) -> (usize, usize) {
    let mut exact = HashMap::new();
    let mut unique = HashMap::new();
    for (i, a) in set.achievements.iter().enumerate() {
        exact.insert(a.id.as_str(), i);
        unique.entry(a.id.to_ascii_lowercase()).and_modify(|index| *index = None).or_insert(Some(i));
    }
    let mut resolved = HashMap::new();
    let mut unmatched = 0;
    for (id, entry) in state {
        let index = exact.get(id.as_str()).copied().or_else(|| unique.get(&id.to_ascii_lowercase()).copied().flatten());
        let Some(index) = index else {
            unmatched += 1;
            continue;
        };
        let preferred = |e: &Earned| (!e.earned, e.at.is_none(), e.at, std::cmp::Reverse(e.progress));
        let selected = resolved.entry(index).or_insert(entry);
        if preferred(entry) < preferred(selected) {
            *selected = entry;
        }
    }
    let matched = resolved.len();
    for (index, e) in resolved {
        let a = &mut set.achievements[index];
        a.unlocked = e.earned;
        a.unlocked_at = e.at;
        if let Some((current, max)) = e.progress {
            a.progress = Some(Progress { current: if e.earned { max } else { current }, max });
        } else if let Some(p) = &mut a.progress {
            if e.earned {
                p.current = p.max;
            }
        }
    }
    (unmatched, matched)
}

#[cfg(test)]
mod tests;
