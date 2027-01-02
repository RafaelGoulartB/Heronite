//! A download can contain several programs, just a setup program, or no
//! recognizable executable. Only an explicit setup action runs anything.

use std::path::{Path, PathBuf};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::Game;
use heronite_data::{game_config, CollectionGame, DataPaths};
use heronite_i18n::tr;
use heronite_installer::pc::{candidates, is_setup};

use super::CollectionView;
use crate::console::browser::PickKind;
use crate::console::kit::{self, u};
use crate::console::layers::{open_browser, HasLayer};
use crate::console::list::{ListNav, Outcome, Row};
use crate::console::{hint, Btn, Hint, Layer, Pad, PadHook, PadTarget};
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::services::extensions::{pc_client, pc_download_allowed, pc_install_root, pc_link, pc_pending, pc_plan, pc_select};
use crate::theme;
use crate::ui::controls::{action_button, button, card_box, error_box, ButtonKind};
use crate::ui::dialog::{dialog, title_of, DialogProps};
use crate::ui::fields::{choose_path, meta_text, paragraph, select_field};

// Limit the work per frame even for archives with thousands of executables.
// Browse still accepts candidates beyond the first page.
const MAX_SUGGESTIONS: usize = 128;

impl CollectionView {
    /// Only offer a lookup for supported Windows clients. Reading their
    /// files requires a separate user action, even for an install request.
    pub(in crate::collection) fn continue_pc_install(
        &mut self,
        game: &CollectionGame,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(game) = self.game_for(&game.key) else { return false };
        let pending = pc_pending(&game);
        if pending.is_none() && !pc_client::supported(&game) {
            return false;
        }
        let host = cx.weak_entity();
        let view = cx.new(|cx| {
            let mut view = FinishDialog {
                host,
                game,
                paths: self.data_paths.clone(),
                download: None,
                selected: None,
                busy: None,
                error: None,
                notice: None,
                open: false,
                list: ListNav::default(),
                layer: Layer::default(),
            };
            if let Some((root, platform, standalone)) = pending {
                view.scan(root, platform, standalone, cx);
            }
            view
        });
        self.open_dialog(view.clone(), cx);
        self.dialog_hook = Some(PadHook::new(&view));
        true
    }
}

struct Download {
    root: PathBuf,
    /// All paths in this list are relative to root.
    programs: Vec<PathBuf>,
    setup: Option<PathBuf>,
    prefix: Option<PathBuf>,
}

impl Download {
    fn new(root: PathBuf, mut programs: Vec<PathBuf>, standalone: bool) -> Self {
        // A standalone installer is always unpacked as setup.exe in the root.
        // Never substitute another program if that file disappeared.
        let setup = programs.iter().find(|p| is_setup(p) && (!standalone || p.as_path() == Path::new("setup.exe"))).cloned();
        programs.retain(|p| !is_setup(p));
        Self { root, programs, setup, prefix: None }
    }

    /// A manual pick of a suggested file still belongs to the download.
    fn relative(&self, path: &Path) -> Option<PathBuf> {
        let rel = path.strip_prefix(&self.root).ok()?;
        self.programs.iter().find(|p| p.as_path() == rel).cloned()
    }

    fn note(&self) -> Option<String> {
        if let Some(prefix) = &self.prefix {
            Some(tr!("Setup runs in the Wine prefix at {prefix}.", prefix = prefix.display()))
        } else if self.programs.len() > MAX_SUGGESTIONS {
            Some(tr!("Showing the first {count} programs. Browse to choose another.", count = MAX_SUGGESTIONS))
        } else {
            None
        }
    }
}

/// A sync can replace a title or its owner while a decision is pending.
fn still_current(host: &CollectionView, game: &CollectionGame) -> bool {
    let Some(current) = host.game_for(&game.key) else { return false };
    let (Some(now), Some(before)) = (current.meta.as_deref(), game.meta.as_deref()) else { return false };
    !current.installed
        && !host.is_running(&game.key)
        && now.plugin_id == before.plugin_id
        && now.store_game_id == before.store_game_id
        && now.title == before.title
        && pc_plan(&current) == pc_plan(game)
}

