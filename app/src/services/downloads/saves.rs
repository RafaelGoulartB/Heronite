use gpui_kit::*;
use heronite_epic::ops::OpResult;
use heronite_i18n::tr;
use heronite_launch::cloud::{Mode, Outcome};
use heronite_launch::plan::CloudSaves;

use super::{Busy, BusyKind, Downloads};

impl Downloads {
    /// Quick sync, game settings and local recovery use the same cancellable operation.
    pub fn sync_saves(&mut self, runner: &str, app_name: &str, title: &str, path: Option<String>, mode: Mode, cx: &mut Context<Self>) {
        if self.files_in_use(app_name, cx) {
            return;
        }
        if crate::system::running_games(cx).contains(app_name) {
            self.toast(cx, tr!("The game is running: close it first"), true);
            return;
        }
        let (app, title) = (app_name.to_owned(), title.to_owned());
        let saves = CloudSaves::new(runner, path.as_deref().unwrap_or_default());
        let service = crate::services::cloud_saves::get(&self.data_paths, cx);
        let (kind, label) = if mode == Mode::Restore {
            (BusyKind::SaveRestore, tr!("Restore protected saves"))
        } else {
            (BusyKind::SaveSync, tr!("Syncing saves"))
        };
        self.run_task_then(
            app_name,
            Busy { kind, ..Busy::from(label) },
            true,
            cx,
            move |_, cancel, _| {
                let result = service.run(&app, Some(&title), &saves, mode, &|| cancel.is_requested());
                match result {
                    Ok(Outcome::Verified) => {
                        OpResult { ok: true, aborted: false, warning: false, message: tr!("Cloud saves synced").into() }
                    }
                    Ok(Outcome::Skipped) => OpResult {
                        ok: true,
                        aborted: false,
                        warning: true,
                        message: tr!("No saves found on this PC or in the cloud.").into(),
                    },
                    Ok(Outcome::Restored) => OpResult {
                        ok: true,
                        aborted: false,
                        warning: false,
                        message: tr!("Saves restored on this PC. Cloud saves are unchanged.").into(),
                    },
                    Ok(Outcome::CopiedFolders) => OpResult {
                        ok: true,
                        aborted: false,
                        warning: true,
                        message: tr!("Folders copied. Sync again to review the remaining differences.").into(),
                    },
                    Err(error) if !cancel.is_requested() => {
                        log::warn!("cloud saves for {app}: {error:#}");
                        OpResult { ok: false, aborted: false, warning: false, message: error.to_string() }
                    }
                    _ => OpResult { ok: false, aborted: true, warning: false, message: tr!("Cancelled").into() },
                }
            },
            |_, _, _| {},
        );
    }
}
