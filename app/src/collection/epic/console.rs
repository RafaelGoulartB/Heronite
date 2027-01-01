use gpui_kit::*;
use heronite_data::CollectionGame;

use super::super::CollectionView;
use super::Request;
use crate::console::list::Row;
use crate::icons::Icon;
use crate::services::downloads::EosGame;
use heronite_i18n::tr;

impl CollectionView {
    /// Rows `epic:<action>` for a store game (nothing for other games).
    pub(in crate::collection) fn epic_console_rows(&mut self, game: &CollectionGame, cx: &mut Context<Self>) -> Vec<Row> {
        if !super::is_store_runner(&game.runner) {
            return Vec::new();
        }
        let svc = self.epic_service(cx);
        let (busy, queued, update, pinned) = {
            let s = svc.read(cx);
            let pinned = game.runner == "gog" && s.is_pinned(&game.app_name);
            (s.busy_of(&game.app_name).is_some(), s.queued(&game.app_name).is_some(), s.has_update(&game.app_name), pinned)
        };
        let cloud = super::has_cloud_saves(game);
        // Moving or verifying the files of a running game would pull them from under it.
        let playing = self.playing.contains_key(&game.app_name);
        let flags = svc.read(cx).game_flags(&game.app_name);
        // butler cannot import, verify, move or relocate an itch.io game.
        let itch = game.runner == "itch";
        let mut rows = Vec::new();
        if queued {
            rows.push(Row::action("epic:downloads", tr!("Show in Downloads")).icon(Icon::Downloading));
        }
        // EA app / Ubisoft Connect keep their games: legendary cannot import,
        // update, verify or move them (Heroic hides these too).
        if !game.store_installed() {
            if !flags.third_party && !itch {
                rows.push(Row::action("epic:import", tr!("Import an existing install")).icon(Icon::FolderOpen));
            }
            return rows;
        }
        if busy || queued {
            return rows;
        }
        let uninstall = || Row::action("epic:uninstall", tr!("Uninstall\u{2026}")).icon(Icon::DeleteForever).danger();
        if let Some(launcher) = svc.read(cx).launcher_of(&game.runner, &game.app_name) {
            let label = tr!("Manage in {launcher}", launcher = launcher.name());
            rows.push(Row::action("epic:manage-in-launcher", label).icon(Icon::OpenInNew));
            if flags.uninstall_in_epic() {
                rows.push(uninstall());
            }
            return rows;
        }
        if itch {
            rows.push(
                Row::action("epic:files", tr!("Files and versions\u{2026}"))
                    .icon(Icon::Folder)
                    .desc(tr!("Play another file of the game, or install one more")),
            );
        }
        match crate::services::launch_blocker::game_presence(cx, game) {
            heronite_data::install_health::InstallPresence::StorageUnavailable { .. } => {
                if !itch {
                    rows.push(
                        Row::action("epic:relocate", tr!("Change install location\u{2026}"))
                            .icon(Icon::FolderOpen)
                            .desc(tr!("Drive unavailable")),
                    );
                }
                rows.push(Row::action("epic:forget", tr!("Remove from installed games\u{2026}")).icon(Icon::DeleteOutline).danger());
                return rows;
            }
            heronite_data::install_health::InstallPresence::Missing(heronite_data::install_health::MissingReason::FolderGone) => {
                if !itch {
                    rows.push(
                        Row::action("epic:relocate", tr!("Change install location\u{2026}"))
                            .icon(Icon::FolderOpen)
                            .desc(tr!("The game's folder is missing")),
                    );
                }
                rows.push(Row::action("epic:forget", tr!("Remove from installed games\u{2026}")).icon(Icon::DeleteOutline).danger());
                return rows;
            }
            heronite_data::install_health::InstallPresence::Missing(heronite_data::install_health::MissingReason::Incomplete) => {
                if !itch {
                    if !flags.third_party && !playing {
                        rows.push(Row::action("epic:verify", tr!("Verify and repair")).icon(Icon::Build));
                    }
                    rows.push(
                        Row::action("epic:relocate", tr!("Change install location\u{2026}"))
                            .icon(Icon::FolderOpen)
                            .desc(tr!("The game's files were not found")),
                    );
                }
                rows.push(Row::action("epic:forget", tr!("Remove from installed games\u{2026}")).icon(Icon::DeleteOutline).danger());
                return rows;
            }
            _ => {}
        }
        if !flags.third_party {
            if update {
                rows.push(Row::action("epic:update", tr!("Update")).icon(Icon::Update));
            } else if pinned {
                // Installed on an older build: updates are not looked for.
                rows.push(
                    Row::action("epic:update", tr!("Update to the latest version"))
                        .icon(Icon::Update)
                        .desc(tr!("This game is kept on an older version")),
                );
            }
            if !playing && !itch {
                rows.push(Row::action("epic:verify", tr!("Verify and repair")).icon(Icon::Build));
                rows.push(Row::action("epic:move", tr!("Move install")).icon(Icon::Folder));
                rows.push(Row::action("epic:relocate", tr!("Change install location\u{2026}")).icon(Icon::FolderOpen));
            }
        }
        if flags.has_dlcs && !flags.third_party {
            rows.push(
                Row::action("epic:modify", tr!("Modify installation")).icon(Icon::Tune).desc(tr!("Choose the DLCs to keep installed")),
            );
        }
        if cfg!(target_os = "linux") && !flags.third_party && game.runner == "legendary" {
            let app = game.app_name.clone();
            svc.update(cx, |s, cx| s.eos_load_game(&app, cx));
            if let Some(state @ (EosGame::Enabled | EosGame::Disabled)) = svc.read(cx).eos_game(&game.app_name) {
                rows.push(Row::toggle("epic:eos", tr!("EOS Overlay"), state == EosGame::Enabled).icon(Icon::Fullscreen));
            }
        }
        if cloud {
            rows.push(Row::action("epic:sync", tr!("Sync cloud saves")).icon(Icon::CloudSync));
        }
        if heronite_itch::itch_app::has_links(&game.game) {
            if game.game.other_installs().is_empty() && !playing {
                rows.push(Row::action("epic:forget", tr!("Unlink")).icon(Icon::Close));
            }
            return rows;
        }
        rows.push(uninstall());
        rows
    }

    /// Runs the row `id` (`epic:<action>`) for `key`.
    pub(in crate::collection) fn epic_console_activate(&mut self, id: &str, key: &str, cx: &mut Context<Self>) {
        let k = key.to_string();
        self.epic.pending = match id {
            "epic:manage-in-launcher" => {
                if let Some(game) = self.epic_game(key) {
                    self.manage_in_launcher(&game, cx);
                }
                None
            }
            "epic:downloads" => Some(Request::OpenDownloads),
            "epic:import" => Some(Request::Install { key: k, import: true }),
            "epic:verify" => Some(Request::Verify(k)),
            "epic:move" => Some(Request::Move(k)),
            "epic:files" => Some(Request::Files(k)),
            "epic:modify" => Some(Request::Modify(k)),
            "epic:eos" => Some(Request::EosToggle(k)),
            "epic:uninstall" => Some(Request::Uninstall(k)),
            "epic:relocate" => Some(Request::Relocate(k)),
            "epic:forget" => Some(Request::Forget(k)),
            "epic:update" => {
                self.epic_update(key, cx);
                None
            }
            "epic:sync" => {
                if let Some(game) = self.epic_game(key) {
                    self.epic_sync_saves(&game, cx);
                }
                None
            }
            _ => None,
        };
        cx.notify();
    }
}
