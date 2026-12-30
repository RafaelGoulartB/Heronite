//! Only a reference to the key belongs in a backup. The key is shared by the
//! library and achievements, and never needs to be read on the UI thread.

use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use heronite_data::DataPaths;
use heronite_platform::secret;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const SERVICE: &str = "heronite-steam";

#[derive(Default)]
struct Cache {
    key: Option<String>,
    unavailable: Option<(Instant, io::ErrorKind)>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteamWeb {
    pub steam_id: String,
    /// Switching back to this PC keeps the key available for achievements.
    pub library: bool,
    slot: i64,
    #[serde(skip)]
    cached: Arc<Mutex<Cache>>,
}

impl SteamWeb {
    fn name(paths: &DataPaths, slot: i64) -> String {
        // A restored copy must never replace or delete the original profile's key.
        let profile = Sha256::digest(paths.root.as_os_str().as_encoded_bytes());
        format!("web-api-{profile:x}-{slot}")
    }

    /// Do not query an unavailable keyring for every game in an achievement refresh.
    /// A manual sync can ask the user to unlock it. Expire failures before the
    /// library's ten-minute refresh interval, including time spent on a timeout.
    pub fn key(&self, paths: &DataPaths, interactive: bool) -> io::Result<Option<String>> {
        let mut cache = self.cached.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = &cache.key {
            return Ok(Some(key.clone()));
        }
        if let Some((when, kind)) = cache.unavailable {
            if !interactive && when.elapsed() < Duration::from_secs(9 * 60) {
                return if kind == io::ErrorKind::NotFound { Ok(None) } else { Err(kind.into()) };
            }
        }
        let load = if interactive { secret::load_secret } else { secret::unattended::load_secret };
        let loaded = load(SERVICE, &Self::name(paths, self.slot))
            .map(|value| value.and_then(|bytes| String::from_utf8(bytes).ok()).filter(|s| !s.is_empty()));
        match &loaded {
            Ok(Some(key)) => cache.key = Some(key.clone()),
            Ok(None) => cache.unavailable = Some((Instant::now(), io::ErrorKind::NotFound)),
            // The portal becomes available as soon as a manual read opens it.
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => cache.unavailable = Some((Instant::now(), e.kind())),
        }
        loaded
    }

    #[cfg(test)]
    pub(crate) fn fixture(steam_id: &str, key: &str) -> Self {
        Self {
            steam_id: steam_id.into(),
            library: true,
            slot: 1,
            cached: Arc::new(Mutex::new(Cache { key: Some(key.into()), ..Default::default() })),
        }
    }

    /// Called only after Steam has accepted the credentials. Use a new slot so a
    /// failed save leaves both the previous source and its key usable.
    pub fn connect(paths: &DataPaths, steam_id: String, key: String) -> Result<Self> {
        let next =
            Self { steam_id, library: true, slot: chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default(), cached: Arc::default() };
        let name = Self::name(paths, next.slot);
        secret::store_secret(SERVICE, &name, key.as_bytes())?;
        next.cached.lock().unwrap_or_else(|e| e.into_inner()).key = Some(key);
        if let Err(error) = next.save(paths) {
            let _ = secret::unattended::delete_secret(SERVICE, &name);
            return Err(error);
        }
        if !Self::clean_retired(paths) {
            log::warn!("Steam: keyring cleanup will be retried when next connected");
        }
        Ok(next)
    }

    /// Reselecting a saved account only changes the preference, never the keyring.
    pub fn select_library(mut self, paths: &DataPaths, web: bool) -> Result<Self> {
        self.library = web;
        self.save(paths)?;
        Ok(self)
    }

    fn save(&self, paths: &DataPaths) -> Result<()> {
        super::update(paths, |a| {
            a.steam_web_api_key = None;
            if let Some(old) = a.steam_web.replace(self.clone()).filter(|old| old.slot != self.slot) {
                a.retired_steam_keys.push(old.slot);
            }
        })?;
        Ok(())
    }

    /// Forget the reference even if the keyring is locked. The caller reports
    /// when physical deletion needs to be retried.
    pub fn forget(&self, paths: &DataPaths) -> Result<bool> {
        anyhow::ensure!(!self.library, "the library still uses the key");
        super::update(paths, |a| {
            if let Some(old) = a.steam_web.take() {
                a.retired_steam_keys.push(old.slot);
            }
        })?;
        Ok(Self::clean_retired(paths))
    }

    fn clean_retired(paths: &DataPaths) -> bool {
        let accounts = super::read(paths);
        for slot in accounts.retired_steam_keys {
            if accounts.steam_web.as_ref().is_none_or(|current| current.slot != slot)
                && secret::unattended::delete_secret(SERVICE, &Self::name(paths, slot)).is_err()
            {
                return false;
            }
            if super::update(paths, |a| a.retired_steam_keys.retain(|&id| id != slot)).is_err() {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{read, update, RetroAccount};

    #[test]
    fn automatic_reads_remember_a_locked_or_missing_key_without_another_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let profile = SteamWeb::fixture("76561197960287930", "example");
        for kind in [io::ErrorKind::PermissionDenied, io::ErrorKind::NotFound] {
            *profile.cached.lock().unwrap() = Cache { key: None, unavailable: Some((Instant::now(), kind)) };
            if kind == io::ErrorKind::NotFound {
                assert!(profile.key(&paths, false).unwrap().is_none());
            } else {
                assert_eq!(profile.key(&paths, false).unwrap_err().kind(), kind);
            }
        }
    }

    #[test]
    fn choosing_a_source_keeps_the_key_out_of_backups_and_other_accounts_intact() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        update(&paths, |a| {
            a.steam_web_api_key = Some("original".into());
            a.retro_achievements = Some(RetroAccount { username: "me".into(), ..Default::default() });
        })
        .unwrap();
        let profile = SteamWeb::fixture("76561197960287930", "protected");
        profile.save(&paths).unwrap();
        let disk = std::fs::read_to_string(paths.achievement_accounts()).unwrap();
        assert!(!disk.contains("protected") && !disk.contains("original"));
        let loaded = read(&paths);
        assert!(loaded.steam_web.as_ref().unwrap().library);
        assert_eq!(loaded.retro_achievements.unwrap().username, "me");
        assert_ne!(SteamWeb::name(&paths, 1), SteamWeb::name(&DataPaths::at(dir.path().join("copy")), 1));
        let local = profile.select_library(&paths, false).unwrap();
        assert!(!read(&paths).steam_web.unwrap().library);
        assert_eq!(local.key(&paths, false).unwrap().as_deref(), Some("protected"));
        let active = local.select_library(&paths, true).unwrap();
        assert_eq!(active.slot, 1);
        assert!(read(&paths).steam_web.unwrap().library);
        assert!(active.forget(&paths).is_err());
    }
}
