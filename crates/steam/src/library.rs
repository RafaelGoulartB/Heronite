use std::collections::{HashMap, HashSet};

use anyhow::{anyhow, bail, Result};
use heronite_data::models::{away_minutes, store_minutes_played, LocalMetaFile, TimestampFile, AWAY_SECONDS_KEY};
use heronite_data::status::PlayedGame;
use heronite_data::steam_owned::{
    separate_store, steamid64, unix_to_iso, FamilyShare, SteamOwnedFile, SteamOwnedGame, SteamSource, FAMILY_KEY,
};
use heronite_data::{json_store, DataPaths, Library};
use heronite_i18n::tr;
use heronite_launch::install_state::steam_sideload_entry;
use heronite_launch::steam::{not_a_game, SteamInstalledGame};
use heronite_shortcuts::steam_client::SteamClient;
use serde_json::{json, Map, Value};

/// What an import did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// Games in the Steam library (after the filters).
    pub owned: usize,
    /// New Steam entries in the Collection, not counting `hidden_added`.
    pub added: usize,
    /// Steam entries whose play time or last played date moved up.
    pub playtime: usize,
    /// Steam entries that went from "Not played" to "Played".
    pub promoted: usize,
    /// Games the Steam Family shares (after the filters).
    pub family: usize,
    /// New Steam entries for games the Steam Family shares (not in `added` nor in `hidden_added`).
    pub family_added: usize,
    /// New Steam entries, the account's or the Family's, for games hidden in Steam: added hidden in the Collection.
    pub hidden_added: usize,
    /// Family entries removed: the game is neither shared nor owned any more.
    pub family_removed: usize,
}

impl ImportReport {
    /// Whether the Collection has to be read again.
    pub fn changed(&self) -> bool {
        self.added > 0
            || self.playtime > 0
            || self.promoted > 0
            || self.family_added > 0
            || self.hidden_added > 0
            || self.family_removed > 0
    }
}

/// What a read of the library found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LibraryRead {
    /// SteamID64 of the player, when the client reports it.
    pub steam_id: Option<String>,
    /// The account's own games.
    pub owned: Vec<SteamOwnedGame>,
    /// Games another member of the Steam Family shares with the account, each with its [`SteamOwnedGame::share`].
    pub family: Vec<SteamOwnedGame>,
}

/// Whether the client has loaded the account's library.
const LOADED: &str = "(typeof appStore.m_bIsInitialized === 'boolean' ? appStore.m_bIsInitialized : appStore.allApps.length > 0)";

/// Whether the client has loaded the account's library yet ([`LOADED`]).
pub fn library_loaded(client: &SteamClient) -> Result<bool> {
    client.eval(LOADED)?.as_bool().ok_or_else(|| anyhow!("the Steam client did not say whether its library is loaded"))
}

pub fn read_library(client: &SteamClient) -> Result<LibraryRead> {
    let script = r#"(async () => {
      if (!LOADED) return null
      const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
      const hidden = (id) => { try { return collectionStore.BIsHidden(id) } catch (e) { return false } }
      const row = (a) => ({
        appId: String(a.appid),
        name: a.display_name ?? '',
        installed: !!a.installed,
        hidden: hidden(a.appid),
        minutes: a.minutes_playtime_forever ?? 0,
        lastPlayed: a.rt_last_time_played ?? 0,
        purchased: a.rt_purchased_time ?? 0,
      })
      const games = appStore.allApps.filter((a) => a.app_type === 1 && !a.BIsShortcut() && !a.BIsDemo())
      const owned = games.filter((a) => a.BIsOwned() && !a.owner_account_id)
      const shared = games.filter((a) => a.visible_in_game_list && !!a.owner_account_id)
      const details = (id) => { try { return appDetailsStore.GetAppDetails(id) } catch (e) { return null } }
      for (const a of shared) if (!details(a.appid)) try { appDetailsStore.RequestAppDetails(a.appid) } catch (e) {}
      for (let i = 0; i < 30 && shared.some((a) => !details(a.appid)); i++) await sleep(100)
      const players = (typeof g_FriendsUIApp === 'object' && g_FriendsUIApp && g_FriendsUIApp.FriendStore) || null
      const names = {}
      // All owners at once: one second at most, however many there are.
      await Promise.all([...new Set(shared.map((a) => a.owner_account_id))].map(async (id) => {
        try {
          const p = players && players.GetPlayer(id)
          for (let i = 0; i < 10 && p && !p.is_ready; i++) await sleep(100)
          names[id] = (p && p.is_ready && p.display_name) || ''
        } catch (e) { names[id] = '' }
      }))
      const me = (typeof App === 'object' && App && App.m_CurrentUser && App.m_CurrentUser.strSteamID) || ''
      return {
        me,
        owned: owned.map(row),
        family: shared.map((a) => {
          const d = details(a.appid)
          return Object.assign(row(a), {
            ownerAccount: a.owner_account_id,
            ownerName: names[a.owner_account_id] ?? '',
            excluded: !!(d && d.bIsExcludedFromSharing),
            lockedBy: (d && d.strLockedBySteamID) || '',
            me,
          })
        }),
      }
    })()"#;
    let value = client.eval(&script.replacen("LOADED", LOADED, 1))?;
    if value.is_null() {
        bail!("{}", tr!("Steam is still loading your library. It is read by itself as soon as Steam has it."));
    }
    let list = |key: &str| value.get(key).and_then(Value::as_array).cloned();
    let owned = list("owned").ok_or_else(|| anyhow!("the Steam client did not return its library"))?;
    Ok(LibraryRead {
        steam_id: value.get("me").and_then(Value::as_str).filter(|id| !id.is_empty()).map(str::to_owned),
        owned: owned.iter().filter_map(game_of).collect(),
        family: list("family").unwrap_or_default().iter().filter_map(shared_game_of).collect(),
    })
}

