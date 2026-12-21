mod console;
mod orphan;
mod render;

pub use orphan::OrphanSaveDialog;

use std::path::PathBuf;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::Game;
use heronite_data::models::{LearnedSavePath, SavesMode};
use heronite_data::{settings, DataPaths};
use heronite_emulation::saves::restore::undo;
use heronite_emulation::saves::{
    apply_restore, backup_for_game, delete_backup, list_backups, ludusavi, plan_restore, set_locked, set_name, steam_game_running,
    target_for_game, BackupEntry, BackupReason, RestoreOutcome, RestoreTarget, SavesBackupResult, SavesEnv, SavesGame,
};
use heronite_emulation::settings_ext::{remove_learned_save, set_saves_auto_backup_override};
use heronite_i18n::tr;
use heronite_launch::SystemProbe;

use super::settings_panel::logic::{GameFacts, RunKind};
use render::Preview;

/// What the manual backup says when it finished.
enum BackupOutcome {
    Message(String),
    Error(String),
    Done { message: String },
}

fn describe(result: &SavesBackupResult, title: &str) -> BackupOutcome {
    if result.skipped_reason.as_deref() == Some("already-running") {
        return BackupOutcome::Message(tr!("A save backup is already running. Wait a moment and try again.").into());
    }
    if let (Some(error), false) = (&result.error, result.ran) {
        return BackupOutcome::Error(error.clone());
    }
    if !result.ran {
        if let Some(reason) = result.skipped_reason.as_deref() {
            return BackupOutcome::Message(match reason {
                "no-saves" => tr!("No save files were found for this game.").into(),
                "disabled" => tr!("Backups are turned off in Settings → Saves.").into(),
                "off-for-game" => tr!("Automatic backup is off for this game.").into(),
                _ => tr!("No backup was made.").into(),
            });
        }
    }
    match result.backup_path.as_deref().filter(|p| !p.is_empty()) {
        Some(path) => BackupOutcome::Done { message: tr!("Saved a backup for {name} in {path}.", name = title, path = path) },
        None => BackupOutcome::Done { message: tr!("Saved a backup for {name}.", name = title) },
    }
}

/// What the tab knows once loaded.
pub(crate) struct Loaded {
    target: RestoreTarget,
    backups: Vec<BackupEntry>,
    undo: Option<undo::UndoRecord>,
}

impl Loaded {
    fn find(&self, key: &BackupKey) -> Option<&BackupEntry> {
        self.backups.iter().find(|b| key.is(b))
    }

    fn find_mut(&mut self, key: &BackupKey) -> Option<&mut BackupEntry> {
        self.backups.iter_mut().find(|b| key.is(b))
    }
}

/// One backup, wherever it is in the list. The list is read again after a
/// backup, a delete or a refresh and its order shifts (the newest comes
/// first), so the selection, the name being typed and the delete being
/// confirmed keep the path, the id and the date instead of a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BackupKey {
    path: PathBuf,
    id: String,
    when: String,
}

impl BackupKey {
    fn of(b: &BackupEntry) -> Self {
        Self { path: b.path.clone(), id: b.id.clone(), when: b.when.clone() }
    }

    fn is(&self, b: &BackupEntry) -> bool {
        b.path == self.path && b.id == self.id && b.when == self.when
    }
}

enum Load {
    Idle,
    Loading,
    Failed(String),
    Ready(Box<Loaded>),
}

enum Stage {
    List,
    Planning,
    Plan(Box<Preview>),
    Restoring,
    Done(RestoreOutcome),
}

pub struct SaveBackupsView {
    paths: DataPaths,
    game: SavesGame,
    installed: bool,
    steam_app_id: Option<String>,
    load: Load,
    backup: Option<BackupKey>,
    stage: Stage,
    working: bool,
    notice: Option<(String, bool)>,
    renaming: Option<(BackupKey, Entity<InputState>, Subscription)>,
    confirm_delete: Option<BackupKey>,
    console_backup: Option<BackupKey>,
    console_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
    auto_backup_global: bool,
    auto_backup: Option<bool>,
    /// Backups no library game owns: no automatic-backup choice.
    orphan: bool,
    /// Save locations learned for this game (shown for user correction).
    learned: Vec<LearnedSavePath>,
}

