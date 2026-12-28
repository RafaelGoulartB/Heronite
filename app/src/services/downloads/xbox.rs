//! Xbox PC downloads share the queue with other stores. Xodus streams the
//! files and Heronite tracks the destination and any interrupted transfer.

use std::path::Path;
use std::time::Instant;

use gpui_kit::{AppContext, Context};
use heronite_data::proc::Cancel;
use heronite_data::{xbox, CollectionGame, DataPaths};
use heronite_epic::manager::JobResult;
use heronite_epic::progress::Progress;
use heronite_epic::queue::{DmElement, DmStatus, ElementKind, InstallParams};
use heronite_epic::util::file_size;
use heronite_i18n::tr;
use heronite_shortcuts::menu::Roots;
use heronite_xbox::pc;
use serde_json::json;

use super::queue::xbox_game;
use super::stores::{done, failed};
use super::Downloads;

/// Persist only what Downloads needs to display and retry this game.
/// The worker rechecks the local library and account on every attempt.
fn element(game: &CollectionGame, install_to: Option<String>) -> Result<DmElement, &'static str> {
    let meta = game.meta.as_deref().filter(|_| game.is_xbox_pc()).ok_or_else(|| tr!("This game has no install action."))?;
    match game.xbox_transfer() {
        Some("offline") => return Err(tr!("Reconnect the drive where this game is installed.")),
        Some("cleanup") => return Err(tr!("This game has no install action.")),
        _ => {}
    }
    // A partial download already has a destination. Its remaining size
    // is only known when the worker has checked the files on disk.
    let (kind, path, size) = match (game.game.is_installed, install_to, &game.game.install.install_path) {
        (false, Some(path), None) => (ElementKind::Install, path, pc::download_bytes(meta).map(|b| file_size(b as f64))),
        (false, Some(path), Some(dir)) if &path == dir => (ElementKind::Install, path, None),
        (true, None, Some(dir)) => (ElementKind::Update, dir.clone(), None),
        _ => return Err(tr!("Invalid install path")),
    };
    if !Path::new(&path).is_absolute() {
        return Err(tr!("Invalid install path"));
    }
    let params = InstallParams {
        app_name: game.app_name.clone(),
        runner: "sideload".into(),
        path,
        platform_to_install: "Windows".into(),
        size,
        game_info: json!({"title": game.title, "store_label": xbox::NAME, "xbox_pc": true}),
        ..Default::default()
    };
    Ok(DmElement::new(kind, params))
}

impl Downloads {
    /// Only a new install gets a choice of parent folder. Resuming or
    /// updating a game uses its existing folder.
    pub fn queue_xbox(&mut self, game: &CollectionGame, install_to: Option<String>, cx: &mut Context<Self>) {
        let app = &game.app_name;
        if self.files_in_use(app, cx) {
            return;
        }
        if self.busy.contains_key(app) {
            self.toast(cx, tr!("Another operation is running for this game"), true);
            return;
        }
        let el = match element(game, install_to) {
            Ok(el) => el,
            Err(message) => return self.toast(cx, message, true),
        };
        let manager = self.manager.clone();
        cx.background_spawn(async move { manager.add(el) }).detach();
        self.toast(cx, tr!("Added to the download queue"), false);
    }

    pub fn uninstall_xbox(&mut self, game: &CollectionGame, cx: &mut Context<Self>) {
        self.remove_xbox(game, false, cx);
    }

    pub fn forget_xbox(&mut self, game: &CollectionGame, cx: &mut Context<Self>) {
        self.remove_xbox(game, true, cx);
    }

