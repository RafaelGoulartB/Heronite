//! Only the selected source may import. A Web API setup is one verified
//! read: keep the old source on failure and import that same reply on success.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use gpui_kit::*;
use heronite_achievements::accounts::{self, SteamWeb};
use heronite_data::steam_owned::{SteamOwnedFile, SteamSource};
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::settings::GlobalSettings;
use heronite_launch::steam::{find_steam_binary, SteamLocator};
use heronite_launch::SystemProbe;
use heronite_steam::account::{
    http::{Http, Net},
    owned,
};
use heronite_steam::library::{self, ImportReport, LibraryRead};

use super::{SteamLibrary, SteamLibraryEvent};

pub enum SourceChange {
    UseWeb(WebPreview),
    UseSaved,
    UseClient,
    ForgetKey,
}

/// Owned only by the setup dialog until the user confirms this account.
/// Dropping it on Cancel discards the key and the uncommitted response.
pub struct WebPreview {
    pub steam_id: String,
    pub name: Option<String>,
    key: String,
    reuse: bool,
    games: LibraryRead,
}

impl WebPreview {
    pub fn count(&self) -> usize {
        self.games.owned.len()
    }

    pub fn titles(&self) -> String {
        self.games.owned.iter().filter(|g| !g.hidden).take(3).map(|g| g.name.as_str()).collect::<Vec<_>>().join(" · ")
    }
}

fn read(paths: &DataPaths, steam_id: &str, key: &str, http: &dyn Http) -> Result<LibraryRead, String> {
    let locator = SteamLocator::detect(&GlobalSettings::load(paths), &SystemProbe);
    owned::read(http, steam_id, key, &locator, &SteamOwnedFile::read(paths))
}

fn import(paths: &DataPaths, games: LibraryRead) -> Result<ImportReport, String> {
    library::import_from(paths, games, find_steam_binary(&SystemProbe).as_deref(), SteamSource::Account).map_err(|e| format!("{e:#}"))
}

fn missing_key() -> String {
    tr!("Enter your Steam Web API key.").into()
}

fn saved_key(paths: &DataPaths, profile: &SteamWeb, retry: bool) -> Result<String, String> {
    profile.key(paths, retry).map_err(|_| tr!("Unlock your system keyring and try again.").to_string())?.ok_or_else(missing_key)
}

pub(super) fn sync_web(
    paths: &DataPaths,
    profile: &SteamWeb,
    wanted: &AtomicBool,
    asked: bool,
    http: &dyn Http,
) -> Result<Option<ImportReport>, String> {
    let key = saved_key(paths, profile, asked)?;
    read_if_enabled(paths, &profile.steam_id, &key, wanted, http)
}

fn read_if_enabled(
    paths: &DataPaths,
    steam_id: &str,
    key: &str,
    wanted: &AtomicBool,
    http: &dyn Http,
) -> Result<Option<ImportReport>, String> {
    let games = read(paths, steam_id, key, http)?;
    if !wanted.load(Ordering::SeqCst) {
        return Ok(None);
    }
    import(paths, games).map(Some)
}

fn verify(paths: &DataPaths, steam_id: String, key: String, http: &dyn Http) -> Result<WebPreview, String> {
    if !owned::valid_id(&steam_id) {
        return Err(tr!("Enter your 17-digit SteamID64.").into());
    }
    let current = accounts::read(paths);
    let reuse = key.is_empty() && current.steam_web.as_ref().is_some_and(|w| w.steam_id == steam_id);
    let key = if key.is_empty() {
        match current.steam_web {
            Some(profile) => saved_key(paths, &profile, true)?,
            None => current.steam_web_api_key.ok_or_else(missing_key)?,
        }
    } else {
        key
    };
    let games = read(paths, &steam_id, &key, http)?;
    let name = if reuse { None } else { owned::display_name(http, &steam_id, &key) };
    Ok(WebPreview { steam_id, name, key, reuse, games })
}

struct Changed {
    profile: Option<SteamWeb>,
    client: Option<heronite_achievements::sources::steam::ClientAccount>,
    imported: Option<Result<ImportReport, String>>,
    warning: Option<String>,
}

fn change(paths: &DataPaths, request: SourceChange) -> Result<Changed, String> {
    let saved = || accounts::read(paths).steam_web.ok_or_else(missing_key);
    let save_error = |_| tr!("Couldn’t save the Steam settings. Check your system keyring and try again.").to_string();
    let preview = match request {
        SourceChange::UseWeb(preview) => preview,
        SourceChange::UseSaved => verify(paths, saved()?.steam_id, String::new(), &Net::default())?,
        SourceChange::UseClient => {
            let profile = saved()?.select_library(paths, false).map_err(save_error)?;
            return Ok(Changed {
                profile: Some(profile),
                client: heronite_achievements::sources::steam::client_account(paths),
                imported: None,
                warning: None,
            });
        }
        SourceChange::ForgetKey => {
            let removed = saved()?.forget(paths).map_err(save_error)?;
            let warning = (!removed).then(|| {
                tr!("Key forgotten. Heronite will retry deleting it from the system keyring the next time you connect.").to_string()
            });
            return Ok(Changed {
                profile: None,
                client: heronite_achievements::sources::steam::client_account(paths),
                imported: None,
                warning,
            });
        }
    };
    let profile =
        if preview.reuse { saved()?.select_library(paths, true) } else { SteamWeb::connect(paths, preview.steam_id, preview.key) }
            .map_err(save_error)?;
    Ok(Changed { profile: Some(profile), client: None, imported: Some(import(paths, preview.games)), warning: None })
}

