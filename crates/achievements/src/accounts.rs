//! What the sources without a store sign-in need: the RetroAchievements
//! account (the token its login gives, never the password) and an optional
//! Steam Web API key.

mod steam;
pub use steam::SteamWeb;

use anyhow::Result;
use heronite_data::paths::DataPaths;
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Accounts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retro_achievements: Option<RetroAccount>,
    /// Lets Steam games never played on this PC be read through the Web API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_web_api_key: Option<String>,
    /// The shared key moves into protected storage when the library is connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_web: Option<SteamWeb>,
    /// Retry removing retired keyring items when the keyring is available again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retired_steam_keys: Vec<i64>,
}

impl Accounts {
    /// May open the system keyring. Call on a worker thread.
    pub fn steam_key(&self, paths: &DataPaths) -> Option<String> {
        match &self.steam_web {
            Some(web) => web.key(paths, false).ok().flatten(),
            None => self.steam_web_api_key.clone().filter(|k| !k.is_empty()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetroAccount {
    pub username: String,
    /// The token of the login (`dorequest.php?r=login2`), the one emulators
    /// keep too: it reads the user's progress and signs the emulators in.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
    /// Optional: the read-only Web API key of retroachievements.org →
    /// Settings → Keys, which adds the unlock times of past unlocks.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key: String,
}

impl RetroAccount {
    /// It can read the user's progress.
    pub fn usable(&self) -> bool {
        !self.username.is_empty() && (!self.token.is_empty() || !self.api_key.is_empty())
    }
}

pub fn read(paths: &DataPaths) -> Accounts {
    heronite_data::json_store::read(&paths.achievement_accounts()).unwrap_or_default()
}

/// Replaces the file, readable by the user only.
pub fn write(paths: &DataPaths, accounts: &Accounts) -> Result<()> {
    let file = paths.achievement_accounts();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let bytes = heronite_data::json_store::to_electron_store_bytes(accounts)?;
    heronite_data::temps::write_atomic(&file, &bytes, Some(0o600))?;
    Ok(())
}

/// Read-modify-write of the file.
pub fn update(paths: &DataPaths, f: impl FnOnce(&mut Accounts)) -> Result<Accounts> {
    // Steam and RetroAchievements can finish saving on different workers.
    static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let mut accounts = heronite_data::json_store::read(&paths.achievement_accounts())?;
    f(&mut accounts);
    write(paths, &accounts)?;
    Ok(accounts)
}