/// A game of the client's answer, unless it is not a game to play.
fn game_of(g: &Value) -> Option<SteamOwnedGame> {
    let app_id = g.get("appId")?.as_str()?.to_string();
    let name = g.get("name").and_then(Value::as_str).unwrap_or_default().trim().to_string();
    if app_id.is_empty() || name.is_empty() || not_a_game(&name, &app_id) {
        return None;
    }
    Some(SteamOwnedGame {
        app_id,
        name,
        installed: g.get("installed").and_then(Value::as_bool).unwrap_or(false),
        hidden: g.get("hidden").and_then(Value::as_bool).unwrap_or(false),
        playtime_minutes: g.get("minutes").and_then(Value::as_u64).unwrap_or(0),
        last_played: g.get("lastPlayed").and_then(Value::as_i64).filter(|t| *t > 0),
        purchased: g.get("purchased").and_then(Value::as_i64).filter(|t| *t > 0),
        share: None,
        extra: Default::default(),
    })
}

/// A shared game of the client's answer, unless Steam does not share it.
fn shared_game_of(g: &Value) -> Option<SteamOwnedGame> {
    if g.get("excluded").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    let owner = u32::try_from(g.get("ownerAccount").and_then(Value::as_u64)?).ok().filter(|id| *id > 0)?;
    let me = g.get("me").and_then(Value::as_str).unwrap_or_default();
    let locked = g.get("lockedBy").and_then(Value::as_str).unwrap_or_default();
    let mut game = game_of(g)?;
    // It may be the day the owner bought it, not the day this account got it.
    game.purchased = None;
    game.share = Some(FamilyShare {
        owner_id: steamid64(owner),
        owner_name: g.get("ownerName").and_then(Value::as_str).unwrap_or_default().trim().to_string(),
        in_use: held_by_another(locked, me),
    });
    Some(game)
}

/// Whether `locked` (the Steam id holding the family's copy) is someone
/// other than `me`: the id of account 0 (or none) means the copy is free.
fn held_by_another(locked: &str, me: &str) -> bool {
    let locked = locked.trim();
    locked.parse::<u64>().is_ok_and(|id| id & 0xFFFF_FFFF != 0) && locked != me.trim()
}

/// Saves what the client showed as the cached library and joins it to the
/// Collection.
pub fn import(paths: &DataPaths, read: LibraryRead, steam_bin: Option<&str>) -> Result<ImportReport> {
    import_from(paths, read, steam_bin, SteamSource::Client)
}

/// [`import`] of a library read from `source`.
pub fn import_from(paths: &DataPaths, read: LibraryRead, steam_bin: Option<&str>, source: SteamSource) -> Result<ImportReport> {
    let LibraryRead { steam_id, owned, mut family } = read;
    let existing = SteamOwnedFile::read(paths);
    if source == SteamSource::Account && steam_id.is_some() && steam_id == existing.steam_id {
        family.clone_from(&existing.family);
    }
    let owned_ids: HashSet<_> = owned.iter().map(|g| &g.app_id).collect();
    // A game the account owns too is its own, not the family's.
    let family: Vec<SteamOwnedGame> = family.into_iter().filter(|g| g.share.is_some() && !owned_ids.contains(&g.app_id)).collect();
    // Avoid rewriting `steam_owned.json` on periodic 10-minute reads when the
    // library is unchanged; rewriting `updatedAt` alone trips the UI disk
    // watcher and forces an unnecessary full library reload.
    if existing.steam_id != steam_id
        || existing.games != owned
        || existing.family != family
        || existing.source != Some(source)
        || existing.updated_at.is_none()
    {
        json_store::update::<SteamOwnedFile, _>(&paths.steam_owned(), |f| {
            f.steam_id = steam_id;
            f.games = owned.clone();
            f.family = family.clone();
            f.updated_at = Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
            f.source = Some(source);
            Ok(())
        })?;
    }
    let migrate = !existing.store_copies;
    drop(existing);
    let report = import_entries(paths, owned, family, steam_bin, Some(source), migrate)?;
    if migrate {
        mark_store_copies(paths)?;
    }
    Ok(report)
}

/// Older imports skipped games already present in another store. Save their
/// Steam entries before the first view, even when Steam is closed. Never
/// expose a temporary entry that a status edit could turn into a manual game.
pub fn migrate_store_copies(paths: &DataPaths) -> Result<()> {
    let cache = SteamOwnedFile::read(paths);
    if !cache.known() || cache.store_copies {
        return Ok(());
    }
    import_entries(paths, cache.games, vec![], None, None, true)?;
    mark_store_copies(paths)
}

fn mark_store_copies(paths: &DataPaths) -> Result<()> {
    json_store::update::<SteamOwnedFile, _>(&paths.steam_owned(), |f| {
        f.store_copies = true;
        Ok(())
    })
}

