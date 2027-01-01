use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::game_config;
use heronite_data::models::GameInfo;
use heronite_data::sideload_uninstall::prefix_shared_note;
use heronite_launch::epic_launcher::{self, installs::Registration};
use heronite_launch::store_launcher::StoreLauncher;
use serde_json::Value;

use super::Request;
use crate::collection::CollectionView;
use crate::dialogs::epic_confirm::{Confirm, EpicConfirmDialog, Toggle};
use crate::dialogs::epic_install::{EpicInstallDialog, Mode};
use crate::dialogs::epic_modify::EpicModifyDialog;
use crate::dialogs::itch_files::{Actions, ItchFilesDialog};
use crate::dialogs::store_install::{StoreInstallDialog, StoreInstallMode};
use crate::services::downloads::Store;
use heronite_i18n::tr;

impl CollectionView {
    pub(super) fn epic_open_modify(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(game) = self.epic_game(key) else { return };
        let info = Self::epic_game_info(&game);
        let data_paths = self.data_paths.clone();
        let view = cx.new(|cx| EpicModifyDialog::new(data_paths, info, cx));
        self.open_dialog(view, cx);
    }

    /// `enable()` of the EOS overlay without the overlay: offers to install it.
    pub(super) fn epic_open_eos_install(&mut self, app_name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut spec = Confirm::new(
            "epic-eos-install",
            tr!("Overlay not installed"),
            tr!("The EOS Overlay is not installed. Do you want to install it now?"),
        );
        spec.confirm = Some(tr!("Install").into());
        let app = app_name.to_string();
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |_, cx| {
                    let svc = crate::services::downloads(cx);
                    let app = app.clone();
                    svc.update(cx, |s, cx| s.eos_install_and_enable(&app, cx));
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    pub(super) fn itch_open_files(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(game) = self.epic_game(key).filter(|g| g.runner == "itch") else { return };
        let (weak, k) = (cx.entity().downgrade(), key.to_string());
        let play = {
            let (weak, k) = (weak.clone(), k.clone());
            Rc::new(move |cave: String, cx: &mut App| {
                weak.update(cx, |this, cx| this.itch_play_file(&k, cave, cx)).ok();
            })
        };
        let install = Rc::new(move |file: i64, cx: &mut App| {
            weak.update(cx, |this, cx| {
                this.epic.pending = Some(Request::InstallFile { key: k.clone(), file });
                cx.notify();
            })
            .ok();
        });
        let (paths, app, title) = (self.data_paths.clone(), game.app_name.clone(), game.title.clone());
        let view = cx.new(|cx| ItchFilesDialog::new(paths, app, title, Actions { play, install }, cx));
        self.open_dialog(view, cx);
    }

    /// Makes the install `cave` the one Play starts and starts it.
    fn itch_play_file(&mut self, key: &str, cave: String, cx: &mut Context<Self>) {
        let Some(game) = self.epic_game(key) else { return };
        self.dialog = None;
        self.dialog_sub = None;
        let (paths, app) = (self.data_paths.clone(), game.app_name.clone());
        cx.spawn(async move |this, cx| {
            let entry = cx
                .background_spawn(async move {
                    heronite_itch::files::set_main(&paths, &app, &cave)?;
                    let entry = heronite_itch::library::game_info(&paths, &app).unwrap_or_default();
                    anyhow::Ok(serde_json::from_value::<GameInfo>(entry)?)
                })
                .await;
            this.update(cx, |this, cx| match entry {
                Ok(info) => {
                    // The library on screen still has the file played before.
                    let mut now = (*game).clone();
                    now.game = Arc::new(info);
                    this.reload(cx);
                    this.primary_action_on(&Arc::new(now), cx);
                }
                Err(err) => this.show_toast(format!("{err:#}"), true, cx),
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// `file`: the file of an itch.io game to install.
    pub(super) fn epic_open_install(&mut self, key: &str, import: bool, file: Option<i64>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.epic_game(key) else { return };
        let info = Self::epic_game_info(&game);
        let (data_paths, app) = (self.data_paths.clone(), self.app_paths.clone());
        if let Some(store) = Store::from_runner(&game.runner) {
            let mode = if import { StoreInstallMode::Import } else { StoreInstallMode::Install };
            let view = cx.new(|cx| StoreInstallDialog::new(data_paths, store, info, mode, file, window, cx));
            self.open_dialog(view, cx);
            return;
        }
        let mode = if import { Mode::Import } else { Mode::Install };
        let view = cx.new(|cx| EpicInstallDialog::new(data_paths, app, info, mode, window, cx));
        self.open_dialog(view, cx);
    }

    /// Whether a download is running; then `message` is shown as an error toast.
    pub(super) fn epic_busy_guard(&mut self, cx: &mut Context<Self>, message: &str) -> bool {
        let svc = self.epic_service(cx);
        let downloading = svc.read(cx).snapshot().state == heronite_epic::manager::DmState::Running;
        if downloading {
            self.show_toast(message.to_string(), true, cx);
        }
        downloading
    }

    pub(super) fn epic_open_uninstall(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.epic_game(key) else { return };
        if heronite_itch::itch_app::has_links(&game.game) {
            self.itch_open_files(key, cx);
            return;
        }
        if self.epic_busy_guard(cx, tr!("Uninstalling is not possible while an Epic game is being installed.")) {
            return;
        }
        if self.playing.contains_key(&game.app_name) {
            self.show_toast(tr!("{title} is running. Close the game to uninstall it.", title = game.title), true, cx);
            return;
        }
        if game.runner == "legendary" {
            let svc = self.epic_service(cx);
            let live = epic_launcher::registration(&game.game);
            // The install may have changed since the menu was opened.
            let listed = svc.read(cx).game_flags(&game.app_name).uninstall_in_epic();
            // A launcher that is gone leaves its list behind: Legendary removes the game then.
            let here = (live.is_some() || listed) && epic_launcher::available_now();
            if here && live == Some(Registration::V2) {
                let message = tr!("Open the Epic Games Launcher to uninstall \"{title}\"?", title = game.title);
                let mut spec = Confirm::new("epic-uninstall", tr!("Uninstall"), message);
                spec.confirm = Some(tr!("Yes").into());
                let view = cx.new(|cx| {
                    EpicConfirmDialog::new(spec, move |_, cx| svc.update(cx, |s, cx| s.uninstall_in_epic(&game.game, cx)), window, cx)
                });
                self.open_dialog(view, cx);
                return;
            }
            let pending = live == Some(Registration::Pending);
            if here && (pending || listed || svc.read(cx).uses_launcher(StoreLauncher::Epic)) {
                self.manage_in_launcher(&game, cx);
                return;
            }
        }
        if self.epic_service(cx).read(cx).launcher_of(&game.runner, &game.app_name).is_some() {
            self.manage_in_launcher(&game, cx);
            return;
        }
        let home = crate::env::home().unwrap_or_default();
        let settings = game_config::load_game(&self.data_paths, &game.app_name, &home);
        let global = game_config::load_global(&self.data_paths, &home);
        let prefix = settings.get("winePrefix").and_then(Value::as_str).unwrap_or_default().to_string();
        let default_prefix = global.get("winePrefix").and_then(Value::as_str).unwrap_or_default().to_string();
        let windows = game.game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("windows"));
        let mut message = tr!("Do you want to uninstall \"{title}\"?", title = game.title);
        if !game.game.other_installs().is_empty() {
            message.push('\n');
            message.push_str(tr!("All the installed files of this game are removed. To remove just one, open Files and versions."));
        }
        let mut spec = Confirm::new("epic-uninstall", tr!("Uninstall"), message);
        if windows && cfg!(target_os = "linux") && !prefix.is_empty() {
            let protect = prefix == default_prefix;
            let shared = (!protect)
                .then(|| {
                    self.lib.as_deref().and_then(|lib| prefix_shared_note(&self.data_paths, lib, &game.app_name, Path::new(&prefix), &home))
                })
                .flatten();
            spec.toggles.push(Toggle {
                label: tr!("Remove prefix: {prefix}", prefix),
                value: false,
                disabled: protect || shared.is_some(),
                note: Some(if protect {
                    tr!("The Wine prefix for this game is the default prefix. If you really want to delete it, you have to do it manually.")
                        .into()
                } else if let Some(shared) = shared {
                    shared
                } else {
                    tr!("Note: This can't be undone and will also remove not backed up save files.").into()
                }),
            });
        }
        spec.toggles.push(Toggle {
            label: tr!("Erase settings and remove log").into(),
            value: false,
            disabled: false,
            note: Some(tr!("Note: This can't be undone. Any modified settings will be forgotten and log will be deleted.").into()),
        });
        spec.confirm = Some(tr!("Uninstall").into());
        spec.danger = true;
        let has_prefix_toggle = spec.toggles.len() == 2;
        let app = game.app_name.clone();
        let store = Store::from_runner(&game.runner);
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |choice, cx| {
                    let (prefix, settings) =
                        if has_prefix_toggle { (choice.toggles[0], choice.toggles[1]) } else { (false, choice.toggles[0]) };
                    let svc = crate::services::downloads(cx);
                    let app = app.clone();
                    svc.update(cx, |s, cx| match store {
                        Some(store) => s.store_uninstall(store, &app, prefix, settings, cx),
                        None => s.uninstall(&app, prefix, settings, cx),
                    });
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    pub(super) fn epic_open_move(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.epic_game(key) else { return };
        if self.epic_busy_guard(cx, tr!("Moving a game is not possible while an Epic game is being installed.")) {
            return;
        }
        if self.playing.contains_key(&game.app_name) {
            self.show_toast(tr!("{title} is running. Close the game to move it.", title = game.title), true, cx);
            return;
        }
        let Some(current) = game.game.install.install_path.clone() else { return };
        let mut spec = Confirm::new(
            "epic-move",
            tr!("Move Game Installation"),
            tr!("{title}\nThis can take a long time, are you sure?", title = game.title),
        );
        let parent = std::path::Path::new(&current).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        spec.path = Some((tr!("Choose where you want to move").into(), parent, tr!("Choose where you want to move").into()));
        spec.confirm = Some(tr!("Move").into());
        let app = game.app_name.clone();
        let store = Store::from_runner(&game.runner);
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |choice, cx| {
                    let svc = crate::services::downloads(cx);
                    let (app, from) = (app.clone(), current.clone());
                    svc.update(cx, |s, cx| match store {
                        Some(store) => s.store_move(store, &app, &choice.path, cx),
                        None => s.move_install(&app, &from, &choice.path, cx),
                    });
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    pub(super) fn epic_open_relocate(&mut self, key: &str, missing: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.epic_game(key) else { return };
        if self.epic_busy_guard(cx, tr!("Changing the install location is not possible while a game is being installed.")) {
            return;
        }
        if self.playing.contains_key(&game.app_name) {
            self.show_toast(tr!("{title} is running. Close the game to change its install location.", title = game.title), true, cx);
            return;
        }
        let current = game.game.install.install_path.clone().unwrap_or_default();
        let (title, message) = if missing {
            (
                tr!("Game folder not found"),
                tr!(
                    "{title} is no longer at {path}.\nIf you moved or renamed its folder, pick where it is now. If you deleted it, remove it from the installed games: it stays in your library, ready to install again.",
                    title = game.title,
                    path = current
                ),
            )
        } else {
            (
                tr!("Change install location"),
                tr!(
                    "{title}\nPick the folder the game is in now. Nothing is moved: this is for a folder you moved or renamed yourself.",
                    title = game.title
                ),
            )
        };
        let mut spec = Confirm::new("epic-relocate", title, message);
        // Start from what still exists of the old path.
        let start =
            std::path::Path::new(&current).ancestors().find(|p| p.is_dir()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        spec.path = Some((tr!("Game folder").into(), start, tr!("Choose the game folder").into()));
        spec.confirm = Some(tr!("Use this folder").into());
        let (runner, app) = (game.runner.clone(), game.app_name.clone());
        if missing {
            let (runner, app) = (runner.clone(), app.clone());
            spec.secondary = Some((
                tr!("Remove from installed games").into(),
                Rc::new(move |cx: &mut App| {
                    let svc = crate::services::downloads(cx);
                    svc.update(cx, |s, cx| s.forget_install(&runner, &app, cx));
                }),
            ));
        }
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |choice, cx| {
                    let svc = crate::services::downloads(cx);
                    svc.update(cx, |s, cx| s.relocate(&runner, &app, &choice.path, cx));
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    /// Forgets a missing install or unlinks a game managed by the itch app.
    pub(super) fn epic_open_forget(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.epic_game(key) else { return };
        if self.epic_busy_guard(cx, tr!("Changing the installed games is not possible while a game is being installed.")) {
            return;
        }
        let has_links = heronite_itch::itch_app::has_links(&game.game);
        let linked =
            has_links && game.game.other_installs().is_empty() && crate::services::launch_blocker::game_presence(cx, &game).is_present();
        let mut spec = if linked {
            Confirm::new("epic-forget", game.title.clone(), tr!("Unlink this file? It stays on disk."))
        } else if has_links {
            Confirm::new("epic-forget", tr!("Remove from installed games"), game.title.clone())
        } else {
            Confirm::new(
                "epic-forget",
                tr!("Remove from installed games"),
                tr!("{title}\nThe game leaves the installed games and stays in your library. No file is deleted.", title = game.title),
            )
        };
        spec.confirm = Some(if linked { tr!("Unlink") } else { tr!("Remove") }.into());
        spec.danger = true;
        let (runner, app) = (game.runner.clone(), game.app_name.clone());
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |_, cx| {
                    let svc = crate::services::downloads(cx);
                    svc.update(cx, |s, cx| s.forget_install(&runner, &app, cx));
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    /// Play was pressed while the game's storage drive/mount is disconnected.
    pub(super) fn epic_open_storage_unavailable(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.epic_game(key) else { return };
        let mount = match crate::services::launch_blocker::game_presence(cx, &game) {
            heronite_data::install_health::InstallPresence::StorageUnavailable { mount_hint } => {
                mount_hint.map(|p| p.display().to_string())
            }
            _ => None,
        }
        .or_else(|| game.game.install.install_path.clone().filter(|p| !p.is_empty()));
        let message = match mount {
            Some(path) => tr!(
                "{title} is installed on a drive that is not currently connected ({path}).\nReconnect the drive and check again to play.",
                title = game.title,
                path = path
            ),
            None => tr!(
                "{title} is installed on a drive that is not currently connected.\nReconnect the drive and check again to play.",
                title = game.title
            ),
        };
        let mut spec = Confirm::new("install-storage-unavailable", tr!("Drive unavailable"), message);
        spec.confirm = Some(tr!("Check again").into());
        let weak = cx.entity().downgrade();
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |_, cx| {
                    weak.update(cx, |this, cx| this.refresh_all(cx)).ok();
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    pub(super) fn epic_open_incomplete(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.epic_game(key) else { return };
        if self.epic_busy_guard(cx, tr!("Verifying a game is not possible while an Epic game is being installed.")) {
            return;
        }
        let current = game.game.install.install_path.clone().unwrap_or_default();
        let third_party = self.epic_service(cx).read(cx).game_flags(&game.app_name).third_party;
        let message = tr!(
            "The install folder for {title} still exists at {path}, but the game's files were not found.\nIt may have been uninstalled outside Heronite with leftover files, or moved elsewhere.",
            title = game.title,
            path = current
        );
        let mut spec = Confirm::new("epic-files-incomplete", tr!("Game files missing"), message);
        let (runner, app) = (game.runner.clone(), game.app_name.clone());
        let (forget_runner, forget_app) = (runner.clone(), app.clone());
        spec.secondary = Some((
            tr!("Remove from installed games").into(),
            Rc::new(move |cx: &mut App| {
                let svc = crate::services::downloads(cx);
                svc.update(cx, |s, cx| s.forget_install(&forget_runner, &forget_app, cx));
            }),
        ));
        let store = Store::from_runner(&game.runner);
        let weak = cx.entity().downgrade();
        let key_owned = key.to_string();
        spec.confirm = Some(if third_party { tr!("Locate folder\u{2026}") } else { tr!("Verify and repair") }.into());
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |_, cx| {
                    if third_party {
                        let k = key_owned.clone();
                        weak.update(cx, |this, cx| {
                            this.epic.pending = Some(Request::Relocate(k));
                            cx.notify();
                        })
                        .ok();
                        return;
                    }
                    let svc = crate::services::downloads(cx);
                    let app = app.clone();
                    svc.update(cx, |s, cx| match store {
                        Some(store) => s.store_verify(store, &app, cx),
                        None => s.verify(&app, cx),
                    });
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    pub(super) fn epic_open_verify(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.epic_game(key) else { return };
        if self.epic_busy_guard(cx, tr!("Verifying a game is not possible while an Epic game is being installed.")) {
            return;
        }
        if self.playing.contains_key(&game.app_name) {
            self.show_toast(tr!("{title} is running. Close the game to verify it.", title = game.title), true, cx);
            return;
        }
        let mut spec = Confirm::new(
            "epic-verify",
            tr!("Verify and Repair"),
            tr!("{title}\nDo you want to try to repair this game? This can take a long time.", title = game.title),
        );
        spec.confirm = Some(tr!("Verify").into());
        let app = game.app_name.clone();
        let store = Store::from_runner(&game.runner);
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |_, cx| {
                    let svc = crate::services::downloads(cx);
                    let app = app.clone();
                    svc.update(cx, |s, cx| match store {
                        Some(store) => s.store_verify(store, &app, cx),
                        None => s.verify(&app, cx),
                    });
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    pub(super) fn epic_open_update_prompt(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.epic_game(key) else { return };
        let mut spec = Confirm::new(
            "epic-update",
            tr!("Game Needs Update"),
            tr!("{title}\nThis game has an update, apply update now?", title = game.title),
        );
        spec.confirm = Some(tr!("Update").into());
        let weak = cx.entity().downgrade();
        let k = key.to_string();
        let k2 = key.to_string();
        let weak2 = weak.clone();
        spec.secondary = Some((
            tr!("Play anyway").into(),
            Rc::new(move |cx| {
                weak2
                    .update(cx, |this, cx| {
                        if let Some(g) = this.epic_game(&k2) {
                            if let Err(err) = this.runtime.play_skip_version_check(&g) {
                                this.report_launch_error(err, cx);
                            }
                        }
                    })
                    .ok();
            }),
        ));
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |_, cx| {
                    let k = k.clone();
                    weak.update(cx, |this, cx| this.epic_update(&k, cx)).ok();
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    pub(super) fn epic_open_signed_out(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game) = self.epic_game(key) else { return };
        let mut spec = Confirm::new(
            "epic-signed-out",
            tr!("Signed out of Epic Games"),
            tr!(
                "{title} needs your Epic Games account to start, and Heronite is no longer signed in to it: Epic ended the saved session, or you logged out.\nLog in again to play. Play offline starts the game without the account, but some games need it and will not open.",
                title = game.title
            ),
        );
        spec.confirm = Some(tr!("Log in").into());
        let weak = cx.entity().downgrade();
        let k = key.to_string();
        let offline = weak.clone();
        spec.secondary = Some((
            tr!("Play offline").into(),
            Rc::new(move |cx| {
                offline
                    .update(cx, |this, cx| {
                        if let Some(g) = this.epic_game(&k) {
                            if let Err(err) = this.runtime.play_offline(&g) {
                                this.report_launch_error(err, cx);
                            }
                        }
                    })
                    .ok();
            }),
        ));
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |_, cx| {
                    weak.update(cx, |this, cx| {
                        this.epic.pending = Some(Request::OpenEpic);
                        cx.notify();
                    })
                    .ok();
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    /// `HERONITE_DEBUG_DIALOG=epic-install:<appName>` / `epic-import:<appName>` /
    /// `epic-uninstall:<appName>` / `epic-move:..` / `epic-verify:..` /
    /// `epic-update:..` / `epic-modify:..` / `epic-eos-install:..` /
    /// `epic-signed-out:..` / `epic-message`;
    /// `gog-<what>:<appName>`, `nile-<what>:<appName>` and `itch-<what>:<appName>`
    /// open the same for a GOG / Amazon / itch.io game (`itch-files:..` its files).
    pub(in crate::collection) fn epic_debug_dialog(&mut self, which: &str, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((kind, app)) =
            which.split_once(':').map(|(k, a)| (k, a.to_string())).or_else(|| which.starts_with("epic-").then(|| (which, String::new())))
        else {
            return false;
        };
        let (runner, kind) = match kind.split_once('-') {
            Some(("gog", rest)) => ("gog", format!("epic-{rest}")),
            Some(("nile", rest)) => ("nile", format!("epic-{rest}")),
            Some(("itch", rest)) => ("itch", format!("epic-{rest}")),
            _ => ("legendary", kind.to_string()),
        };
        let kind = kind.as_str();
        let key = format!("{runner}_{app}");
        self.epic.pending = match kind {
            "epic-install" => Some(Request::Install { key, import: false }),
            "epic-import" => Some(Request::Install { key, import: true }),
            "epic-uninstall" => Some(Request::Uninstall(key)),
            "epic-move" => Some(Request::Move(key)),
            "epic-verify" => Some(Request::Verify(key)),
            "epic-update" => Some(Request::UpdatePrompt(key)),
            "epic-modify" => Some(Request::Modify(key)),
            "epic-files" => Some(Request::Files(key)),
            "epic-eos-install" => Some(Request::EosInstall(app.clone())),
            "epic-signed-out" => Some(Request::SignedOut(key)),
            "epic-message" => Some(Request::Message {
                title: "Cloud saves: Control".into(),
                text: "[cli] INFO: Cloud save sync for Control\n[cli] INFO: Remote save is newer, downloading 3 files\n[cli] INFO: Download finished".into(),
            }),
            _ => return false,
        };
        cx.notify();
        true
    }
}