fn check_client_access(game: &CollectionGame) -> Result<(), String> {
    if pc_client::supported(game) && pc_download_allowed(game) {
        Ok(())
    } else {
        Err(tr!("This store can no longer look for installed games.").into())
    }
}

struct FinishDialog {
    host: WeakEntity<CollectionView>,
    game: Game,
    paths: DataPaths,
    /// None for a Windows client lookup or match.
    download: Option<Download>,
    /// Absolute. Always the file Play would launch, never the installer.
    selected: Option<PathBuf>,
    busy: Option<&'static str>,
    error: Option<String>,
    notice: Option<String>,
    open: bool,
    list: ListNav,
    layer: Layer,
}

impl EventEmitter<DialogEvent> for FinishDialog {}

impl FinishDialog {
    fn current(&mut self, cx: &mut Context<Self>) -> bool {
        if self.host.upgrade().is_some_and(|host| still_current(host.read(cx), &self.game)) {
            return true;
        }
        self.busy = None;
        self.error = Some(tr!("The game changed. Open Install again.").into());
        cx.notify();
        false
    }

    fn scan(&mut self, root: PathBuf, platform: String, standalone: bool, cx: &mut Context<Self>) {
        self.busy = Some(tr!("Looking for game files…"));
        let (paths, app) = (self.paths.clone(), self.game.app_name.clone());
        cx.spawn(async move |this, cx| {
            let (download, error) = cx
                .background_spawn(async move {
                    let (files, error) = match candidates(&root, &platform) {
                        Ok(files) => (files, None),
                        Err(e) => (Vec::new(), Some(e)),
                    };
                    let mut download = Download::new(root, files, standalone);
                    if cfg!(target_os = "linux") && download.setup.is_some() {
                        let home = crate::env::home().unwrap_or_default();
                        let settings = game_config::load_game(&paths, &app, &home);
                        download.prefix =
                            settings.get("winePrefix").and_then(|v| v.as_str()).map(PathBuf::from).filter(|p| p.is_absolute());
                    }
                    (download, error)
                })
                .await;
            this.update(cx, |this, cx| {
                this.busy = None;
                this.error = error;
                this.download = Some(download);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn detect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = Some(tr!("Checking for an existing installation…"));
        self.error = None;
        cx.notify();
        let game = self.game.clone();
        cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    check_client_access(&game)?;
                    Ok::<_, String>(pc_client::detect(&game).filter(|p| !is_setup(p)))
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match found {
                    Ok(Some(file)) => this.selected = Some(file),
                    Ok(None) => {
                        this.host.update(cx, |host, cx| host.show_toast(tr!("No matching installation was found."), false, cx)).ok();
                        this.other_action(window, cx);
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Replace this dialog with the discard confirmation or a fresh download.
    fn other_action(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (host, game, discard) = (self.host.clone(), self.game.clone(), self.download.is_some());
        cx.emit(DialogEvent::Close);
        window.defer(cx, move |window, cx| {
            host.update(cx, |host, cx| {
                if !still_current(host, &game) {
                    host.show_toast(tr!("The game changed. Open Install again."), true, cx);
                } else if discard {
                    host.ask_pc_uninstall(&game, window, cx);
                } else {
                    host.prompt_pc_download(&game, window, cx);
                }
            })
            .ok();
        });
    }

    fn pick(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        self.open = false;
        self.notice = None;
        if is_setup(&file) {
            self.selected = None;
            self.error = Some(tr!("Select the installed game's executable instead of setup.exe.").into());
        } else {
            self.selected = Some(file);
            self.error = None;
        }
        cx.notify();
    }

    fn pick_candidate(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(files) = &self.download else { return };
        if let Some(path) = files.programs.get(index) {
            self.pick(files.root.join(path), cx);
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || !self.current(cx) {
            return;
        }
        if self.download.is_none() && self.selected.is_none() {
            self.detect(window, cx);
            return;
        }
        let Some(file) = self.selected.clone().filter(|p| !is_setup(p)) else { return };
        let relative = self.download.as_ref().and_then(|d| d.relative(&file));
        let root = self.download.as_ref().map(|d| d.root.clone());
        let (paths, game, host) = (self.paths.clone(), self.game.clone(), self.host.clone());
        let app_name = game.app_name.clone();
        self.busy = Some(tr!("Saving…"));
        self.error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if root.is_none() {
                        check_client_access(&game)?;
                        if pc_client::detect(&game).as_ref() != Some(&file) {
                            return Err(tr!("No matching installation was found.").to_string());
                        }
                    } else if pc_install_root(&paths, &game.app_name) != root {
                        return Err(tr!("The game changed. Open Install again.").to_string());
                    }
                    match relative {
                        Some(path) => pc_select(&paths, &game.app_name, &path),
                        None => pc_link(&paths, &game.app_name, &file),
                    }
                })
                .await;
            if result.is_ok() {
                host.update(cx, |host, cx| {
                    crate::system::shortcuts::spawn_on_game_added(cx, &host.data_paths, "sideload", &app_name, |host, outcome, cx| {
                        if let Some(m) = outcome.summary() {
                            host.show_toast(m.text, m.error, cx);
                        }
                    });
                })
                .ok();
            }
            if this
                .update(cx, |this, cx| {
                    this.busy = None;
                    match result {
                        Ok(()) => cx.emit(DialogEvent::ChangedAndClose),
                        Err(e) => this.error = Some(e),
                    }
                    cx.notify();
                })
                .is_err()
            {
                // Escape can dismiss the form while the library is being written.
                host.update(cx, |host, cx| host.reload(cx)).ok();
            }
        })
        .detach();
        cx.notify();
    }

    fn run_setup(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() || !self.current(cx) {
            return;
        }
        let Some(files) = &self.download else { return };
        let Some(setup) = files.setup.clone() else { return };
        let (root, paths, app) = (files.root.clone(), self.paths.clone(), self.game.app_name.clone());
        self.busy = Some(tr!("Running setup…"));
        self.error = None;
        self.notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    // Recheck links and file type after the user has reviewed the path.
                    if pc_install_root(&paths, &app).as_ref() != Some(&root) || !candidates(&root, "windows")?.contains(&setup) {
                        return Err(tr!("The downloaded installer is no longer available.").to_string());
                    }
                    let home = crate::env::home().unwrap_or_default();
                    let map = game_config::load_game(&paths, &app, &home);
                    let exe = root.join(setup).into_os_string().into_string().map_err(|_| tr!("Invalid installer path.").to_string())?;
                    Ok((paths, home, map, exe))
                })
                .await;
            // Closing the prompt during the check cancels the launch.
            if !this.update(cx, |this, cx| this.current(cx)).unwrap_or(false) {
                return;
            }
            let result = match result {
                Ok((paths, home, map, exe)) => crate::dialogs::add_game::run_setup(paths, home, map, exe).await,
                Err(e) => Err(e),
            };
            this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(message) => this.notice = Some(message),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn intro(&self) -> &'static str {
        if let Some(busy) = self.busy {
            return busy;
        }
        match &self.download {
            None if self.selected.is_none() => {
                tr!("Heronite can check your store client's local installation list. You can review the path before linking a match.")
            }
            None if self.game.meta.as_deref().is_some_and(|m| m.source == "ext:humble") => {
                tr!("The Humble app lists a game with the same title. Check that this is the right executable before linking it.")
            }
            None => tr!(
                "This may be an existing installation. Check the path before linking it. Your other launcher will keep managing its files."
            ),
            Some(d) if d.setup.is_some() => {
                tr!("Only run setup if you trust this download. When it finishes, choose the installed game's executable.")
            }
            Some(d) if d.programs.is_empty() => tr!("No game executable was found. Browse to the program that starts the game."),
            Some(_) => tr!("Choose the program that starts the game. You can also browse to an existing copy."),
        }
    }

    fn other_label(&self) -> &'static str {
        if self.download.is_some() {
            tr!("Discard download…")
        } else if self.selected.is_none() {
            tr!("Download")
        } else {
            tr!("Download instead")
        }
    }

    fn confirm_label(&self) -> &'static str {
        if self.download.is_some() {
            tr!("Finish installation")
        } else if self.selected.is_none() {
            tr!("Look for an existing installation")
        } else {
            tr!("Link installation")
        }
    }

