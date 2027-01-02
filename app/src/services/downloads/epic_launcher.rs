//! Installs and removals the user's Epic Games Launcher makes by itself.

use gpui_kit::*;
use heronite_data::install_origins::{self, Origin};
use heronite_data::models::GameInfo;
use heronite_data::DataPaths;
use heronite_launch::epic_launcher;
use heronite_launch::epic_launcher::installs::{Installs, Registration, Sources};
use heronite_launch::store_launcher::StoreLauncher;

use super::{Downloads, DownloadsEvent, Stats};

#[derive(Debug, PartialEq, Eq)]
enum FocusCheck {
    Skip,
    Reload,
    Reconcile,
}

fn focus_check(official: bool, stats: &Stats, idle: bool) -> FocusCheck {
    // During an uninstall the last V2 registration becomes pending and then
    // disappears. A reload while the queue is paused must not stop the next check.
    if !official && !stats.has_epic_journal {
        FocusCheck::Skip
    } else if idle {
        FocusCheck::Reconcile
    } else {
        FocusCheck::Reload
    }
}

fn prepare_uninstall(paths: &DataPaths, game: &GameInfo, installs: &Installs) -> Option<String> {
    // Revalidate the exact copy at confirmation. If it moved, open the
    // library without asking Epic to uninstall its replacement.
    let folder = game.install.install_path.as_deref()?;
    if installs.read_error || installs.registration(&game.app_name, folder) != Some(Registration::V2) {
        return None;
    }
    // An import from Heroic or a manual import can be the same folder.
    // Keep the install record until the launcher actually removes the game.
    if let Err(err) = install_origins::record(paths, "legendary", &game.app_name, Origin::EpicLauncher, folder) {
        log::warn!("tracking the Epic uninstall of {}: {err}", game.app_name);
    }
    Some(epic_launcher::uninstall_uri(game))
}

impl Downloads {
    /// An installer opened in Epic completes outside Heronite's download queue.
    pub(super) fn recheck_epic_launcher(&mut self, cx: &mut Context<Self>) {
        if self.logging_out || self.refreshing {
            return;
        }
        let idle = self.account.logged_in && self.busy.is_empty() && self.snapshot.queue.is_empty();
        match focus_check(self.uses_launcher(StoreLauncher::Epic), &self.stats, idle) {
            FocusCheck::Skip => return,
            FocusCheck::Reload => return self.epic_reload_local(cx),
            FocusCheck::Reconcile => {}
        }
        self.refreshing = true;
        cx.notify();
        let mut recheck = std::mem::take(&mut self.launcher_recheck);
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let (changed, recheck) = cx
                .background_spawn(async move {
                    epic_launcher::available();
                    (recheck.run(&paths), recheck)
                })
                .await;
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

    pub fn uninstall_in_epic(&mut self, game: &GameInfo, cx: &mut Context<Self>) {
        // The journal can lose its last game while Heronite is behind.
        self.stats.has_epic_journal = true;
        let (paths, game) = (self.data_paths.clone(), game.clone());
        let uri = move || Sources::detect().and_then(|sources| prepare_uninstall(&paths, &game, &sources.read()));
        self.open_launcher_at(StoreLauncher::Epic, move || uri().unwrap_or_else(|| epic_launcher::LIBRARY.into()), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::super::library_file::read_stats_from;
    use super::{focus_check, prepare_uninstall, DataPaths, FocusCheck, GameInfo, Registration, Sources};
    use heronite_data::{
        install_origins::{self, Origin},
        json_store,
    };
    use serde_json::json;

    #[test]
    fn a_pending_removal_or_a_paused_queue_does_not_stop_later_checks_in_legendary_mode() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let journal = dir.path().join("installations.jsonl");
        let sources = Sources { journal: Some(journal.clone()), ..Default::default() };
        let game = json!({"app_name":"Sugar", "is_installed":true, "install":{"install_path":dir.path()}});
        json_store::write(&paths.legendary_library(), &json!({"library":[game]})).unwrap();
        let before = read_stats_from(&paths, None);
        assert_eq!(focus_check(false, &before, true), FocusCheck::Skip);
        assert_eq!(focus_check(true, &before, true), FocusCheck::Reconcile);
        let mut entry = json!({"installationId":"id", "artifactId":"Sugar", "dir":dir.path(), "complete":true, "platform":"Windows"});
        let installed = entry.to_string();
        entry["complete"] = false.into();
        let pending = format!("{installed}\n{entry}");
        let removed = format!("{pending}\n{}", json!({"installationId":"id", "deleted":true}));
        for (data, state) in [(installed, Some(Registration::V2)), (pending, Some(Registration::Pending)), (removed, None)] {
            std::fs::write(&journal, data).unwrap();
            let stats = read_stats_from(&paths, Some(&sources));
            assert_eq!(stats.flags["Sugar"].epic_install, state);
            assert_eq!(focus_check(false, &stats, false), FocusCheck::Reload);
            assert_eq!(focus_check(false, &stats, true), FocusCheck::Reconcile);
        }
    }

    #[test]
    fn uninstall_only_targets_the_confirmed_v2_folder_and_keeps_the_install_record() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let journal = dir.path().join("installations.jsonl");
        let source = Sources { journal: Some(journal.clone()), ..Default::default() };
        let folder = dir.path().join("Fortnite");
        std::fs::create_dir(&folder).unwrap();
        let game: GameInfo = serde_json::from_value(json!({
            "app_name":"Fortnite", "runner":"legendary", "is_installed":true, "install":{"install_path":folder}
        }))
        .unwrap();
        let file = paths.legendary_config_dir().join("installed.json");
        let installed = json!({"Fortnite":{"install_path":folder}});
        json_store::write(&file, &installed).unwrap();
        install_origins::record(&paths, "legendary", "Fortnite", Origin::Heroic, &folder.to_string_lossy()).unwrap();
        let entry = json!({"installationId":"id", "artifactId":"Fortnite", "dir":folder, "complete":true, "platform":"Windows"});
        let mut moved = entry.clone();
        moved["dir"] = json!(dir.path());
        for data in [moved.to_string(), format!("{entry}\n{{")] {
            std::fs::write(&journal, data).unwrap();
            assert_eq!(prepare_uninstall(&paths, &game, &source.read()), None);
            assert_eq!(install_origins::get(&paths, "legendary", "Fortnite").unwrap().origin, Origin::Heroic);
        }
        std::fs::write(&journal, entry.to_string()).unwrap();
        let link = prepare_uninstall(&paths, &game, &source.read()).unwrap();
        assert_eq!(link, "com.epicgames.launcher://apps/Fortnite?action=uninstall");
        assert_eq!(install_origins::get(&paths, "legendary", "Fortnite").unwrap().origin, Origin::EpicLauncher);
        assert_eq!(json_store::read_value(&file).unwrap(), installed);
        assert!(folder.is_dir());
    }
}