    fn remove_xbox(&mut self, game: &CollectionGame, keep_files: bool, cx: &mut Context<Self>) {
        if !game.is_xbox_pc() || !keep_files && game.xbox_transfer() == Some("offline") {
            return self.toast(cx, tr!("This game cannot be uninstalled from here"), true);
        }
        let app_name = &game.app_name;
        if self.files_in_use(app_name, cx) {
            return;
        }
        let last = self.snapshot.finished.iter().find(|el| &el.params.app_name == app_name && xbox_game(el));
        let retry = last.is_some_and(|el| matches!(el.status, Some(DmStatus::Abort | DmStatus::Error)));
        let manager = self.manager.clone();
        let app = app_name.to_string();
        self.run_task_then(
            app_name,
            if keep_files { tr!("Removing from the installed games") } else { tr!("Uninstalling") },
            false,
            cx,
            move |paths, _, _| {
                let result = if keep_files { pc::forget(paths, &app) } else { pc::uninstall(paths, &app) };
                if let Err(e) = result {
                    return failed(e);
                }
                if retry {
                    // A retry would reuse the previous directory.
                    manager.clear_finished_item(&app);
                }
                if keep_files {
                    return done(tr!("Removed from the installed games"));
                }
                crate::services::store_libraries::remove_shortcuts(&Roots::detect(), "sideload", &[app].into());
                done(tr!("Uninstalled"))
            },
            |_, result, cx| {
                if result.ok {
                    crate::services::xbox_library(cx).update(cx, |s, cx| s.sync_quietly(cx));
                }
            },
        );
    }
}

fn progress(first: &mut Option<(Instant, u64, u64)>, now: Instant, completed: u64, total: u64, network: u64) -> Progress {
    const MIB: f64 = 1024. * 1024.;
    // Start the speed estimate with the first sample, after preparation.
    let (start, base, _) = first.filter(|&(_, _, last)| network >= last).unwrap_or((now, network, network));
    *first = Some((start, base, network));
    let elapsed = now.duration_since(start).as_secs_f64();
    let speed = network.saturating_sub(base) as f64 / elapsed.max(0.001);
    let eta = if total > completed && speed > 0. {
        let left = ((total - completed) as f64 / speed) as u64;
        format!("{:02}:{:02}:{:02}", left / 3600, left / 60 % 60, left % 60)
    } else {
        String::new()
    };
    Progress {
        percent: 100. * completed.min(total) as f64 / total.max(1) as f64,
        downloaded_mib: network as f64 / MIB,
        down_speed: speed / MIB,
        eta,
        ..Default::default()
    }
}