    fn can_confirm(&self) -> bool {
        self.download.is_none() || self.selected.is_some()
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        if self.busy.is_none() {
            if let Some(files) = &self.download {
                for (i, path) in files.programs.iter().take(MAX_SUGGESTIONS).enumerate() {
                    rows.push(Row::action(format!("program:{i}"), path.display().to_string()));
                }
                rows.push(Row::action("browse", tr!("Browse for executable…")).icon(Icon::FolderOpen));
                if let Some(setup) = &files.setup {
                    rows.push(
                        Row::action("setup", tr!("Run setup")).desc(files.root.join(setup).display().to_string()).icon(Icon::PlayArrow),
                    );
                }
            }
            rows.push(Row::action("confirm", self.confirm_label()).enabled(self.can_confirm()).icon(Icon::Check));
            let other = Row::action("other", self.other_label());
            rows.push(if self.download.is_some() { other.danger() } else { other });
        }
        rows.push(Row::action("cancel", tr!("Cancel")));
        rows
    }

    fn render_console(&mut self) -> AnyElement {
        let rows = self.rows();
        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(u(12.))
            .child(kit::body_text(self.intro()))
            .children(self.download.as_ref().and_then(Download::note).map(kit::body_text))
            .children(self.selected.as_ref().map(|file| kit::body_text(file.display().to_string()).text_color(theme::text_primary())))
            .children(self.error.clone().map(|e| kit::body_text(e).text_color(theme::danger_text())))
            .children(self.notice.clone().map(kit::body_text))
            .child(self.list.render("console-pc-finish", &rows, !self.layer.is_open()).flex_1().min_h_0());
        div().absolute().inset_0().child(kit::modal(self.game.title.clone(), 780., body)).children(self.layer.view()).into_any_element()
    }
}