/// Find games with a Steam link but no corresponding entry, and which of
/// them to add hidden. Local executables keep their existing Steam link.
fn store_twins(
    paths: &DataPaths,
    gone: &HashSet<String>,
    known: &mut HashSet<String>,
    migrate: bool,
) -> Result<(HashSet<String>, HashSet<String>)> {
    let mut missing = HashSet::new();
    let mut hidden = HashSet::new();
    let lib = Library::load_with(paths, true)?;
    let decisions = heronite_data::copies::CopiesFile::read(paths);
    let mut hide = Vec::new();
    for game in &lib.games {
        if let Some(id) = game.app_name.strip_prefix("steam_").filter(|_| !gone.contains(&game.app_name)) {
            known.insert(id.to_owned());
        }
        if let Some(link) = &game.steam_link {
            if separate_store(&game.runner, game.meta.as_deref()) {
                missing.insert(link.app_id.clone());
                if game.hidden && !decisions.is_apart(&game.key, &format!("sideload_steam_{}", link.app_id)) {
                    hidden.insert(link.app_id.clone());
                }
            } else {
                known.insert(link.app_id.clone());
            }
        }
        // Hiding the former single card also hid its unused Steam entry
        // (#528). Carry that over once, then respect each copy's flag.
        if !migrate || !game.hidden {
            continue;
        }
        let Some(steam) = game.steam_copy_key.as_deref().and_then(|key| lib.get(key)) else { continue };
        if !steam.hidden
            && !steam.favourite
            && steam.playtime_minutes == 0
            && steam.sessions.as_ref().is_none_or(|s| s.is_empty())
            && !decisions.is_apart(&game.key, &steam.key)
        {
            hide.push((steam.app_name.clone(), steam.title.clone(), true));
        }
    }
    heronite_data::config_games::set_hidden(paths, &hide)?;
    Ok((missing, hidden))
}

// With no live source, only backfill missing store twins from the cache.
fn import_entries(
    paths: &DataPaths,
    mut owned: Vec<SteamOwnedGame>,
    family: Vec<SteamOwnedGame>,
    steam_bin: Option<&str>,
    source: Option<SteamSource>,
    migrate: bool,
) -> Result<ImportReport> {
    let owned_ids: HashSet<_> = owned.iter().map(|g| &g.app_id).collect();
    let family_ids: HashSet<_> = family.iter().map(|g| &g.app_id).collect();
    let mut report = ImportReport { owned: owned.len(), family: family.len(), ..Default::default() };
    let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    // Only a full client read can say that sharing has ended. An account
    // read (including a different SteamID) must not delete Family entries.
    let gone: HashSet<String> = metas
        .games
        .values()
        .filter(|_| source == Some(SteamSource::Client))
        .filter(|m| m.launch_kind == "steam-uri" && m.extra.get(FAMILY_KEY) == Some(&Value::Bool(true)))
        .filter(|m| m.steam_app_id.as_ref().is_none_or(|id| !owned_ids.contains(id) && !family_ids.contains(id)))
        .map(|m| m.app_name.clone())
        .collect();
    // An id on a different store's record does not replace a Steam entry.
    let mut known: HashSet<String> = metas
        .games
        .values()
        .filter(|m| !gone.contains(&m.app_name) && !separate_store(&m.runner, Some(m)))
        .filter_map(|m| m.steam_app_id.clone())
        .collect();
    known.extend(heronite_data::removed_games::steam_ids(paths));
    drop(metas);
    let (missing, hidden) = store_twins(paths, &gone, &mut known, migrate)?;
    if source.is_none() {
        let enabled = heronite_data::settings::read_steam_library(paths);
        owned.retain(|g| enabled && missing.contains(&g.app_id) && !known.contains(&g.app_id));
        if owned.is_empty() {
            return Ok(report);
        }
    }
    for game in &mut owned {
        game.hidden |= hidden.contains(&game.app_id);
    }

    let statuses = heronite_data::status::load_statuses(paths).unwrap_or_else(|_| heronite_data::status::default_statuses());
    // A Family game shared again gets back the status it left with: its
    // entry went when sharing ended, the status history stayed.
    let history =
        if family.iter().any(|g| !known.contains(&g.app_id)) { heronite_data::status_history::load(paths) } else { Default::default() };
    let left_with = |g: &SteamOwnedGame| {
        let changes = history.get(&format!("steam_{}", g.app_id))?;
        changes.last().map(|c| c.status.clone()).filter(|id| statuses.iter().any(|s| s.id == *id))
    };
    let entry = |g: &SteamOwnedGame| {
        let status = g
            .share
            .as_ref()
            .and_then(|_| left_with(g))
            .unwrap_or_else(|| heronite_data::status::inferred_status_id(g.playtime_minutes as f64, &statuses));
        let (mut info, mut meta) =
            steam_sideload_entry(&SteamInstalledGame { app_id: g.app_id.clone(), name: g.name.clone() }, steam_bin, &status);
        if !g.installed {
            info.is_installed = false;
            info.install.executable = Some(String::new());
        }
        if g.share.is_some() {
            meta.extra.insert(FAMILY_KEY.into(), Value::Bool(true));
        }
        (info, meta)
    };
    let new_games: Vec<&SteamOwnedGame> = owned.iter().chain(&family).filter(|g| !known.contains(&g.app_id)).collect();
    let new: Vec<_> = new_games.iter().map(|g| entry(g)).collect();
    // Hidden in Steam: hidden here too, from the start.
    let hide: Vec<(String, String, bool)> = new_games
        .iter()
        .zip(&new)
        .filter(|(g, _)| g.hidden)
        .map(|(_, (info, meta))| (meta.app_name.clone(), info.title.clone(), true))
        .collect();
    report.hidden_added = hide.len();
    report.family_added = new_games.iter().filter(|g| g.share.is_some() && !g.hidden).count();
    report.added = new.len() - report.family_added - report.hidden_added;
    report.family_removed = gone.len();
    if !new.is_empty() || !gone.is_empty() {
        // Before the entries: a game is hidden only when its entry is added,
        // so an entry written without its mark would stay shown for good. A
        // mark without its entry is set again by the next read.
        heronite_data::config_games::set_hidden(paths, &hide)?;
        json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
            file.games.retain(|app, _| !gone.contains(app));
            for (_, meta) in &new {
                heronite_data::steam_owned::insert_meta(file, meta);
            }
            Ok(())
        })?;
        json_store::update_value(&paths.sideload_library(), |doc| {
            if !doc.is_object() {
                *doc = Value::Object(Map::new());
            }
            let obj = doc.as_object_mut().expect("object");
            let games = obj.entry("games").or_insert_with(|| Value::Array(Vec::new()));
            if !games.is_array() {
                *games = Value::Array(Vec::new());
            }
            let list = games.as_array_mut().expect("array");
            list.retain(|g| g.get("app_name").and_then(Value::as_str).is_none_or(|app| !gone.contains(app)));
            for (info, _) in &new {
                list.push(serde_json::to_value(info)?);
            }
            Ok(())
        })?;
        if report.added > 0 {
            log::info!("Added {} game(s) from the Steam library to the Collection", report.added);
        }
        if report.family_added > 0 {
            log::info!("Added {} game(s) the Steam Family shares to the Collection", report.family_added);
        }
        if report.hidden_added > 0 {
            log::info!("Added {} game(s) hidden in Steam to the Collection, hidden", report.hidden_added);
        }
        if !gone.is_empty() {
            log::info!("Removed {} Steam Family game(s) that are no longer shared", gone.len());
        }
    }

    // Play time of the Steam entries (new ones included): the account's own
    // time, shared games included.
    let by_app_id: HashMap<&str, &SteamOwnedGame> = owned.iter().chain(&family).map(|g| (g.app_id.as_str(), g)).collect();
    let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let entries: Vec<(String, &SteamOwnedGame)> = metas
        .games
        .values()
        .filter(|m| m.launch_kind == "steam-uri")
        .filter_map(|m| {
            let id = m.steam_app_id.as_deref()?;
            Some((m.app_name.clone(), *by_app_id.get(id)?))
        })
        .collect();
    report.playtime = sync_playtime(paths, &entries)?;
    report.promoted = promote_played(paths, &entries)?;
    if report.promoted > 0 {
        log::info!("Marked {} Steam game(s) as Played: Steam has play time for them", report.promoted);
    }
    Ok(report)
}

