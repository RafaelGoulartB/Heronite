use std::path::{Path, PathBuf};

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_mods::install::normalize_install_folder;

use super::{ModsPanel, Tab};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button_sm, button_sm_enabled, ButtonKind};
use crate::ui::dialog::{dialog_scrolled, DialogProps};
use crate::ui::fields::{self, input_box_with};

enum Target {
    Add(PathBuf),
    Reinstall(String),
    GameDefault,
}

struct FolderBrowser {
    path: PathBuf,
    // None while the directory is being read.
    folders: Option<Result<Vec<String>, String>>,
}

pub(super) struct Placement {
    target: Target,
    name: String,
    input: Entity<InputState>,
    root: Option<PathBuf>,
    browser: Option<FolderBrowser>,
    error: Option<String>,
}

pub(super) fn is_zip(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

impl ModsPanel {
    pub(super) fn add_picked_mod(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if is_zip(&path) && !path.is_dir() {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            self.open_placement(Target::Add(path), name, "", window, cx);
        } else {
            self.install_paths(vec![path], cx);
        }
    }

    pub(super) fn edit_zip_folder(&mut self, id: String, name: &str, folder: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.open_placement(Target::Reinstall(id), name.to_string(), folder.unwrap_or_default(), window, cx);
    }

    pub(super) fn browse_game_mod_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.links.root.read(cx).value().to_string();
        self.open_placement(Target::GameDefault, self.game.title.clone(), &folder, window, cx);
        self.browse_placement(PathBuf::new(), cx);
    }

    fn open_placement(&mut self, target: Target, name: String, folder: &str, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.snapshot(cx);
        let root = view.and_then(|view| view.g.info.game_dir);
        let input = fields::new_input(window, cx, folder, tr!("Use default"));
        self.placement = Some(Placement { target, name, input, root, browser: None, error: None });
        cx.notify();
    }

    fn browse_placement(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(placement) = self.placement.as_mut() else { return };
        let Some(root) = &placement.root else { return };
        let id = placement.input.entity_id();
        let dir = root.join(&path);
        placement.browser = Some(FolderBrowser { path: path.clone(), folders: None });
        crate::ui::scroll_of("mods-placement", cx).set_offset(point(px(0.), px(0.)));
        cx.spawn(async move |this, cx| {
            let folders = cx.background_spawn(async move { list_folders(&dir) }).await;
            this.update(cx, |this, cx| {
                if let Some(p) = this.placement.as_mut().filter(|p| p.input.entity_id() == id) {
                    if let Some(b) = p.browser.as_mut().filter(|b| b.path == path) {
                        b.folders = Some(folders);
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn commit_placement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(placement) = self.placement.as_mut() else { return };
        let text = placement.input.read(cx).value();
        let folder = if text.trim().is_empty() { Ok(None) } else { normalize_install_folder(text.trim()).map(Some) };
        let folder = match folder {
            Ok(folder) => folder,
            Err(message) => {
                placement.error = Some(message);
                cx.notify();
                return;
            }
        };
        let placement = self.placement.take().unwrap();
        let key = self.key.clone();
        match placement.target {
            Target::Add(path) => {
                self.service.update(cx, |s, cx| s.install_zip(&key, path, folder, cx));
                self.tab = Tab::Installed;
            }
            Target::Reinstall(id) => self.service.update(cx, |s, cx| s.reinstall_in(&key, id, folder, cx)),
            Target::GameDefault => {
                self.links.root.update(cx, |input, cx| input.set_value(folder.unwrap_or_default(), window, cx));
                self.commit_links(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn placement_dialog(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let placement = self.placement.as_ref()?;
        let action = match placement.target {
            Target::Add(_) => tr!("Install"),
            Target::Reinstall(_) => tr!("Reinstall"),
            Target::GameDefault => tr!("Done"),
        };
        let mut body = div().flex().flex_col().gap(px(9.));
        if let Some(browser) = &placement.browser {
            body = body.child(self.placement_folders(browser, cx));
        } else {
            let browse = button_sm_enabled("mods-placement-browse", ButtonKind::Glass, tr!("Browse"), placement.root.is_some())
                .on_click(cx.listener(|this, _, _, cx| this.browse_placement(PathBuf::new(), cx)));
            body = body.child(input_box_with(&placement.input, browse.into_any_element())).child(
                div().text_sm().text_color(theme::text_muted()).child(tr!("A folder inside the game folder. Blank uses the default.")),
            );
        }
        if let Some(error) = &placement.error {
            body = body.child(div().text_sm().text_color(theme::danger_text()).child(error.clone()));
        }
        let footer = div()
            .flex()
            .justify_end()
            .gap(px(8.))
            .child(button_sm("mods-placement-cancel", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                this.placement = None;
                cx.notify();
            })))
            .child(button_sm_enabled("mods-placement-apply", ButtonKind::Primary, action, placement.browser.is_none()).on_click(
                cx.listener(|this, _, window, cx| {
                    if this.placement.as_ref().is_some_and(|p| p.browser.is_none()) {
                        this.commit_placement(window, cx);
                    }
                }),
            ));
        let width = (f32::from(crate::ui::content_size(window).width) - 24.).clamp(280., 490.);
        let scroll = crate::ui::scroll_of("mods-placement", cx);
        let entity = cx.entity().downgrade();
        Some(dialog_scrolled(
            DialogProps::new("mods-placement", Icon::FolderOpen, tr!("Install folder"), width).lead(placement.name.clone()).priority(50),
            &scroll,
            body.into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                entity
                    .update(cx, |this, cx| {
                        this.placement = None;
                        cx.notify();
                    })
                    .ok();
            },
        ))
    }

    fn placement_folders(&self, browser: &FolderBrowser, cx: &mut Context<Self>) -> Div {
        let path = &browser.path;
        let label = if path.as_os_str().is_empty() { tr!("Game folder").to_string() } else { path.display().to_string() };
        let parent = path.parent().map(Path::to_path_buf);
        let selection = path.clone();
        let can_select = browser.folders.as_ref().is_some_and(Result::is_ok);
        let mut list = div().flex().flex_col().gap(px(4.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().flex_1().min_w_0().truncate().text_sm().child(label))
                .child(button_sm_enabled("mods-placement-up", ButtonKind::Ghost, tr!("Up"), parent.is_some()).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some(parent) = &parent {
                            this.browse_placement(parent.clone(), cx);
                        }
                    },
                )))
                .child(button_sm_enabled("mods-placement-use", ButtonKind::Glass, tr!("Use this folder"), can_select).on_click(
                    cx.listener(move |this, _, window, cx| {
                        if !can_select {
                            return;
                        }
                        let Some(placement) = this.placement.as_mut() else { return };
                        let parts: Vec<_> = selection.iter().filter_map(|part| part.to_str()).collect();
                        let path = if parts.is_empty() { ".".to_string() } else { parts.join("/") };
                        placement.input.update(cx, |input, cx| input.set_value(path, window, cx));
                        placement.browser = None;
                        placement.error = None;
                        if matches!(placement.target, Target::GameDefault) {
                            this.commit_placement(window, cx);
                        } else {
                            cx.notify();
                        }
                    }),
                )),
        );
        match &browser.folders {
            Some(Ok(folders)) => {
                list = list.children(folders.iter().enumerate().map(|(i, name)| {
                    let sub = path.join(name);
                    button_sm(SharedString::from(format!("mods-placement-folder-{i}")), ButtonKind::Ghost, name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| this.browse_placement(sub.clone(), cx)))
                }));
            }
            Some(Err(err)) => list = list.child(tr!("Cannot open this folder: {err}", err)),
            None => list = list.child(tr!("Loading…")),
        }
        list.child(button_sm("mods-placement-back", ButtonKind::Ghost, tr!("Back")).on_click(cx.listener(|this, _, _, cx| {
            if let Some(placement) = &mut this.placement {
                placement.browser = None;
                cx.notify();
            }
        })))
    }
}

fn list_folders(dir: &Path) -> Result<Vec<String>, String> {
    let mut folders: Vec<_> = std::fs::read_dir(dir)
        .map_err(|err| err.to_string())?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|ty| ty.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| normalize_install_folder(name).is_ok_and(|normalized| normalized == *name))
        .collect();
    folders.sort_by_key(|name| name.to_lowercase());
    Ok(folders)
}