impl HasLayer for FinishDialog {
    fn layer_mut(&mut self) -> &mut Layer {
        &mut self.layer
    }
}

impl PadTarget for FinishDialog {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        let rows = self.rows();
        match self.list.on_pad(pad, &rows) {
            Outcome::Activate(id) => match id.as_ref() {
                "cancel" => cx.emit(DialogEvent::Close),
                "confirm" => self.confirm(window, cx),
                "other" => self.other_action(window, cx),
                "setup" => self.run_setup(cx),
                "browse" => {
                    let root = self.download.as_ref().map(|d| d.prefix.as_deref().unwrap_or(&d.root));
                    open_browser(
                        &mut self.layer,
                        tr!("Select the executable"),
                        PickKind::File(Vec::new()),
                        root,
                        window,
                        cx,
                        |this, file, _, cx| this.pick(file, cx),
                    );
                }
                _ => {
                    if let Some(i) = id.strip_prefix("program:").and_then(|s| s.parse().ok()) {
                        self.pick_candidate(i, cx);
                    }
                }
            },
            Outcome::Ignored => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        self.layer.hints(cx).unwrap_or_else(|| vec![hint(Btn::A, tr!("Select")), hint(Btn::B, tr!("Cancel"))])
    }
}

impl Render for FinishDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console();
        }
        let ready = self.busy.is_none();
        let mut body = card_box().py(px(14.)).gap(px(12.)).child(paragraph(self.intro()));
        if let Some(files) = &self.download {
            if let Some(setup) = &files.setup {
                body = body.child(meta_text(files.root.join(setup).display().to_string())).child(div().flex().child(action_button(
                    "pc-setup",
                    ButtonKind::Glass,
                    tr!("Run setup"),
                    ready,
                    cx.listener(|this, _, _, cx| this.run_setup(cx)),
                )));
            } else {
                body = body.child(meta_text(files.root.display().to_string()));
            }
            body = body.children(files.note().map(meta_text));
            if !files.programs.is_empty() {
                let selected = self.selected.as_ref().and_then(|p| p.strip_prefix(&files.root).ok());
                let options = files
                    .programs
                    .iter()
                    .take(MAX_SUGGESTIONS)
                    .map(|p| (p.display().to_string().into(), Some(p.as_path()) == selected))
                    .collect();
                let shown = selected.map(|p| p.display().to_string()).unwrap_or_else(|| tr!("Choose a downloaded program").into());
                body = body.child(select_field(
                    "pc-program",
                    None,
                    shown,
                    !ready,
                    self.open,
                    options,
                    cx,
                    |this, _, cx| {
                        this.open = !this.open;
                        cx.notify();
                    },
                    |this, i, _, cx| this.pick_candidate(i, cx),
                ));
            }
            body = body.child(div().flex().child(action_button(
                "pc-browse",
                ButtonKind::Glass,
                tr!("Browse for executable…"),
                ready,
                cx.listener(|_, _, window, cx| {
                    choose_path(window, cx, false, tr!("Select the executable"), |this: &mut Self, file, _, cx| this.pick(file.into(), cx));
                }),
            )));
        }
        body = body
            .children(self.selected.as_ref().map(|file| paragraph(file.display().to_string()).font_family(theme::FONT_MONO)))
            .children(self.error.clone().map(error_box))
            .children(self.notice.clone().map(paragraph));
        let mut footer = div().flex().flex_wrap().flex_1().items_center().gap(px(10.));
        if ready {
            footer = footer.child(
                button("pc-other", ButtonKind::Ghost, self.other_label())
                    .on_click(cx.listener(|this, _, window, cx| this.other_action(window, cx))),
            );
        }
        footer = footer
            .child(div().flex_1())
            .child(button("pc-cancel", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close))));
        if ready {
            footer = footer.child(action_button(
                "pc-finish-confirm",
                ButtonKind::Primary,
                self.confirm_label(),
                self.can_confirm(),
                cx.listener(|this, _, window, cx| this.confirm(window, cx)),
            ));
        }
        let weak = cx.weak_entity();
        dialog(
            DialogProps::new("pc-finish", Icon::Download, title_of(tr!("Install"), &self.game.title), 640.),
            body.into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                weak.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn setup_is_never_a_game_and_only_the_expected_file_can_run_for_a_standalone_download() {
        let standalone = Download::new("root".into(), vec!["setup.exe".into()], true);
        assert_eq!(standalone.setup.as_deref(), Some(Path::new("setup.exe")));
        assert!(standalone.programs.is_empty());
        assert!(standalone.relative(Path::new("root/setup.exe")).is_none());

        let missing = Download::new("root".into(), vec!["other/Setup.EXE".into()], true);
        assert!(missing.setup.is_none());
        assert!(missing.programs.is_empty());
    }

    #[test]
    fn only_downloaded_programs_are_saved_as_relative_paths() {
        let files = Download::new("root".into(), vec!["Game/Setup.EXE".into(), "Game/Play.exe".into(), "Game/Play64.exe".into()], false);
        assert_eq!(files.programs, ["Game/Play.exe", "Game/Play64.exe"].map(PathBuf::from));
        assert_eq!(files.relative(Path::new("root/Game/Play.exe")), Some("Game/Play.exe".into()));
        for file in ["root/Game/Setup.EXE", "root/custom.exe", "root/../Game/Play.exe", "other/Game/Play.exe"] {
            assert!(files.relative(Path::new(file)).is_none());
        }
    }
}