/// The per-game automatic backup choices: as in Settings, on, off.
pub(super) const AUTO_BACKUP_CHOICES: [Option<bool>; 3] = [None, Some(true), Some(false)];

pub(super) fn auto_backup_label(choice: Option<bool>) -> &'static str {
    match choice {
        None => tr!("As in Settings"),
        Some(true) => tr!("On"),
        Some(false) => tr!("Off"),
    }
}

impl EventEmitter<()> for SaveBackupsView {}

fn save_kind(game: &Game) -> Option<RunKind> {
    let g = &game.game;
    let launch_kind = game.launch_kind.as_deref().unwrap_or("");
    let platform = g.install.platform.clone().unwrap_or_default().to_ascii_lowercase();
    if launch_kind == "emulator" || platform == "browser" || g.rest.get("browserUrl").is_some_and(|v| !v.is_null() && v != "") {
        return None;
    }
    if cfg!(windows) {
        return windows_save_kind(game, &platform);
    }
    if game.installed {
        return Some(GameFacts::of(game).run_kind).filter(|k| !matches!(k, RunKind::None | RunKind::Client));
    }
    Some(if game.steam_launch_id.as_deref().is_some_and(|s| !s.is_empty()) {
        RunKind::Steam
    } else if platform.contains("linux") || (platform.is_empty() && g.is_linux_native == Some(true)) {
        RunKind::Native
    } else if platform.contains("mac") || platform == "osx" {
        return None;
    } else {
        RunKind::Wine
    })
}

fn windows_save_kind(game: &Game, platform: &str) -> Option<RunKind> {
    if game.steam_launch_id.as_deref().is_some_and(|s| !s.is_empty()) {
        return Some(RunKind::Steam);
    }
    if game.installed {
        return Some(GameFacts::of(game).run_kind).filter(|k| *k == RunKind::Native);
    }
    let other_system = platform.contains("linux")
        || platform.contains("mac")
        || platform == "osx"
        || (platform.is_empty() && game.game.is_linux_native == Some(true));
    (!other_system).then_some(RunKind::Native)
}

/// Whether a game gets the tab (installed or not).
pub fn has_tab(game: &Game) -> bool {
    heronite_platform::supported(heronite_platform::Feature::SaveBackups) && save_kind(game).is_some()
}

impl SaveBackupsView {
    pub fn new(paths: DataPaths, game: &Game) -> Self {
        let saves = settings::load(&paths).map(|s| s.saves).unwrap_or_default();
        let auto_backup_global = saves.mode() == SavesMode::Auto;
        let auto_backup = saves.auto_backup_override(&game.runner, &game.app_name);
        let learned = saves.learned_for(&game.runner, &game.app_name).to_vec();
        Self {
            paths,
            game: SavesGame {
                app_name: game.app_name.clone(),
                title: game.title.clone(),
                runner: game.runner.clone(),
                steam_app_id: game.steam_launch_id.clone().filter(|s| !s.is_empty()),
            },
            installed: game.installed,
            steam_app_id: game.steam_launch_id.clone().filter(|s| !s.is_empty()),
            load: Load::Idle,
            backup: None,
            stage: Stage::List,
            working: false,
            notice: None,
            renaming: None,
            confirm_delete: None,
            console_backup: None,
            console_list: Default::default(),
            layer: Default::default(),
            auto_backup_global,
            auto_backup,
            orphan: false,
            learned,
        }
    }

    /// The backups of a save no library game owns.
    pub fn new_orphan(paths: DataPaths, orphan: &crate::services::saves::OrphanSave) -> Self {
        let saves = settings::load(&paths).map(|s| s.saves).unwrap_or_default();
        Self {
            paths,
            game: SavesGame { app_name: orphan.app.clone(), title: orphan.title.clone(), runner: String::new(), steam_app_id: None },
            installed: false,
            steam_app_id: None,
            load: Load::Idle,
            backup: None,
            stage: Stage::List,
            working: false,
            notice: None,
            renaming: None,
            confirm_delete: None,
            console_backup: None,
            console_list: Default::default(),
            layer: Default::default(),
            auto_backup_global: saves.mode() == SavesMode::Auto,
            auto_backup: None,
            orphan: true,
            learned: Vec::new(),
        }
    }