pub fn restore(paths: &DataPaths, app_id: &str, title: &str, steam_bin: Option<&str>) -> Result<bool> {
    let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let app_name = format!("steam_{app_id}");
    let present = metas.games.contains_key(&app_name)
        || metas.games.values().any(|m| m.launch_kind == "steam-uri" && m.steam_app_id.as_deref() == Some(app_id));
    if present {
        return Ok(false);
    }
    let cached = SteamOwnedFile::read(paths);
    let owned = cached.owned_or_shared(app_id);
    let statuses = heronite_data::status::load_statuses(paths).unwrap_or_else(|_| heronite_data::status::default_statuses());
    let minutes = owned.map_or(0, |g| g.playtime_minutes);
    let status = heronite_data::status::inferred_status_id(minutes as f64, &statuses);
    let name = owned.map(|g| g.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| title.to_string());
    let (mut info, mut meta) = steam_sideload_entry(&SteamInstalledGame { app_id: app_id.to_string(), name }, steam_bin, &status);
    meta.extra.remove(heronite_data::steam_owned::AUTO_KEY);
    if !owned.is_some_and(|g| g.installed) {
        info.is_installed = false;
        info.install.executable = Some(String::new());
    }
    if owned.is_some_and(|g| g.share.is_some()) {
        meta.extra.insert(FAMILY_KEY.into(), Value::Bool(true));
    }
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        file.games.entry(meta.app_name.clone()).or_insert_with(|| meta.clone());
        Ok(())
    })?;
    json_store::update_value(&paths.sideload_library(), |doc| {
        if !doc.is_object() {
            *doc = Value::Object(Map::new());
        }
        let obj = doc.as_object_mut().expect("object");
        let games = obj.entry("games").or_insert_with(|| Value::Array(Vec::new()));
        if !games.is_array() {
            *games = Value::Array(Vec::new());
        }
        let list = games.as_array_mut().expect("array");
        if !list.iter().any(|g| g.get("app_name").and_then(Value::as_str) == Some(app_name.as_str())) {
            list.push(serde_json::to_value(&info)?);
        }
        Ok(())
    })?;
    if let Some(g) = owned {
        sync_playtime(paths, &[(app_name, g)])?;
    }
    log::info!("Put the Steam entry of {app_id} back in the Collection");
    Ok(true)
}