pub(super) fn run(paths: &DataPaths, el: &DmElement, cancel: &Cancel, report: &mut dyn FnMut(Progress)) -> JobResult {
    let mut first = None;
    let mut on_progress = |done, total, network| report(progress(&mut first, Instant::now(), done, total, network));
    match pc::install(paths, &el.params.app_name, Path::new(&el.params.path), cancel, &mut on_progress) {
        Ok(()) => JobResult::done(),
        Err(_) if cancel.is_requested() => JobResult::abort(),
        Err(e) => JobResult::error(format!("{e:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn xbox_installs_restart_by_id_and_updates_keep_the_exact_folder() {
        use crate::services::downloads::{can_delete, starts_over};
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let game = pc::Product { id: "9NKX70BBCDRN".into(), name: "Test".into(), bytes: Some(4 * 1024 * 1024), cover: None };
        pc::add(&paths, game).unwrap();
        let lib = heronite_data::Library::load(&paths).unwrap();
        let mut game = (**lib.get("sideload_xbox_pc_9nkx70bbcdrn").unwrap()).clone();
        let info = Arc::make_mut(&mut game.game);
        info.folder_name = Some("foreign".into());
        info.rest.insert("heroniteCommand".into(), json!("secret-command"));
        assert!(element(&game, Some("../relative".into())).is_err());
        let el = element(&game, Some("/games".into())).unwrap();
        let saved = serde_json::to_string(&el).unwrap();
        assert!(!saved.contains("secret-command"));
        let mut el: DmElement = serde_json::from_str(&saved).unwrap();
        assert_eq!(el.kind, ElementKind::Install);
        assert_eq!(el.params.size.as_deref(), Some("4 MiB"));
        assert_eq!(el.params.path, "/games");
        assert!(el.partial_folder().is_none());
        assert!(starts_over(&el));

        // A tampered queue must never offer deletion. A store extension
        // with the same display name still starts its own downloads over.
        el.params.game_info["folder_name"] = json!("foreign");
        assert!(!can_delete(&el));
        el.params.game_info["xbox_pc"] = json!(false);
        assert!(starts_over(&el));
        el.params.game_info["xbox_pc"] = json!(true);
        el.params.app_name = "ext-xbox".into();
        assert!(starts_over(&el));

        assert!(!crate::collection::can_uninstall_local_for_tests(&game));
        Arc::make_mut(&mut game.game).install.install_path = Some("relative".into());
        assert!(!crate::collection::can_uninstall_local_for_tests(&game));
        Arc::make_mut(&mut game.game).install.install_path = Some("/games/Example".into());
        for state in ["offline", "cleanup"] {
            Arc::make_mut(&mut game.game).rest.insert("xboxTransfer".into(), json!(state));
            assert_eq!(crate::collection::can_uninstall_local_for_tests(&game), state == "cleanup");
            assert!(element(&game, Some("/games/Example".into())).is_err());
        }
        Arc::make_mut(&mut game.game).rest.insert("xboxTransfer".into(), json!("retry"));
        assert!(crate::collection::can_uninstall_local_for_tests(&game));
        assert!(element(&game, Some("/other".into())).is_err());
        assert!(element(&game, None).is_err());
        let resumed = element(&game, Some("/games/Example".into())).unwrap();
        assert_eq!(resumed.kind, ElementKind::Install);
        assert_eq!(resumed.params.path, "/games/Example");
        assert_eq!(resumed.params.size, None);
        assert!(!can_delete(&resumed));
        assert!(starts_over(&resumed));

        game.via_steam = true;
        game.installed = true;
        assert!(!crate::collection::can_uninstall_local_for_tests(&game));
        assert!(element(&game, Some("/games/Example".into())).is_err());
        game.via_steam = false;
        Arc::make_mut(&mut game.game).is_installed = true;
        let update = element(&game, None).unwrap();
        assert_eq!(update.kind, ElementKind::Update);
        assert_eq!(update.params.path, "/games/Example");
        assert_eq!(update.params.size, None);
        assert!(!can_delete(&update));
        assert!(crate::collection::can_uninstall_local_for_tests(&game));
        Arc::make_mut(game.meta.as_mut().unwrap()).source = "ext:xbox".into();
        assert!(element(&game, None).is_err());
        assert!(!crate::collection::can_uninstall_local_for_tests(&game));
    }

    #[test]
    fn resumed_progress_counts_reused_bytes_only_towards_completion() {
        let mut first = None;
        let start = Instant::now();
        let mib = 1024 * 1024;
        let p = progress(&mut first, start, 4 * mib, 8 * mib, mib);
        assert_eq!((p.percent, p.downloaded_mib, p.down_speed), (50., 1., 0.));
        assert!(p.eta.is_empty());
        let p = progress(&mut first, start + std::time::Duration::from_secs(2), 6 * mib, 8 * mib, 3 * mib);
        assert_eq!((p.percent, p.downloaded_mib, p.down_speed), (75., 3., 1.));
        assert_eq!(p.eta, "00:00:02");
        let next = progress(&mut first, start + std::time::Duration::from_secs(3), 2 * mib, 8 * mib, 2 * mib);
        assert_eq!(next.down_speed, 0.);
        let next = progress(&mut first, start + std::time::Duration::from_secs(4), 3 * mib, 8 * mib, 3 * mib);
        assert_eq!(next.down_speed, 1.);
        assert_eq!(progress(&mut None, start, 0, 0, 0), Progress::default());
        assert_eq!(progress(&mut None, start, 9, 8, 0).percent, 100.);
    }
}
