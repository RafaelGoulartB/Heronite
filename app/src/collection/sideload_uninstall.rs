mod pc_finish;

use std::path::{Path, PathBuf};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::clients::Client;
use heronite_data::sideload_uninstall::{guess_game_folder, plan, uninstall, UninstallInput, UninstallOutcome, UninstallPlan};
use heronite_data::{CollectionGame, DataPaths, Library};
use heronite_launch::native::{effective_platform, Platform};
use heronite_launch::SystemProbe;

use super::CollectionView;
use crate::dialogs::epic_confirm::{Confirm, EpicConfirmDialog, Toggle};
use heronite_i18n::tr;

/// What the uninstall needs, read from the library on the UI thread.
#[derive(Clone)]
struct Job {
    app_name: String,
    runner: String,
    title: String,
    home: String,
    folder: Option<PathBuf>,
    windows: bool,
    others: Vec<PathBuf>,
    /// Heronite downloaded it: `folder` is its own, and only what was downloaded goes unless asked.
    recomp: bool,
    /// Never allow editing the folder of a managed game or deleting linked files.
    pc: bool,
    external: bool,
}

impl Job {
    fn input(&self) -> UninstallInput<'_> {
        UninstallInput {
            app_name: &self.app_name,
            home: &self.home,
            folder: self.folder.as_deref(),
            windows: self.windows,
            others: &self.others,
        }
    }
}

pub(crate) fn can_uninstall_local(game: &CollectionGame) -> bool {
    if crate::services::extensions::pc_has_record(game) {
        return true;
    }
    if game.client().is_some() || game.is_xbox() {
        return game.installed;
    }
    // A store extension's ROM Heronite downloaded (it can download it again); one with no plan is not offered.
    if crate::services::extensions::can_remove_rom(game) {
        return true;
    }
    game.runner == "sideload"
        && game.installed
        && game.steam_launch_id.is_none()
        && !matches!(game.launch_kind.as_deref(), Some("steam-uri" | "emulator" | heronite_data::launchers::LAUNCH_KIND))
        && !game.game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("browser"))
        && executable(game).is_some()
}

fn executable(game: &CollectionGame) -> Option<String> {
    game.meta
        .as_ref()
        .and_then(|m| m.remapped_executable.clone())
        .or_else(|| game.game.install.executable.clone())
        .filter(|e| Path::new(e.trim()).is_absolute())
}

fn other_paths(lib: &Library, app_name: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for g in lib.games.iter().filter(|g| g.app_name != app_name) {
        let raw = [
            g.install_path(),
            g.game.install.install_path.as_deref(),
            g.game.folder_name.as_deref(),
            g.game.install.executable.as_deref(),
            g.meta.as_ref().and_then(|m| m.remapped_executable.as_deref()),
        ];
        out.extend(raw.into_iter().flatten().map(str::trim).filter(|p| Path::new(p).is_absolute()).map(PathBuf::from));
    }
    out
}

fn uninstall_pc(paths: &DataPaths, job: &Job, delete_files: bool, delete_prefix: bool) -> anyhow::Result<UninstallOutcome> {
    let _guard = crate::services::extensions::store_pc::commit_guard();
    if crate::services::extensions::pc_install_root(paths, &job.app_name) != job.folder || (delete_files && job.folder.is_none()) {
        anyhow::bail!(tr!("The game folder changed. Try again."));
    }
    let out = uninstall(paths, &job.input(), delete_files, delete_prefix)?;
    crate::services::extensions::pc_clear(paths, &job.app_name)?;
    Ok(out)
}

fn job_for(lib: &Library, game: &CollectionGame) -> Job {
    let exe = executable(game).unwrap_or_default();
    let folder = guess_game_folder(Path::new(exe.trim()));
    let windows = effective_platform(&game.game, game.meta.as_deref(), &exe, &SystemProbe) == Platform::Windows;
    Job {
        app_name: game.app_name.clone(),
        runner: game.runner.clone(),
        title: game.title.clone(),
        home: crate::env::home().unwrap_or_default(),
        folder,
        windows,
        others: other_paths(lib, &game.app_name),
        recomp: false,
        pc: false,
        external: false,
    }
}

fn external_install(root: Option<&Path>, program: Option<&Path>, prefix: Option<&Path>) -> bool {
    let Some(root) = root else { return true };
    program.is_some_and(|file| !file.as_os_str().is_empty() && !file.starts_with(root) && !prefix.is_some_and(|p| file.starts_with(p)))
}