/// Raises `totalPlayed` / `lastPlayed` of each entry to Steam's when Steam's is ahead.
fn sync_playtime(paths: &DataPaths, entries: &[(String, &SteamOwnedGame)]) -> Result<usize> {
    let current: TimestampFile = json_store::read(&paths.timestamps())?;
    let behind = |app: &str, g: &SteamOwnedGame| {
        let t = current.get(app);
        let total = t.map(|t| t.total_played.get()).unwrap_or(0.0);
        let last = t.and_then(|t| t.last_played.clone()).unwrap_or_default();
        let steam_last = g.last_played.and_then(unix_to_iso).unwrap_or_default();
        let steam_total = store_minutes_played(g.playtime_minutes, t.map_or(0.0, |t| t.away_minutes()));
        (steam_total as f64) > total || (!steam_last.is_empty() && steam_last > last)
    };
    let changed: Vec<&(String, &SteamOwnedGame)> = entries.iter().filter(|(app, g)| behind(app, g)).collect();
    if changed.is_empty() {
        return Ok(0);
    }
    json_store::update_value(&paths.timestamps(), |root| {
        if !root.is_object() {
            *root = Value::Object(Map::new());
        }
        let map = root.as_object_mut().expect("object");
        for (app, g) in &changed {
            let entry = map.entry(app.clone()).or_insert_with(|| json!({"firstPlayed": "", "lastPlayed": "", "totalPlayed": 0}));
            if !entry.is_object() {
                *entry = json!({});
            }
            let total = entry.get("totalPlayed").and_then(Value::as_f64).unwrap_or(0.0);
            // Steam counts a game in the background as played: the time the
            // sessions here left out stays out.
            let steam_total = store_minutes_played(g.playtime_minutes, away_minutes(entry.get(AWAY_SECONDS_KEY)));
            if (steam_total as f64) > total {
                entry["totalPlayed"] = json!(steam_total);
            }
            if let Some(steam_last) = g.last_played.and_then(unix_to_iso) {
                let last = entry.get("lastPlayed").and_then(Value::as_str).unwrap_or("");
                if steam_last.as_str() > last {
                    entry["lastPlayed"] = json!(steam_last);
                }
                let first = entry.get("firstPlayed").and_then(Value::as_str).unwrap_or("");
                if first.is_empty() {
                    entry["firstPlayed"] = json!(steam_last);
                }
            }
        }
        Ok(())
    })?;
    Ok(changed.len())
}