    pub(super) fn auto_backup_summary(&self) -> &'static str {
        match (self.auto_backup, self.auto_backup_global) {
            (None, true) => tr!("On, as in Settings → Saves."),
            (None, false) => tr!("Off, as in Settings → Saves."),
            (Some(true), _) => tr!("On for this game, whatever Settings → Saves says."),
            (Some(false), _) => tr!("Off for this game, whatever Settings → Saves says."),
        }
    }

    pub(super) fn set_auto_backup_choice(&mut self, choice: Option<bool>, cx: &mut Context<Self>) {
        if self.auto_backup == choice {
            return;
        }
        let prev = self.auto_backup;
        self.auto_backup = choice;
        cx.notify();
        let (paths, runner, app_name) = (self.paths.clone(), self.game.runner.clone(), self.game.app_name.clone());
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { set_saves_auto_backup_override(&paths, &runner, &app_name, choice) }).await;
            this.update(cx, |v, cx| {
                if let Err(err) = res {
                    v.auto_backup = prev;
                    v.notice = Some((tr!("Could not save the setting: {error}", error = format!("{err:#}")), true));
                } else {
                    cx.emit(());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The tab became visible: reads the backups the first time.
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        if matches!(self.load, Load::Idle) {
            self.reload(cx);
        }
    }

    fn loaded(&self) -> Option<&Loaded> {
        match &self.load {
            Load::Ready(l) => Some(l),
            _ => None,
        }
    }

    fn loaded_mut(&mut self) -> Option<&mut Loaded> {
        match &mut self.load {
            Load::Ready(l) => Some(l),
            _ => None,
        }
    }

    /// The backup picked in the list, else its newest.
    pub(crate) fn selected_key(&self) -> Option<BackupKey> {
        let l = self.loaded()?;
        let picked = self.backup.as_ref().filter(|k| l.find(k).is_some());
        picked.cloned().or_else(|| l.backups.first().map(BackupKey::of))
    }

    fn busy(&self) -> bool {
        self.working || matches!(self.stage, Stage::Planning | Stage::Restoring)
    }

    fn background<R: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&SavesEnv) -> R + Send + 'static,
        done: impl FnOnce(&mut Self, R, &mut Context<Self>) + 'static,
    ) {
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let probe = SystemProbe;
                    let env = SavesEnv::new(&paths, &probe);
                    job(&env)
                })
                .await;
            this.update(cx, |v, cx| {
                done(v, result, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads the game's folders and its backups again.
    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        self.load = Load::Loading;
        let game = self.game.clone();
        cx.notify();
        self.background(
            cx,
            move |env| -> Result<Loaded, String> {
                let target = target_for_game(env, &game);
                let backups = list_backups(env, &game);
                let undo = undo::latest(&env.paths.save_restore_undo(), &game.app_name);
                Ok(Loaded { target, backups, undo })
            },
            |v, result, cx| {
                v.load = match result {
                    Ok(l) => {
                        // Drop what points at a backup that is gone.
                        let gone = |k: &Option<BackupKey>| k.as_ref().is_some_and(|k| l.find(k).is_none());
                        if gone(&v.backup) {
                            v.backup = None;
                        }
                        if gone(&v.confirm_delete) {
                            v.confirm_delete = None;
                        }
                        if gone(&v.console_backup) {
                            v.console_backup = None;
                        }
                        if v.renaming.as_ref().is_some_and(|(k, _, _)| l.find(k).is_none()) {
                            v.renaming = None;
                        }
                        Load::Ready(Box::new(l))
                    }
                    Err(e) => Load::Failed(e),
                };
                v.apply_debug_env(cx);
            },
        );
    }

    fn apply_debug_env(&mut self, cx: &mut Context<Self>) {
        let Some(value) = crate::env::value("HERONITE_DEBUG_BACKUPS") else { return };
        let which = value.split_once('@').map_or(value.as_str(), |(which, _)| which);
        if which == "plan" && matches!(self.stage, Stage::List) {
            self.start_restore(cx);
        }
    }

    pub(crate) fn pick_backup(&mut self, key: BackupKey, cx: &mut Context<Self>) {
        self.backup = Some(key);
        cx.notify();
    }

    fn running_now(&self, cx: &App) -> bool {
        crate::services::session::is_running(cx, &self.game.app_name)
    }

    /// Previews the restore of the selected backup.
    pub(crate) fn start_restore(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if self.running_now(cx) {
            self.notice = Some((tr!("Close the game before restoring a save.").into(), true));
            cx.notify();
            return;
        }
        let Some(key) = self.selected_key() else { return };
        let Some(entry) = self.loaded().and_then(|l| l.find(&key)).cloned() else { return };
        let game = self.game.clone();
        self.stage = Stage::Planning;
        self.notice = None;
        cx.notify();
        self.background(
            cx,
            move |env| plan_restore(env, &game, &entry),
            |v, result, _| match result {
                Ok(plan) => v.stage = Stage::Plan(Box::new(Preview::new(plan))),
                Err(e) => {
                    v.stage = Stage::List;
                    v.notice = Some((e, true));
                }
            },
        );
        self.console_list.reset();
    }

    /// Picks or leaves out every file of the backup.
    pub(crate) fn toggle_all(&mut self, cx: &mut Context<Self>) {
        if let Stage::Plan(preview) = &mut self.stage {
            let on = !preview.plan.files.iter().all(|f| f.selected);
            for f in preview.plan.files.iter_mut() {
                f.selected = on;
            }
        }
        cx.notify();
    }

    pub(crate) fn back_to_list(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.stage, Stage::Planning | Stage::Restoring) {
            self.stage = Stage::List;
            self.console_list.reset();
            cx.notify();
        }
    }

    /// Restores the files picked in the preview.
    pub(crate) fn confirm_restore(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.stage, Stage::Plan(_)) {
            return;
        }
        if self.running_now(cx) {
            self.notice = Some((tr!("Close the game before restoring a save.").into(), true));
            cx.notify();
            return;
        }
        let Stage::Plan(preview) = std::mem::replace(&mut self.stage, Stage::Restoring) else { return };
        let plan = preview.plan.clone();
        let app_name = self.game.app_name.clone();
        let steam = self.steam_app_id.clone();
        self.notice = None;
        cx.notify();
        self.background(
            cx,
            move |env| {
                if steam.as_deref().is_some_and(steam_game_running) {
                    return Err(tr!("Close the game before restoring a save.").to_string());
                }
                apply_restore(&plan, &env.paths.save_restore_undo(), &app_name)
            },
            move |v, result, _| match result {
                Ok(outcome) => {
                    if let (Some(record), Load::Ready(l)) = (&outcome.undo, &mut v.load) {
                        l.undo = Some(record.clone());
                    }
                    v.stage = Stage::Done(outcome);
                }
                Err(e) => {
                    log::error!("Save restore failed: {e}");
                    v.notice = Some((e, true));
                    // A restore stopped part-way keeps its undo copy: back to
                    // the list, where Undo is.
                    let latest = undo::latest(&v.paths.save_restore_undo(), &v.game.app_name);
                    let mut kept = false;
                    if let Load::Ready(l) = &mut v.load {
                        kept = latest.as_ref().map(|r| &r.dir) != l.undo.as_ref().map(|r| &r.dir);
                        l.undo = latest;
                    }
                    v.stage = if kept { Stage::List } else { Stage::Plan(preview) };
                }
            },
        );
        self.console_list.reset();
    }

    /// Puts back what the last restore replaced.
    pub(crate) fn undo_last(&mut self, cx: &mut Context<Self>) {
        let Some(record) = self.loaded().and_then(|l| l.undo.clone()) else { return };
        if self.busy() {
            return;
        }
        if self.running_now(cx) {
            self.notice = Some((tr!("Close the game before restoring a save.").into(), true));
            cx.notify();
            return;
        }
        let steam = self.steam_app_id.clone();
        self.working = true;
        cx.notify();
        self.background(
            cx,
            move |_| {
                if steam.as_deref().is_some_and(steam_game_running) {
                    return Err(tr!("Close the game before restoring a save.").to_string());
                }
                undo::undo(&record).map_err(|e| format!("{e:#}"))
            },
            |v, result, _| {
                v.working = false;
                v.notice = Some(match result {
                    Ok(n) => {
                        (heronite_i18n::trn!(n, "Undone: {n} file is back as it was.", "Undone: {n} files are back as they were."), false)
                    }
                    Err(e) => (e, true),
                });
                if let Load::Ready(l) = &mut v.load {
                    l.undo = undo::latest(&v.paths.save_restore_undo(), &v.game.app_name);
                }
                if matches!(v.stage, Stage::Done(_)) {
                    v.stage = Stage::List;
                }
            },
        );
    }

    /// Locks or unlocks a backup.
    pub(crate) fn toggle_lock(&mut self, key: BackupKey, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(entry) = self.loaded().and_then(|l| l.find(&key)).cloned() else { return };
        if entry.read_only() {
            return;
        }
        let lock = !entry.locked;
        self.working = true;
        cx.notify();
        self.background(
            cx,
            move |_| set_locked(&entry, lock),
            move |v, result, _| {
                v.working = false;
                match result {
                    Ok(()) => {
                        if let Some(b) = v.loaded_mut().and_then(|l| l.find_mut(&key)) {
                            b.locked = lock;
                        }
                    }
                    Err(e) => v.notice = Some((e, true)),
                }
            },
        );
    }

    fn backup_name(&self, key: &BackupKey) -> String {
        self.loaded().and_then(|l| l.find(key)).map(|b| b.comment.clone()).unwrap_or_default()
    }

    /// Desktop: shows a text field for the backup's name.
    pub(crate) fn start_rename(&mut self, key: BackupKey, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.backup_name(&key);
        let input = crate::ui::fields::new_input(window, cx, &current, tr!("Name this backup (\u{201c}Before the last boss\u{201d})"));
        input.update(cx, |s, cx| s.focus(window, cx));
        let sub = cx.subscribe_in(&input, window, |v, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                v.save_rename(cx);
            }
        });
        self.renaming = Some((key, input, sub));
        self.confirm_delete = None;
        cx.notify();
    }

    pub(crate) fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        self.renaming = None;
        cx.notify();
    }

    pub(crate) fn save_rename(&mut self, cx: &mut Context<Self>) {
        let Some((key, input, _)) = self.renaming.take() else { return };
        let name = input.read(cx).value().trim().to_string();
        self.set_backup_name(key, name, cx);
    }

    /// Saves a backup's name; empty clears it.
    pub(crate) fn set_backup_name(&mut self, key: BackupKey, name: String, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(entry) = self.loaded().and_then(|l| l.find(&key)).cloned() else {
            self.notice = Some((tr!("This backup is not in the folder any more.").into(), true));
            cx.notify();
            return;
        };
        if entry.read_only() {
            return;
        }
        self.working = true;
        cx.notify();
        let saved = name.trim().to_string();
        self.background(
            cx,
            move |_| set_name(&entry, &name),
            move |v, result, _| {
                v.working = false;
                match result {
                    Ok(()) => {
                        if let Some(b) = v.loaded_mut().and_then(|l| l.find_mut(&key)) {
                            b.comment = saved;
                        }
                    }
                    Err(e) => v.notice = Some((e, true)),
                }
            },
        );
    }

    pub(crate) fn ask_delete(&mut self, key: BackupKey, cx: &mut Context<Self>) {
        self.confirm_delete = Some(key);
        self.renaming = None;
        cx.notify();
    }

    pub(crate) fn cancel_delete(&mut self, cx: &mut Context<Self>) {
        self.confirm_delete = None;
        cx.notify();
    }

    /// Deletes the backup asked about, then reads the list again.
    pub(crate) fn delete_confirmed(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(key) = self.confirm_delete.take() else { return };
        let Some(entry) = self.loaded().and_then(|l| l.find(&key)).cloned() else {
            self.notice = Some((tr!("This backup is not in the folder any more.").into(), true));
            cx.notify();
            return;
        };
        self.working = true;
        self.console_backup = None;
        cx.notify();
        self.background(
            cx,
            move |_| delete_backup(&entry),
            |v, result, cx| {
                v.working = false;
                match result {
                    Ok(()) => {
                        v.notice = Some((tr!("Backup deleted.").into(), false));
                        v.reload(cx);
                        cx.emit(());
                    }
                    Err(e) => v.notice = Some((e, true)),
                }
            },
        );
    }

    fn refresh_learned(&mut self) {
        self.learned =
            settings::load(&self.paths).map(|s| s.saves.learned_for(&self.game.runner, &self.game.app_name).to_vec()).unwrap_or_default();
    }

    /// User correction: forget a location learned from a session diff.
    pub(crate) fn forget_learned(&mut self, root: String, path: String, cx: &mut Context<Self>) {
        match remove_learned_save(&self.paths, &self.game.runner, &self.game.app_name, &root, &path) {
            Ok(_) => {
                self.refresh_learned();
                self.notice = Some((tr!("Forgot this save location.").into(), false));
            }
            Err(e) => {
                self.notice = Some((tr!("Could not forget the save location: {error}", error = format!("{e:#}")), true));
            }
        }
        cx.notify();
    }

    /// Imports the game's save locations from Ludusavi's manifest
    /// (`~/.config/ludusavi/manifest.yaml`) as verified learned locations.
    pub(crate) fn import_ludusavi(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let game = self.game.clone();
        self.working = true;
        self.notice = None;
        cx.notify();
        self.background(
            cx,
            move |env| ludusavi::import_for_game(env, &game),
            |v, n, cx| {
                v.working = false;
                v.notice = Some((
                    if n > 0 {
                        tr!("Imported {n} save location(s) from Ludusavi.", n = n)
                    } else {
                        tr!("No new save locations found in Ludusavi's manifest.").into()
                    },
                    false,
                ));
                v.refresh_learned();
                v.reload(cx);
            },
        );
    }

    /// Backs the saves up now (the same as the card's menu item).
    pub(crate) fn backup_now(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let game = self.game.clone();
        let title = game.title.clone();
        self.working = true;
        self.notice = None;
        cx.notify();
        self.background(
            cx,
            move |env| backup_for_game(env, &game, BackupReason::Manual),
            move |v, result, cx| {
                v.working = false;
                v.notice = Some(match describe(&result, &title) {
                    BackupOutcome::Done { message } | BackupOutcome::Message(message) => (message, false),
                    BackupOutcome::Error(e) => (e, true),
                });
                if result.ran {
                    v.backup = None;
                    v.reload(cx);
                    cx.emit(());
                }
            },
        );
    }
}

