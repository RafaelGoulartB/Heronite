use std::path::{Path, PathBuf};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::clients::Client;
use heronite_data::sideload_uninstall::{guess_game_folder, plan, uninstall, UninstallInput, UninstallPlan};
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
            g.details.install_path.as_deref(),
            g.game.install.install_path.as_deref(),
            g.game.folder_name.as_deref(),
            g.game.install.executable.as_deref(),
            g.meta.as_ref().and_then(|m| m.remapped_executable.as_deref()),
        ];
        out.extend(raw.into_iter().flatten().map(str::trim).filter(|p| Path::new(p).is_absolute()).map(PathBuf::from));
    }
    out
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
    }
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
            value: t.removable(),
            disabled: !t.removable(),
            note: Some(match &t.blocked {
                Some(why) => why.clone(),
                None => tr!("Only this game uses it. Save files that are not backed up are lost.").into(),
            }),
        });
    }
    spec.confirm = Some(tr!("Uninstall").into());
    spec.danger = true;
    spec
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
        let job = job_for(&lib, &game);
        let paths = self.data_paths.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (job, plan) = cx
                .background_spawn(async move {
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
                    if has_files {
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
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let out = uninstall(&paths, &job.input(), delete_files, delete_prefix).map_err(|e| format!("{e:#}"))?;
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
                        this.show_toast(tr!("{title} was uninstalled", title), false, cx);
                    }
                    Err(err) => this.show_toast(tr!("Could not uninstall {title}: {err}", title, err), true, cx),
                }
                this.reload(cx);
            })
            .ok();
        })
        .detach();
    }
}
