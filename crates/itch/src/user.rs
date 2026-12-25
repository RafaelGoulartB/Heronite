use std::fs::{self, File, OpenOptions};

use anyhow::{Context, Result};
use heronite_data::DataPaths;
use heronite_i18n::tr;
use serde_json::{json, Value};

use crate::butler::{Butler, Daemon};
use crate::db::{self, Account};
use crate::library;

/// Where the user makes an API key.
pub const KEYS_URL: &str = "https://itch.io/user/settings/api-keys";

/// Whether an account is signed in. Reads the database, runs nothing.
pub fn is_logged_in(paths: &DataPaths) -> bool {
    db::account(paths).is_some()
}

/// The signed-in account.
pub fn account(paths: &DataPaths) -> Option<Account> {
    db::account(paths)
}

/// The key as pasted: trimmed, without the quotes or `Bearer ` a copy can carry.
fn clean_key(text: &str) -> String {
    let key = text.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    key.strip_prefix("Bearer ").unwrap_or(key).trim().to_string()
}

/// Serializes Butler calls that write or select a profile, even across Heronite instances.
pub(crate) fn profile_lock(paths: &DataPaths) -> Result<File> {
    let path = paths.itch_db().with_file_name("profile.lock");
    fs::create_dir_all(path.parent().context("missing itch.io data directory")?)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let file = options.open(&path)?;
    file.lock()?;
    Ok(file)
}

/// Signs in with `key` (the only account: an earlier one is signed out).
pub fn login(paths: &DataPaths, butler: &Butler, key: &str) -> Result<Account> {
    let key = clean_key(key);
    anyhow::ensure!(!key.is_empty(), tr!("Paste your itch.io API key"));
    let _profile = profile_lock(paths)?;
    let mut daemon = butler.start(paths)?;
    let profile = daemon
        .call("Profile.LoginWithAPIKey", json!({ "apiKey": key }))
        .map_err(|e| e.context(tr!("itch.io did not accept the API key")))?;
    let id = profile.pointer("/profile/id").and_then(Value::as_i64).context("butler gave no profile")?;
    for other in profiles(&mut daemon)?.into_iter().filter(|p| *p != id) {
        daemon.call("Profile.Forget", json!({ "profileId": other }))?;
    }
    drop(daemon);
    db::account(paths).context(tr!("itch.io did not accept the API key"))
}

pub(crate) fn profiles(daemon: &mut Daemon) -> Result<Vec<i64>> {
    let list = daemon.call("Profile.List", json!({}))?;
    let Some(profiles) = list.get("profiles") else { anyhow::bail!("Butler omitted the profile list") };
    if profiles.is_null() {
        return Ok(Vec::new());
    }
    profiles
        .as_array()
        .context("Butler returned an invalid profile list")?
        .iter()
        .map(|profile| profile.get("id").and_then(Value::as_i64).context("Butler returned an invalid profile ID"))
        .collect()
}

/// Signs out: butler forgets the key, and the library keeps only the installed games (their files stay), with no updates.
pub fn logout(paths: &DataPaths) -> Result<()> {
    let _profile = profile_lock(paths)?;
    if db::account(paths).is_some() {
        let butler = Butler::locate_or_install(paths)?;
        let mut daemon = butler.start(paths)?;
        for id in profiles(&mut daemon)? {
            daemon.call("Profile.Forget", json!({ "profileId": id }))?;
        }
    }
    crate::ops::forget_updates(paths);
    library::write_library(paths)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn account_change_lock_excludes_another_helper_caller() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let locked = profile_lock(&paths).unwrap();
        let contender = OpenOptions::new().read(true).write(true).open(paths.itch_db().with_file_name("profile.lock")).unwrap();
        assert!(contender.try_lock().is_err());
        drop(locked);
        contender.try_lock().unwrap();
    }

    #[test]
    fn a_pasted_key_is_cleaned() {
        assert_eq!(clean_key("  abc123 \n"), "abc123");
        assert_eq!(clean_key("\"abc123\""), "abc123");
        assert_eq!(clean_key("Bearer abc123"), "abc123");
        assert_eq!(clean_key(" "), "");
    }
}