fn promote_played(paths: &DataPaths, entries: &[(String, &SteamOwnedGame)]) -> Result<usize> {
    let games: Vec<PlayedGame> = entries
        .iter()
        .map(|(app, g)| PlayedGame { app_name: app.clone(), minutes: g.playtime_minutes, extras: Default::default() })
        .collect();
    heronite_data::status::promote_played(paths, &games)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::added;
    use std::fs;
    use std::path::PathBuf;

    fn owned(id: &str, name: &str, installed: bool, minutes: u64, last: Option<i64>) -> SteamOwnedGame {
        SteamOwnedGame {
            app_id: id.into(),
            name: name.into(),
            installed,
            playtime_minutes: minutes,
            last_played: last,
            purchased: None,
            share: None,
            hidden: false,
            extra: Default::default(),
        }
    }

    fn import_owned(paths: &DataPaths, games: Vec<SteamOwnedGame>, steam_bin: Option<&str>) -> Result<ImportReport> {
        import(paths, LibraryRead { steam_id: None, owned: games, family: Vec::new() }, steam_bin)
    }

    fn shared(id: &str, name: &str, installed: bool, minutes: u64) -> SteamOwnedGame {
        SteamOwnedGame {
            share: Some(FamilyShare { owner_id: steamid64(1001), owner_name: "Riley".into(), in_use: false }),
            ..owned(id, name, installed, minutes, None)
        }
    }

    fn w(p: PathBuf, s: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }

    #[test]
    fn backfills_skipped_store_copies_once_before_status_edits() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        w(
            paths.legendary_library(),
            r#"{"library":[{"runner":"legendary","app_name":"Salt","title":"Celeste"}],"__timestamp":{"library":"x"}}"#,
        );
        w(
            paths.steam_owned(),
            r#"{"games":[{"appId":"504230","name":"Celeste","installed":true,"playtimeMinutes":90},{"appId":"400","name":"Portal"}],"updatedAt":"x"}"#,
        );
        heronite_data::config_games::add_favourite(&paths, "Salt", "Celeste").unwrap();
        migrate_store_copies(&paths).unwrap();
        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.games.len(), 2, "only the missing twin is backfilled");
        let copies = lib.copies_of("legendary_Salt");
        assert_eq!(copies.len(), 2);
        assert!(copies[0].favourite && copies[0].key == "legendary_Salt");
        assert_eq!(lib.launch_copy("legendary_Salt").unwrap().app_name, "steam_504230");
        heronite_data::status::set_game_status(&paths, "steam_504230", "completed", &Default::default()).unwrap();
        heronite_data::config_games::hide_game(&paths, "Salt", "Celeste").unwrap();
        migrate_store_copies(&paths).unwrap();
        let games = vec![owned("504230", "Celeste", false, 0, None)];
        assert_eq!(import_owned(&paths, games, None).unwrap().added, 0);
        let lib = Library::load(&paths).unwrap();
        let steam = lib.get("sideload_steam_504230").unwrap();
        assert_eq!(steam.status_raw.as_deref(), Some("completed"));
        assert_eq!(steam.steam_launch_id.as_deref(), Some("504230"));
        assert!(lib.get("legendary_Salt").is_none());
    }

    #[test]
    fn cached_twins_respect_steam_opt_out_and_removals() {
        use heronite_data::removed_games::{record, Origin, RemovedGame};
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        w(
            paths.legendary_library(),
            r#"{"library":[{"runner":"legendary","app_name":"ctl","title":"Control"}],"__timestamp":{"library":"x"}}"#,
        );
        w(paths.steam_owned(), r#"{"games":[{"appId":"1","name":"Control"}],"updatedAt":"x"}"#);
        heronite_data::settings::save_read_steam_library(&paths, false).unwrap();
        migrate_store_copies(&paths).unwrap();
        assert!(Library::load(&paths).unwrap().get("sideload_steam_1").is_none());

        heronite_data::settings::save_read_steam_library(&paths, true).unwrap();
        record(&paths, &[RemovedGame { app_name: "steam_1".into(), title: None, origin: Origin::Steam("1".into()) }]).unwrap();
        let games = vec![owned("1", "Control", false, 0, None)];
        assert_eq!(import_owned(&paths, games, None).unwrap().added, 0);
        assert!(Library::load(&paths).unwrap().get("sideload_steam_1").is_none());
    }

    #[test]
    fn formerly_hidden_store_cards_stay_hidden_including_after_steam_playtime_sync() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        w(
            paths.legendary_library(),
            r#"{"library":[{"runner":"legendary","app_name":"ctl","title":"Control"},
                          {"runner":"legendary","app_name":"hds","title":"Hades"}],"__timestamp":{"library":"x"}}"#,
        );
        w(paths.sideload_library(), r#"{"games":[{"runner":"sideload","app_name":"steam_2","title":"Hades"}]}"#);
        w(
            paths.local_meta(),
            r#"{"games":{"steam_2":{"appName":"steam_2","runner":"sideload","launchKind":"steam-uri","steamAppId":"2","heroniteSteamAuto":true}}}"#,
        );
        w(paths.store_config(), r#"{"games":{"hidden":[{"appName":"ctl","title":"Control"},{"appName":"hds","title":"Hades"}]}}"#);
        w(
            paths.steam_owned(),
            r#"{"games":[{"appId":"1","name":"Control","playtimeMinutes":90},{"appId":"2","name":"Hades"}],"updatedAt":"x"}"#,
        );
        migrate_store_copies(&paths).unwrap();
        assert!(Library::load(&paths).unwrap().games.is_empty());
        let lib = Library::load_with(&paths, true).unwrap();
        assert_eq!(lib.games.len(), 4);
        assert!(lib.games.iter().all(|g| g.hidden));
        assert_eq!(lib.get("sideload_steam_1").unwrap().playtime_minutes, 90);

        heronite_data::config_games::unhide_game(&paths, "steam_2").unwrap();
        migrate_store_copies(&paths).unwrap();
        let games = vec![owned("1", "Control", false, 120, None), owned("2", "Hades", false, 0, None)];
        import_owned(&paths, games, None).unwrap();
        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.games.len(), 1);
        assert_eq!(lib.games[0].app_name, "steam_2");
    }

    #[test]
    fn imports_one_steam_entry_even_when_epic_already_has_the_game() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        w(
            paths.legendary_library(),
            r#"{"library":[{"runner":"legendary","app_name":"ctl","title":"Control","install":{}}],"__timestamp":{"library":"x"}}"#,
        );
        w(
            paths.sideload_library(),
            r#"{"games":[{"runner":"sideload","app_name":"steam_620","title":"Portal 2","is_installed":true,"install":{}}]}"#,
        );
        w(
            paths.local_meta(),
            r#"{"games":{"steam_620":{"appName":"steam_620","runner":"sideload","launchKind":"steam-uri","steamAppId":"620","title":"Portal 2"}}}"#,
        );
        w(
            paths.timestamps(),
            r#"{"steam_620":{"firstPlayed":"2016-01-01T00:00:00.000Z","lastPlayed":"2016-01-01T00:00:00.000Z","totalPlayed":90,"x":1}}"#,
        );
        let games = vec![
            owned("620", "Portal 2", true, 60, Some(1_499_373_907)),
            owned("870780", "Control", false, 0, None),
            owned("400", "Portal", false, 30, Some(1_400_000_000)),
            owned("10", "Counter-Strike", true, 0, None),
        ];
        let report = import_owned(&paths, games.clone(), Some("/usr/bin/steam")).unwrap();
        assert_eq!(report, ImportReport { owned: 4, added: 3, playtime: 2, promoted: 1, ..Default::default() });

        let lib = Library::load(&paths).unwrap();
        let keys: Vec<_> = lib.games.iter().map(|g| g.key.as_str()).collect();
        assert_eq!(keys, ["sideload_steam_620", "sideload_steam_870780", "sideload_steam_400", "sideload_steam_10", "legendary_ctl"]);
        let portal = lib.get("sideload_steam_400").unwrap();
        assert!(!portal.installed);
        assert_eq!(portal.steam_launch_id.as_deref(), Some("400"));
        assert_eq!(portal.playtime_minutes, 30);
        assert!(lib.get("sideload_steam_10").unwrap().installed);
        let copies = lib.copies.get("legendary_ctl").unwrap();
        assert_eq!(copies.members, ["legendary_ctl", "sideload_steam_870780"]);
        heronite_data::copies::unlink(&paths, &copies.members).unwrap();
        let t: Value = json_store::read_value(&paths.timestamps()).unwrap();
        assert_eq!(t["steam_620"]["totalPlayed"], 90);
        assert_eq!(t["steam_620"]["lastPlayed"], "2017-07-06T20:45:07.000Z");
        assert_eq!(t["steam_620"]["firstPlayed"], "2016-01-01T00:00:00.000Z");
        assert_eq!(t["steam_400"]["totalPlayed"], 30);
        assert_eq!(t["steam_620"]["x"], 1);

        assert_eq!(import_owned(&paths, games, Some("/usr/bin/steam")).unwrap(), ImportReport { owned: 4, ..Default::default() });
        let lib = Library::load(&paths).unwrap();
        assert!(lib.copies.get("legendary_ctl").is_none());
        assert_eq!(lib.games.len(), 5);
    }

    fn client(loaded: bool) -> (heronite_testing::fake_steam::FakeSteam, SteamClient) {
        let fake = heronite_testing::fake_steam::start(Box::new(move |expr: &str| {
            if expr == LOADED {
                json!(loaded)
            } else if !loaded {
                Value::Null
            } else {
                json!({
                    "owned": [
                        {"appId": "620", "name": "Portal 2", "installed": true, "minutes": 125, "lastPlayed": 1_499_373_907,
                         "purchased": 1_303_207_200},
                        {"appId": "220", "name": "Half-Life 2", "installed": false, "minutes": 0, "lastPlayed": 0,
                         "purchased": 1_100_599_200},
                        {"appId": "240", "name": "Counter-Strike: Source", "installed": false, "minutes": 5, "lastPlayed": 1_499_373_907,
                         "purchased": 0}
                    ],
                    "family": [
                        {"appId": "400", "name": "Portal", "installed": false, "minutes": 30, "lastPlayed": 1_499_373_907,
                         "purchased": 1_192_017_600,
                         "ownerAccount": 1001, "ownerName": "Riley", "excluded": false, "lockedBy": "76561197960265728", "me": ME},
                        {"appId": "500", "name": "Left 4 Dead", "installed": true, "minutes": 0, "lastPlayed": 0,
                         "ownerAccount": 1002, "ownerName": "", "excluded": false, "lockedBy": "76561197960266730", "me": ME},
                        {"appId": "550", "name": "Left 4 Dead 2", "installed": false, "minutes": 0, "lastPlayed": 0,
                         "ownerAccount": 1001, "ownerName": "Riley", "excluded": true, "lockedBy": "", "me": ME},
                        {"appId": "70", "name": "Half-Life", "installed": false, "minutes": 0, "lastPlayed": 0,
                         "ownerAccount": 1001, "ownerName": "Riley", "excluded": false, "lockedBy": ME, "me": ME},
                        {"appId": "80", "name": "No Owner", "installed": false, "minutes": 0, "lastPlayed": 0, "ownerAccount": 0}
                    ]
                })
            }
        }));
        let client = SteamClient::new(fake.addr.clone());
        (fake, client)
    }

    #[test]
    fn a_library_still_loading_is_not_read_as_empty() {
        let (fake, client) = client(false);
        assert!(!library_loaded(&client).unwrap());
        let err = read_library(&client).unwrap_err().to_string();
        assert!(err.contains("still loading"), "{err}");
        let exprs = fake.expressions.lock().unwrap();
        assert!(exprs.last().unwrap().contains(&format!("if (!{LOADED}) return null")), "{}", exprs.last().unwrap());
    }

    #[test]
    fn the_day_a_game_was_bought_is_its_date_added() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        // An earlier version imported Portal 2 without its purchase time and dated it that day.
        import_owned(&paths, vec![owned("620", "Portal 2", true, 125, Some(1_499_373_907))], None).unwrap();
        added::set(&paths, &[("sideload_steam_620".into(), "2026-12-20".into())]).unwrap();

        let (fake, client) = client(true);
        import(&paths, read_library(&client).unwrap(), None).unwrap();
        assert!(fake.expressions.lock().unwrap().last().unwrap().contains("rt_purchased_time"));
        assert_eq!(SteamOwnedFile::read(&paths).shared("400").unwrap().purchased, None);
        let dates = added::sync(&paths, &Library::load(&paths).unwrap().games);
        assert_eq!(dates["sideload_steam_620"], "2011-04-19", "the day of the import gives way");
        assert_eq!(dates["sideload_steam_220"], "2004-11-16", "a new entry, never played");
        assert_eq!(dates["sideload_steam_240"], "2017-07-06", "no purchase time: the first play");
        assert_eq!(dates["sideload_steam_400"], "2017-07-06", "shared: the first play");
        assert_eq!(added::load(&paths), dates);
    }

    const ME: &str = "76561197960266729";

    fn family_meta(paths: &DataPaths, app: &str) -> Option<Value> {
        let doc = json_store::read_value(&paths.local_meta()).unwrap();
        doc["games"].get(app).cloned()
    }

    #[test]
    fn family_games_join_apart_and_leave_when_sharing_ends() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        w(
            paths.legendary_library(),
            r#"{"library":[{"runner":"legendary","app_name":"ctl","title":"Control","install":{}}],"__timestamp":{"library":"x"}}"#,
        );
        let read = LibraryRead {
            steam_id: None,
            owned: vec![owned("620", "Portal 2", true, 60, None)],
            family: vec![
                shared("400", "Portal", false, 90),
                shared("620", "Portal 2", true, 0),
                shared("870780", "Control", false, 0),
                shared("10", "Counter-Strike", true, 0),
            ],
        };
        let report = import(&paths, read.clone(), None).unwrap();
        assert_eq!((report.owned, report.added, report.family, report.family_added, report.family_removed), (1, 1, 3, 3, 0));
        let file = SteamOwnedFile::read(&paths);
        assert_eq!(file.family.iter().map(|g| g.app_id.as_str()).collect::<Vec<_>>(), ["400", "870780", "10"]);
        assert_eq!(family_meta(&paths, "steam_400").unwrap()[FAMILY_KEY], true);
        assert_eq!(family_meta(&paths, "steam_620").unwrap().get(FAMILY_KEY), None);

        let lib = Library::load(&paths).unwrap();
        let portal = lib.get("sideload_steam_400").unwrap();
        assert_eq!(portal.family.as_ref().map(|f| f.owner()), Some("Riley"));
        assert_eq!(portal.source_label, heronite_data::library::FAMILY_LABEL);
        assert_eq!(portal.steam_launch_id.as_deref(), Some("400"));
        assert_eq!(portal.playtime_minutes, 90, "the account's own time on a shared game");
        assert!(lib.get("sideload_steam_10").unwrap().installed);
        assert_eq!(lib.get("sideload_steam_620").unwrap().family, None);
        let control = lib.get("legendary_ctl").unwrap();
        assert_eq!((control.family.as_ref(), control.steam_link.as_ref()), (None, None));
        assert!(lib.get("sideload_steam_870780").is_some_and(|g| g.family.is_some()));

        assert!(!import(&paths, read, None).unwrap().changed());

        heronite_data::status::set_game_status(&paths, "steam_400", "beaten", &Default::default()).unwrap();
        let read = LibraryRead {
            steam_id: None,
            owned: vec![owned("620", "Portal 2", true, 60, None), owned("10", "Counter-Strike", true, 5, None)],
            family: vec![shared("870780", "Control", false, 0)],
        };
        let report = import(&paths, read, None).unwrap();
        assert_eq!((report.added, report.family_added, report.family_removed), (0, 0, 1));
        let lib = Library::load(&paths).unwrap();
        assert!(lib.get("sideload_steam_400").is_none());
        let sideload = json_store::read_value(&paths.sideload_library()).unwrap();
        assert!(!sideload["games"].as_array().unwrap().iter().any(|g| g["app_name"] == "steam_400"));
        assert_eq!(lib.get("sideload_steam_10").unwrap().family, None, "bought: the account's own now");
        let t: Value = json_store::read_value(&paths.timestamps()).unwrap();
        assert_eq!(t["steam_400"]["totalPlayed"], 90);

        let read = LibraryRead {
            steam_id: None,
            owned: vec![owned("620", "Portal 2", true, 60, None)],
            family: vec![shared("400", "Portal", false, 90)],
        };
        let report = import(&paths, read, None).unwrap();
        assert_eq!(report.family_added, 1);
        assert_eq!(report.family_removed, 2);
        let lib = Library::load(&paths).unwrap();
        let portal = lib.get("sideload_steam_400").unwrap();
        assert_eq!((portal.playtime_minutes, portal.status_id.as_str()), (90, "beaten"));
        let read = LibraryRead { steam_id: None, owned: Vec::new(), family: vec![shared("870780", "Control", false, 0)] };
        import(&paths, read, None).unwrap();
        assert_eq!(Library::load(&paths).unwrap().get("sideload_steam_870780").unwrap().status_id, "not-played");
    }

    #[test]
    fn unchanged_reimport_rewrites_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let portal = SteamOwnedGame { purchased: Some(1_303_207_200), ..owned("620", "Portal 2", true, 60, None) };
        let read = LibraryRead { steam_id: None, owned: vec![portal], family: Vec::new() };
        let import_and_date = || {
            let report = import(&paths, read.clone(), None).unwrap();
            added::sync(&paths, &Library::load(&paths).unwrap().games);
            let files = [paths.steam_owned(), paths.sideload_library(), paths.local_meta(), paths.timestamps(), paths.added()];
            (report, files.map(|f| json_store::mtime(&f).unwrap_or_else(|| panic!("{}", f.display()))))
        };
        let (_, first) = import_and_date();
        std::thread::sleep(std::time::Duration::from_millis(25));
        let (report, second) = import_and_date();
        assert!(!report.changed());
        assert_eq!(second, first, "no-op sync must not trip disk watchers");
    }
}