impl SteamLibrary {
    pub fn web_active(&self) -> bool {
        self.web.as_ref().is_some_and(|w| w.library)
    }

    pub fn web_id(&self) -> Option<&str> {
        self.web.as_ref().map(|profile| profile.steam_id.as_str())
    }

    pub fn can_change_source(&self) -> bool {
        !self.syncing && !self.restarting && !self.removing && !self.changing_source
    }

    pub(super) fn client_enabled(&self) -> bool {
        self.enabled && !self.web_active() && !self.changing_source
    }

    /// Reserve the reader during verification so a local import cannot race it.
    pub fn preview(&mut self, steam_id: String, key: String, cx: &mut Context<Self>) -> Option<Task<Option<WebPreview>>> {
        if !self.enabled || !self.can_change_source() {
            return None;
        }
        self.changing_source = true;
        self.source_error = None;
        let paths = self.paths.clone();
        cx.notify();
        Some(cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { verify(&paths, steam_id, key, &Net::default()) }).await;
            this.update(cx, |this, cx| {
                this.changing_source = false;
                cx.notify();
                match result {
                    Ok(preview) => Some(preview),
                    Err(e) => {
                        this.source_error = Some(e);
                        None
                    }
                }
            })
            .ok()
            .flatten()
        }))
    }

    pub fn change_source(&mut self, request: SourceChange, cx: &mut Context<Self>) {
        if !self.can_change_source() || (!self.enabled && matches!(request, SourceChange::UseWeb(_) | SourceChange::UseSaved)) {
            return;
        }
        self.changing_source = true;
        self.source_error = None;
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { change(&paths, request) }).await;
            this.update(cx, |this, cx| {
                this.changing_source = false;
                match result {
                    Err(e) => this.source_error = Some(e),
                    Ok(Changed { profile, client, imported, warning }) => {
                        this.source_error = warning;
                        this.web = profile;
                        crate::services::achievements::steam_changed(this.web.clone(), client, cx);
                        this.access = None;
                        this.taken = None;
                        this.flag = None;
                        this.restarted = false;
                        this.opened_at = None;
                        this.starting_since = None;
                        this.error = None;
                        this.last = None;
                        this.removal = None;
                        this.dlc_read = false;
                        cx.emit(SteamLibraryEvent::SourceChanged);
                        if let Some(result) = imported {
                            this.last_web_attempt = Some(Instant::now());
                            this.finish_read(result, true, cx);
                        } else {
                            this.sync_if_ready(cx);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{accounts, read_if_enabled, verify, AtomicBool, DataPaths, Http, Ordering, SteamOwnedFile, SteamSource};
    use heronite_steam::account::http::{Request, Response};

    const ID: &str = "76561197960287930";
    const KEY: &str = "0123456789ABCDEF0123456789ABCDEF";

    struct SteamReply<'a> {
        cancel: Option<&'a AtomicBool>,
        denied: bool,
    }

    impl Http for SteamReply<'_> {
        fn send(&self, req: Request) -> anyhow::Result<Response> {
            assert!(!req.url.contains(KEY));
            if let Some(wanted) = self.cancel {
                wanted.store(false, Ordering::SeqCst);
            }
            let body = if self.denied {
                r#"{"response":{}}"#
            } else if req.url.contains("/GetPlayerSummaries/") {
                r#"{"response":{"players":[{"steamid":"76561197960287930","personaname":"Alex"}]}}"#
            } else {
                r#"{"response":{"game_count":1,"games":[{"appid":620,"name":"Portal 2","playtime_forever":25}]}}"#
            };
            Ok(Response { status: 200, eresult: None, body: body.to_owned() })
        }
    }

    #[test]
    fn an_achievements_key_is_reused_only_on_request_and_preview_never_changes_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        accounts::update(&paths, |a| a.steam_web_api_key = Some(KEY.into())).unwrap();
        let before = std::fs::read(paths.achievement_accounts()).unwrap();
        let failed = SteamReply { cancel: None, denied: true };
        assert!(verify(&paths, ID.into(), String::new(), &failed).is_err());
        let good = SteamReply { cancel: None, denied: false };
        let preview = verify(&paths, ID.into(), String::new(), &good).unwrap();
        assert_eq!(preview.name.as_deref(), Some("Alex"));
        assert_eq!(preview.count(), 1);
        assert!(!preview.reuse, "the legacy key must move to protected storage on confirmation");
        drop(preview);
        assert_eq!(std::fs::read(paths.achievement_accounts()).unwrap(), before);
        assert!(!paths.steam_owned().exists() && !paths.sideload_library().exists());
    }

    #[test]
    fn turning_reading_off_mid_request_cancels_the_import_and_does_not_record_a_read() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let wanted = AtomicBool::new(true);
        let reply = SteamReply { cancel: Some(&wanted), denied: false };
        assert!(read_if_enabled(&paths, ID, KEY, &wanted, &reply).unwrap().is_none());
        assert!(!paths.steam_owned().exists() && !paths.sideload_library().exists());
        wanted.store(true, Ordering::SeqCst);
        let reply = SteamReply { cancel: None, denied: false };
        assert_eq!(read_if_enabled(&paths, ID, KEY, &wanted, &reply).unwrap().unwrap().added, 1);
        assert_eq!(SteamOwnedFile::read(&paths).source, Some(SteamSource::Account));
    }
}
