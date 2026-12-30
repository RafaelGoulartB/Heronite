//! Handoff to the user's Epic Games Launcher. The existing queue keeps
//! ownership of downloads that were already in it when the choice changed.

use gpui_kit::*;
use heronite_data::{game_config, models::GameInfo};
use heronite_epic::queue::ElementKind;
use heronite_i18n::tr;
use heronite_launch::epic_launcher;
use serde_json::Value;

use super::{Downloads, DownloadsEvent};

const LIBRARY: &str = "com.epicgames.launcher://library";

/// A previously opened install dialog or a history entry may outlive a
/// change of launcher. DLC installs use the base game's existing folder.
fn transfer_uri(official: bool, managed: bool, runner: &str, kind: ElementKind, info: &Value) -> Option<String> {
    let runner = if runner.is_empty() { info["runner"].as_str().unwrap_or("legendary") } else { runner };
    if !official || runner != "legendary" {
        return None;
    }
    if kind == ElementKind::Update || info["is_installed"] == true || info["install"]["is_dlc"] == true {
        return managed.then(|| LIBRARY.to_string());
    }
    let uri = serde_json::from_value::<GameInfo>(info.clone()).map(|game| epic_launcher::install_uri(&game));
    Some(uri.unwrap_or_else(|_| LIBRARY.into()))
}

impl Downloads {
    pub fn uses_epic_launcher(&self) -> bool {
        self.epic_launcher
    }

    pub fn epic_launcher_manages(&self, app: &str) -> bool {
        self.epic_launcher && self.game_flags(app).in_epic_launcher
    }

    pub fn set_epic_launcher(&mut self, on: bool, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let home = heronite_epic::ops::home();
        game_config::set_global_setting(&self.data_paths, &home, epic_launcher::KEY, on.into())?;
        self.epic_launcher = on;
        self.launcher_recheck = Default::default();
        if on {
            self.epic_reload_local(cx);
        }
        cx.notify();
        Ok(())
    }

    /// An installer opened in Epic completes outside Heronite's download queue.
    pub fn recheck_epic_launcher(&mut self, cx: &mut Context<Self>) {
        if !self.epic_launcher || self.logging_out || self.refreshing {
            return;
        }
        if !self.account.logged_in || !self.busy.is_empty() || !self.snapshot.queue.is_empty() {
            // Keep management actions current without changing installed.json.
            self.epic_reload_local(cx);
            return;
        }
        self.refreshing = true;
        cx.notify();
        let mut recheck = std::mem::take(&mut self.launcher_recheck);
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let (changed, recheck) = cx.background_spawn(async move { (recheck.run(&paths), recheck) }).await;
            this.update(cx, |this, cx| {
                this.refreshing = false;
                this.launcher_recheck = recheck;
                // Epic may have adopted the same folder without changing
                // Legendary's install record. Refresh menu and update routing too.
                this.epic_reload_local(cx);
                if changed {
                    this.emit(cx, DownloadsEvent::LibraryChanged);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn redirect_epic_transfer(&self, app: &str, runner: &str, kind: ElementKind, info: &Value, cx: &mut Context<Self>) -> bool {
        let Some(uri) = transfer_uri(self.epic_launcher, self.game_flags(app).in_epic_launcher, runner, kind, info) else {
            return false;
        };
        self.open_epic_launcher(Some(uri), cx);
        true
    }

    pub fn open_epic_launcher(&self, uri: Option<String>, cx: &mut Context<Self>) {
        let uri = uri.unwrap_or_else(|| LIBRARY.into());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if !epic_launcher::available() {
                        return Err(epic_launcher::unavailable_message().to_string());
                    }
                    heronite_platform::shell::open(&uri)
                        .map_err(|e| tr!("Could not open {client}: {error}", client = "Epic Games Launcher", error = e))
                })
                .await;
            if let Err(why) = result {
                this.update(cx, |this, cx| this.toast(cx, why, true)).ok();
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{transfer_uri, ElementKind, LIBRARY};
    use serde_json::json;

    #[test]
    fn pending_install_dialogs_and_retry_follow_the_current_launcher() {
        let game = json!({"runner":"legendary","app_name":"Fortnite","is_installed":false});
        let install = |official, runner| transfer_uri(official, false, runner, ElementKind::Install, &game);
        assert_eq!(install(true, "legendary").as_deref(), Some("com.epicgames.launcher://apps/Fortnite?action=installer"));
        assert_eq!(install(true, ""), install(true, "legendary"));
        assert_eq!(install(false, "legendary"), None);
        assert_eq!(install(true, "gog"), None);
        assert_eq!(transfer_uri(true, true, "legendary", ElementKind::Update, &game).as_deref(), Some(LIBRARY));
        assert_eq!(transfer_uri(true, false, "legendary", ElementKind::Update, &game), None);
        let previous = json!({"is_installed":true, "runner":"legendary", "app_name":"Fortnite"});
        assert_eq!(transfer_uri(true, false, "legendary", ElementKind::Install, &previous), None);
    }
}