impl Render for SaveBackupsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console(window, cx);
        }
        self.render_desktop(window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // `gpui_kit::*` above brings GPUI's own `test` macro.
    use core::prelude::v1::test;
    use heronite_emulation::saves::restore::RestoreTarget;
    use heronite_emulation::saves::{BackupEntry, BackupFormat, SavesBackupResult};
    use std::fs;

    fn outcome_text(result: &SavesBackupResult, title: &str) -> (&'static str, String) {
        match describe(result, title) {
            BackupOutcome::Message(m) => ("message", m),
            BackupOutcome::Error(e) => ("error", e),
            BackupOutcome::Done { message } => ("done", message),
        }
    }

    #[test]
    fn describe_reports_skips_failures_and_successes() {
        let running =
            SavesBackupResult { skipped_reason: Some("already-running".into()), error: Some("boom".into()), ..Default::default() };
        assert_eq!(
            outcome_text(&running, "Game"),
            ("message", heronite_i18n::tr!("A save backup is already running. Wait a moment and try again.").to_string()),
            "an in-flight backup is reported before any error"
        );

        let failed = SavesBackupResult { error: Some("disk full".into()), ..Default::default() };
        assert_eq!(outcome_text(&failed, "Game"), ("error", "disk full".to_string()));

        for (reason, expected) in [
            ("no-saves", heronite_i18n::tr!("No save files were found for this game.")),
            ("disabled", heronite_i18n::tr!("Backups are turned off in Settings → Saves.")),
            ("off-for-game", heronite_i18n::tr!("Automatic backup is off for this game.")),
            ("something-else", heronite_i18n::tr!("No backup was made.")),
        ] {
            let result = SavesBackupResult { skipped_reason: Some(reason.into()), ..Default::default() };
            assert_eq!(outcome_text(&result, "Game"), ("message", expected.to_string()), "reason {reason}");
        }

        let with_path = SavesBackupResult { ran: true, backup_path: Some("/b/1".into()), ..Default::default() };
        let expected = heronite_i18n::tr!("Saved a backup for {name} in {path}.", name = "Game", path = "/b/1");
        assert_eq!(outcome_text(&with_path, "Game"), ("done", expected));

        let no_path = SavesBackupResult { ran: true, ..Default::default() };
        let expected = heronite_i18n::tr!("Saved a backup for {name}.", name = "Game");
        assert_eq!(outcome_text(&no_path, "Game"), ("done", expected));

        let silent = SavesBackupResult::default();
        let expected = heronite_i18n::tr!("Saved a backup for {name}.", name = "Game");
        assert_eq!(outcome_text(&silent, "Game"), ("done", expected), "no skip reason and no path still says done");
    }

    #[test]
    fn auto_backup_labels_match_each_choice() {
        assert_eq!(auto_backup_label(None), heronite_i18n::tr!("As in Settings"));
        assert_eq!(auto_backup_label(Some(true)), heronite_i18n::tr!("On"));
        assert_eq!(auto_backup_label(Some(false)), heronite_i18n::tr!("Off"));
    }

    #[test]
    fn backup_keys_select_one_entry_across_reloads() {
        let entry = |id: &str, path: &str, when: &str| BackupEntry {
            format: BackupFormat::Own,
            id: id.into(),
            path: PathBuf::from(path),
            when: when.into(),
            mode: "manual".into(),
            files: 1,
            bytes: 10,
            comment: String::new(),
            locked: false,
            app: "g".into(),
            title: "Game".into(),
        };
        let b1 = entry("b1", "/saves/1", "2026-01-01");
        let b2 = entry("b2", "/saves/2", "2026-02-01");
        let unit = BackupKey::of(&b1);
        assert!(unit.is(&b1));
        assert_ne!(unit, BackupKey::of(&b2));

        let mut other_id = b1.clone();
        other_id.id = "b9".into();
        assert!(!unit.is(&other_id));
        let mut other_path = b1.clone();
        other_path.path = PathBuf::from("/saves/9");
        assert!(!unit.is(&other_path));
        let mut other_when = b1.clone();
        other_when.when = "2026-03-01".into();
        assert!(!unit.is(&other_when));

        let key2 = BackupKey::of(&b2);
        let mut loaded = Loaded { target: RestoreTarget::default(), backups: vec![b1, b2], undo: None };
        assert_eq!(loaded.find(&key2).map(|b| b.id.as_str()), Some("b2"));
        assert!(loaded.find(&unit).is_some());
        assert!(loaded.find(&BackupKey::of(&entry("b3", "/saves/3", "2026-03-01"))).is_none());
        loaded.find_mut(&key2).unwrap().comment = "renamed".into();
        assert_eq!(loaded.backups[1].comment, "renamed");
    }

    #[test]
    fn orphan_views_follow_the_saves_mode_and_ignore_per_game_choices() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        fs::create_dir_all(paths.collection_settings().parent().unwrap()).unwrap();
        fs::write(&paths.collection_settings(), r#"{"saves":{"mode":"manual","autoBackupOn":["sideload:x"]}}"#).unwrap();
        let orphan = crate::services::saves::OrphanSave {
            key: "save:abc".into(),
            title: "Old Game".into(),
            app: "app1".into(),
            when: "2026-01-01T00:00:00Z".into(),
            count: 2,
        };
        let mut view = SaveBackupsView::new_orphan(paths.clone(), &orphan);
        assert!(view.orphan);
        assert_eq!(view.auto_backup, None, "orphans have no per-game auto-backup choice");
        assert!(!view.auto_backup_global);
        assert_eq!(view.game.app_name, "app1");
        assert_eq!(view.game.title, "Old Game");
        assert_eq!(view.game.runner, "");
        assert_eq!(view.game.steam_app_id, None);
        assert!(!view.installed);
        assert!(view.learned.is_empty());
        assert_eq!(view.auto_backup_summary(), heronite_i18n::tr!("Off, as in Settings → Saves."));
        view.auto_backup = Some(true);
        assert_eq!(view.auto_backup_summary(), heronite_i18n::tr!("On for this game, whatever Settings → Saves says."));
        view.auto_backup = Some(false);
        assert_eq!(view.auto_backup_summary(), heronite_i18n::tr!("Off for this game, whatever Settings → Saves says."));

        fs::write(&paths.collection_settings(), r#"{"saves":{"mode":"auto"}}"#).unwrap();
        let auto_view = SaveBackupsView::new_orphan(paths.clone(), &orphan);
        assert!(auto_view.auto_backup_global);
        assert_eq!(auto_view.auto_backup_summary(), heronite_i18n::tr!("On, as in Settings → Saves."));
    }
}