fn confirm_spec(job: &Job, plan: &UninstallPlan) -> Confirm {
    let mut spec = Confirm::new(
        "local-uninstall",
        tr!("Uninstall"),
        tr!(
            "Do you want to uninstall \"{title}\"?\nIt stays in Collection with its playtime and status, marked as not installed.",
            title = job.title
        ),
    );
    match &plan.files {
        Some(t) if job.pc => {
            if job.external {
                spec.message = tr!("Unlink {title} from this installation? Its files stay on disk.", title = job.title);
                spec.confirm = Some(tr!("Unlink").into());
            }
            spec.toggles.push(Toggle {
                label: tr!("Delete the downloaded game folder and its contents").into(),
                value: t.removable(),
                disabled: !t.removable(),
                note: t.blocked.clone(),
            });
            spec.text = Some(t.path.display().to_string());
        }
        None if job.pc => {
            spec.message = tr!("Unlink {title} from this installation? Its files stay on disk.", title = job.title);
            spec.confirm = Some(tr!("Unlink").into());
        }
        Some(t) if job.recomp => {
            let kept = tr!("Otherwise what you and the game put in {path} stays there.", path = t.path.display());
            spec.toggles.push(Toggle {
                label: tr!("Delete its saves, settings and your copy of the game too").into(),
                value: false,
                disabled: !t.removable(),
                note: Some(t.blocked.clone().unwrap_or(kept)),
            });
        }
        Some(t) => {
            spec.toggles.push(Toggle {
                label: tr!("Delete the game files").into(),
                value: t.removable(),
                disabled: false,
                note: Some(match &t.blocked {
                    Some(why) => why.clone(),
                    None => tr!("Everything in the folder below is deleted. This can't be undone.").into(),
                }),
            });
            spec.path = Some((tr!("Game folder").into(), t.path.display().to_string(), tr!("Choose the game folder").into()));
        }
        None => {
            spec.message.push('\n');
            spec.message.push_str(tr!("The game folder was not found on this computer."));
        }
    }
    if let Some(t) = &plan.prefix {
        spec.toggles.push(Toggle {
            label: tr!("Remove prefix: {path}", path = t.path.display()),
            // A recomp's saves may be in it, and they are kept unless asked otherwise.
            value: t.removable() && !job.recomp,
            disabled: !t.removable(),
            note: Some(match &t.blocked {
                Some(why) => why.clone(),
                None => tr!("Only this game uses it. Save files that are not backed up are lost.").into(),
            }),
        });
    }
    spec.confirm.get_or_insert_with(|| tr!("Uninstall").into());
    spec.danger = true;
    spec
}

/// [`uninstall`] of a recomp: its files are Heronite's to delete, `everything` in its folder or only
/// what was downloaded.
fn uninstall_recomp(paths: &DataPaths, job: &Job, everything: bool, delete_prefix: bool) -> anyhow::Result<UninstallOutcome> {
    if let Some(why) = plan(paths, &job.input()).files.and_then(|f| f.blocked).filter(|_| everything) {
        anyhow::bail!(why);
    }
    heronite_recomp::remove(paths, &job.app_name, everything, || uninstall(paths, &job.input(), false, delete_prefix))
}

impl CollectionView {
    /// Checks what can be deleted (off the UI thread), then asks.
    pub(super) fn open_sideload_uninstall(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(lib) = self.lib.clone() else { return };
        let Some(game) = lib.get(key).cloned() else { return };
        if self.playing.contains_key(&game.app_name) {
            self.show_toast(tr!("{title} is running. Close the game to uninstall it.", title = game.title), true, cx);
            return;
        }
        let recomps = crate::services::recomps::started(cx);
        if recomps.is_some_and(|s| s.read(cx).downloading(&game.app_name)) {
            self.show_toast(tr!("{title} is being updated. Cancel the download to uninstall it.", title = game.title), true, cx);
            return;
        }
        if let Some(client) = game.client() {
            self.ask_client_uninstall(&game.title, client, window, cx);
            return;
        }
        if game.is_xbox() {
            self.ask_xbox_uninstall(&game.title, window, cx);
            return;
        }
        if crate::services::extensions::can_remove_rom(&game) {
            self.ask_store_rom_uninstall(&game, window, cx);
            return;
        }
        if crate::services::extensions::pc_has_record(&game) {
            self.ask_pc_uninstall(&game, window, cx);
            return;
        }
        let mut job = job_for(&lib, &game);
        let paths = self.data_paths.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (job, plan) = cx
                .background_spawn(async move {
                    if let Some(recomp) = heronite_recomp::installed::of_game(&paths, &job.app_name).filter(|r| r.installed) {
                        // One another launcher keeps is a game like any other: its files are not Heronite's.
                        (job.recomp, job.folder) = (recomp.kept_by().is_none(), Some(recomp.folder));
                    }
                    let p = plan(&paths, &job.input());
                    (job, p)
                })
                .await;
            this.update_in(cx, |this, window, cx| this.ask_sideload_uninstall(job, plan, window, cx)).ok();
        })
        .detach();
        cx.notify();
    }

    /// A store client's game is uninstalled in the client: offers to open it.
    fn ask_client_uninstall(&mut self, title: &str, client: Client, window: &mut Window, cx: &mut Context<Self>) {
        let name = client.name();
        let mut spec = Confirm::new(
            "client-uninstall",
            tr!("Uninstall"),
            tr!("\"{title}\" belongs to {client}, so {client} uninstalls it. Open {client} to uninstall it there?", title, client = name),
        );
        spec.confirm = Some(tr!("Open {client}", client = name));
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |_, cx| {
                    let svc = crate::services::clients(cx);
                    svc.update(cx, |s, cx| s.open(client, cx));
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    /// A game of the Xbox app is uninstalled there: offers to open it.
    fn ask_xbox_uninstall(&mut self, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = heronite_data::xbox::NAME;
        let mut spec = Confirm::new(
            "xbox-uninstall",
            tr!("Uninstall"),
            tr!("\"{title}\" belongs to {client}, so {client} uninstalls it. Open {client} to uninstall it there?", title, client = name),
        );
        spec.confirm = Some(tr!("Open {client}", client = name));
        let weak = cx.entity().downgrade();
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |_, cx| {
                    if let Err(e) = crate::services::xbox_library::open_xbox_app(true) {
                        let text = tr!("Could not open the Xbox app: {error}", error = e);
                        weak.update(cx, |this, cx| this.show_toast(text, true, cx)).ok();
                    }
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    /// A store extension's ROM: its file is deleted, the game stays listed (Install downloads it again).
    fn ask_store_rom_uninstall(&mut self, game: &CollectionGame, window: &mut Window, cx: &mut Context<Self>) {
        let rom = game.meta.as_deref().and_then(|m| m.roms.as_ref()?.first().map(|r| r.path.clone())).unwrap_or_default();
        let mut spec = Confirm::new(
            "store-rom-uninstall",
            tr!("Uninstall"),
            tr!(
                "Do you want to uninstall \"{title}\"?\nIts ROM file is deleted. It stays in Collection with its playtime and status, and Install downloads it again.",
                title = game.title
            ),
        );
        spec.text = (!rom.is_empty()).then_some(rom);
        spec.confirm = Some(tr!("Uninstall").into());
        spec.danger = true;
        let (paths, app_name, title, runner) = (self.data_paths.clone(), game.app_name.clone(), game.title.clone(), game.runner.clone());
        let weak = cx.entity().downgrade();
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |_, cx| {
                    let (paths, app_name, title, runner) = (paths.clone(), app_name.clone(), title.clone(), runner.clone());
                    weak.update(cx, |_, cx| {
                        cx.spawn(async move |this, cx| {
                            let result = cx
                                .background_spawn(async move {
                                    crate::services::extensions::remove_rom(&paths, &app_name)?;
                                    let shortcuts = crate::system::shortcuts::remove_shortcuts(&paths, &runner, &app_name);
                                    log::info!("shortcuts of {app_name}: {shortcuts:?}");
                                    Ok::<_, String>(())
                                })
                                .await;
                            this.update(cx, |this, cx| {
                                match result {
                                    Ok(()) => this.show_toast(tr!("{title} was uninstalled", title), false, cx),
                                    Err(err) => this.show_toast(tr!("Could not uninstall {title}: {err}", title, err), true, cx),
                                }
                                this.reload(cx);
                            })
                            .ok();
                        })
                        .detach();
                    })
                    .ok();
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    fn ask_pc_uninstall(&mut self, game: &CollectionGame, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lib) = &self.lib else { return };
        let mut job = job_for(lib, game);
        job.pc = true;
        let program = executable(game).map(PathBuf::from);
        let paths = self.data_paths.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (job, p) = cx
                .background_spawn(async move {
                    job.folder = crate::services::extensions::pc_install_root(&paths, &job.app_name);
                    // Setup may install into this game's Wine prefix rather
                    // than the folder holding setup.exe. The normal prefix
                    // plan still blocks shared/default folders.
                    let mut p = plan(&paths, &job.input());
                    job.external = external_install(job.folder.as_deref(), program.as_deref(), p.prefix.as_ref().map(|p| p.path.as_path()));
                    if job.external {
                        job.windows = false;
                        p.prefix = None;
                    }
                    (job, p)
                })
                .await;
            this.update_in(cx, |this, window, cx| this.ask_sideload_uninstall(job, p, window, cx)).ok();
        })
        .detach();
    }

    fn ask_sideload_uninstall(&mut self, job: Job, plan: UninstallPlan, window: &mut Window, cx: &mut Context<Self>) {
        let spec = confirm_spec(&job, &plan);
        let has_files = plan.files.is_some();
        let has_prefix = plan.prefix.is_some();
        let weak = cx.entity().downgrade();
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |choice, cx| {
                    let mut toggles = choice.toggles.iter().copied();
                    let delete_files = has_files && toggles.next().unwrap_or(false);
                    let delete_prefix = has_prefix && toggles.next().unwrap_or(false);
                    let mut job = job.clone();
                    if has_files && !job.recomp && !job.pc {
                        job.folder = Some(PathBuf::from(choice.path.trim()));
                    }
                    weak.update(cx, |this, cx| this.run_sideload_uninstall(job, delete_files, delete_prefix, cx)).ok();
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }

    fn run_sideload_uninstall(&mut self, job: Job, delete_files: bool, delete_prefix: bool, cx: &mut Context<Self>) {
        let paths: DataPaths = self.data_paths.clone();
        let title = job.title.clone();
        let external = job.external;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let out = if job.pc {
                        uninstall_pc(&paths, &job, delete_files, delete_prefix)
                    } else if job.recomp {
                        uninstall_recomp(&paths, &job, delete_files, delete_prefix)
                    } else {
                        uninstall(&paths, &job.input(), delete_files, delete_prefix)
                    };
                    let out = out.map_err(|e| format!("{e:#}"))?;
                    // Its launcher still has it: the page does not offer it again by itself.
                    if let Some(kept) = heronite_recomp::installed::of_game(&paths, &job.app_name).as_ref().and_then(|r| r.kept_by()) {
                        if let Err(e) = heronite_recomp::import::leave(&paths, &[kept.key()]) {
                            log::warn!("recomps: {}: {e:#}", job.app_name);
                        }
                    }
                    // Shortcuts to a game that is gone only break; failures only log.
                    let shortcuts = crate::system::shortcuts::remove_shortcuts(&paths, &job.runner, &job.app_name);
                    log::info!("shortcuts of {}: {shortcuts:?}", job.app_name);
                    if crate::system::shortcuts::is_added_to_steam(&paths, &job.runner, &job.app_name) {
                        let steam = crate::system::shortcuts::remove_from_steam(&paths, &job.runner, &job.app_name);
                        log::info!("steam shortcut of {}: {steam:?}", job.app_name);
                    }
                    Ok::<_, String>(out)
                })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(out) => {
                        log::info!("uninstalled {title}: {out:?}");
                        let message = if external { tr!("{title} was unlinked", title) } else { tr!("{title} was uninstalled", title) };
                        this.show_toast(message, false, cx);
                    }
                    Err(err) => this.show_toast(tr!("Could not uninstall {title}: {err}", title, err), true, cx),
                }
                if let Some(recomps) = crate::services::recomps::started(cx) {
                    recomps.update(cx, |s, cx| s.reload_installed(cx));
                }
                this.reload(cx);
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod pc_uninstall_tests {
    use super::{external_install, Path};

    #[test]
    fn pc_setup_can_uninstall_its_own_prefix_but_external_links_stay_untouched() {
        let root = Some(Path::new("games/setup"));
        let prefix = Some(Path::new("wine/game"));
        let installed = Some(Path::new("wine/game/drive_c/play.exe"));
        assert!(!external_install(root, installed, prefix));
        assert!(external_install(None, installed, prefix));
        assert!(external_install(root, Some(Path::new("wine/game2/play.exe")), prefix));
        assert!(!external_install(root, Some(Path::new("games/setup/play.exe")), None));
    }
}
