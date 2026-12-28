use std::path::{Path, PathBuf};

use gpui_kit::base::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_mods::{catalog::InstalledMod, install::normalize_install_folder, providers::Zip};

use super::{ModsPanel, Tab, View};
use crate::icons::Icon;
use crate::services::mods::ModsEvent;
use crate::theme;
use crate::ui::controls::{button_sm, button_sm_enabled, ButtonKind};
use crate::ui::dialog::{dialog_scrolled, DialogProps};
use crate::ui::fields::{self, input_box_with, labeled};
use crate::ui::input_widget::Textarea;

pub(super) struct Placement {
    path: PathBuf,
    root: Option<PathBuf>,
    editor: Entity<FolderEditor>,
}

struct FolderEditor {
    input: Entity<InputState>,
    error: Option<String>,
}

fn folder_choice(value: &str) -> Result<Option<String>, String> {
    match value.trim() {
        "" => Ok(None),
        folder => normalize_install_folder(folder).map(Some),
    }
}

impl FolderEditor {
    fn new(folder: Option<&str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = fields::new_input(window, cx, folder.unwrap_or_default(), tr!("Use default"));
        cx.subscribe(&input, |editor, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                editor.error = None;
                cx.notify();
            }
        })
        .detach();
        Self { input, error: None }
    }

    fn set(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.input.update(cx, |input, cx| input.set_value(value.to_owned(), window, cx));
        cx.notify();
    }

    fn choice(&self, cx: &App) -> Result<Option<String>, String> {
        folder_choice(&self.input.read(cx).value())
    }
}

pub(super) fn is_zip(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

pub(super) fn selectable_game_path(id: &'static str, path: String, window: &mut Window, cx: &mut App) -> Textarea {
    let input = window.use_keyed_state(id, cx, |window, cx| {
        let mut input = TextareaState::new(window, cx).auto_grow(1, 8);
        input.set_value(path.clone(), window, cx);
        input.set_readonly(true, cx);
        input
    });
    if input.read(cx).value().as_str() != path.as_str() {
        input.update(cx, |input, cx| input.set_value(path, window, cx));
    }
    Textarea::new(&input).paddings(px(8.), px(2.)).w_full().text_size(px(12.5)).text_color(theme::text_muted())
}

impl ModsPanel {
    pub(super) fn add_picked_mod(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if is_zip(&path) && !path.is_dir() {
            let root = self.snapshot(cx).and_then(|view| view.g.info.game_dir);
            let editor = cx.new(|cx| FolderEditor::new(None, window, cx));
            cx.observe(&editor, |_, _, cx| cx.notify()).detach();
            self.placement = Some(Placement { path, root, editor });
            cx.notify();
        } else {
            self.install_paths(vec![path], cx);
        }
    }

    pub(super) fn browse_game_mod_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.snapshot(cx).and_then(|view| view.g.info.game_dir) else { return };
        choose_destination(root, window, cx, |this, folder, window, cx| match folder {
            Ok(folder) => {
                this.links.root.update(cx, |input, cx| input.set_value(folder, window, cx));
                this.commit_links(cx);
            }
            Err(message) => {
                let game_key = this.key.clone();
                this.service.update(cx, |_, cx| cx.emit(ModsEvent::Notice { game_key, message, error: true }));
            }
        });
    }

    fn folder_controls(
        &self,
        editor: &Entity<FolderEditor>,
        root: Option<&Path>,
        action: Option<Stateful<Div>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let root = root.map(Path::to_owned);
        let id = editor.entity_id();
        let weak = editor.downgrade();
        let browse = button_sm_enabled(("mods-placement-browse", id), ButtonKind::Glass, tr!("Browse"), root.is_some()).on_click(
            cx.listener(move |_, _, window, cx| {
                let Some(root) = root.clone() else { return };
                let weak = weak.clone();
                choose_destination(root, window, cx, move |_, result, window, cx| {
                    weak.update(cx, |editor, cx| match result {
                        Ok(folder) => editor.set(&folder, window, cx),
                        Err(message) => {
                            editor.error = Some(message);
                            cx.notify();
                        }
                    })
                    .ok();
                    cx.notify();
                });
            }),
        );
        let mut buttons = div().flex().flex_wrap().items_center().gap(px(6.));
        for (key, label, value) in [("inherit", tr!("Use default"), ""), ("game-root", tr!("Game folder"), ".")] {
            let editor = editor.clone();
            buttons = buttons.child(button_sm((key, id), ButtonKind::Glass, label).on_click(cx.listener(move |_, _, window, cx| {
                editor.update(cx, |editor, cx| editor.set(value, window, cx));
                cx.notify();
            })));
        }
        if let Some(action) = action {
            buttons = buttons.child(div().flex_1()).child(action);
        }
        let state = editor.read(cx);
        let error = state.error.clone().or_else(|| state.choice(cx).err());
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(input_box_with(&state.input, browse.into_any_element()))
            .children(error.map(|error| div().text_sm().text_color(theme::danger_text()).child(error)))
            .child(buttons)
    }

    pub(super) fn configured_folders(
        &self,
        group: &InstalledMod<'_>,
        v: &View,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let members = group.members();
        let mut packages = members.iter().map(|(_, m)| *m).filter(|m| Zip::configurable(m)).peekable();
        packages.peek()?;
        let root = v.g.info.game_dir.as_deref();
        let default = match v.g.info.profile.mod_root.as_str() {
            "" | "." => tr!("the game folder"),
            path => path,
        };
        let mut panel = fields::panel()
            .gap(px(10.))
            .child(crate::ui::controls::caption(tr!("Install folder")).m_0())
            .children(root.map(|root| {
                labeled(tr!("Game folder"), selectable_game_path("mods-config-game-path", root.display().to_string(), window, cx))
            }))
            .child(
                div()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .child(tr!("A folder inside the game's folder. Empty uses the usual one for this game: {folder}.", folder = default)),
            );
        for entry in packages {
            // One draft per installed package. Closing Configure or a successful
            // reinstall discards the draft. A failed reinstall keeps it editable.
            let key = format!("mods-zip-folder-{}-{:?}", entry.id, entry.install_folder);
            let editor = window.use_keyed_state(key, cx, |window, cx| FolderEditor::new(entry.install_folder.as_deref(), window, cx));
            let choice = editor.read(cx).choice(cx);
            let changed = choice.as_ref().is_ok_and(|folder| *folder != entry.install_folder);
            let id = entry.id.clone();
            let action = button_sm_enabled(format!("mods-zip-reinstall-{id}"), ButtonKind::Primary, tr!("Reinstall"), changed).when(
                changed,
                |button| {
                    button.on_click(cx.listener(move |this, _, _, cx| {
                        if let Ok(folder) = &choice {
                            this.service.update(cx, |service, cx| service.reinstall_in(&this.key, id.clone(), folder.clone(), cx));
                        }
                    }))
                },
            );
            let controls = self.folder_controls(&editor, root, Some(action), cx);
            panel = panel.child(if members.len() > 1 { labeled(entry.download_name().to_owned(), controls) } else { controls });
        }
        Some(panel)
    }

    fn commit_placement(&mut self, cx: &mut Context<Self>) {
        let Some(placement) = &self.placement else { return };
        let Ok(folder) = placement.editor.read(cx).choice(cx) else { return };
        let placement = self.placement.take().unwrap();
        self.service.update(cx, |s, cx| s.install_zip(&self.key, placement.path, folder, cx));
        self.tab = Tab::Installed;
        cx.notify();
    }

    pub(super) fn placement_dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let placement = self.placement.as_ref()?;
        let name = placement.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let path = placement.root.as_ref().map(|root| {
            labeled(tr!("Game folder"), selectable_game_path("mods-placement-game-path", root.display().to_string(), window, cx))
        });
        let body = div()
            .flex()
            .flex_col()
            .gap(px(9.))
            .children(path)
            .child(div().text_sm().text_color(theme::text_muted()).child(tr!("A folder inside the game folder. Blank uses the default.")))
            .child(self.folder_controls(&placement.editor, placement.root.as_deref(), None, cx));
        let footer = div()
            .flex()
            .justify_end()
            .gap(px(8.))
            .child(button_sm("mods-placement-cancel", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                this.placement = None;
                cx.notify();
            })))
            .child(
                button_sm("mods-placement-apply", ButtonKind::Primary, tr!("Install"))
                    .on_click(cx.listener(|this, _, _, cx| this.commit_placement(cx))),
            );
        let width = (f32::from(crate::ui::content_size(window).width) - 24.).clamp(280., 490.);
        let scroll = crate::ui::scroll_of("mods-placement", cx);
        let entity = cx.entity().downgrade();
        Some(dialog_scrolled(
            DialogProps::new("mods-placement", Icon::FolderOpen, tr!("Install folder"), width).lead(name).priority(50),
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
}

fn choose_destination(
    root: PathBuf,
    window: &mut Window,
    cx: &mut Context<ModsPanel>,
    done: impl FnOnce(&mut ModsPanel, Result<String, String>, &mut Window, &mut Context<ModsPanel>) + 'static,
) {
    fields::choose_path(window, cx, true, tr!("Use this folder"), move |_, path, window, cx| {
        cx.spawn_in(window, async move |this, cx| {
            let game_dir = root.clone();
            let relative = cx.background_spawn(async move { relative_destination(&game_dir, Path::new(&path)) }).await;
            this.update_in(cx, |this, window, cx| {
                if this.snapshot(cx).and_then(|view| view.g.info.game_dir).as_ref() == Some(&root) {
                    done(this, relative, window, cx);
                }
            })
            .ok();
        })
        .detach();
    });
}

fn relative_destination(root: &Path, selected: &Path) -> Result<String, String> {
    let invalid = || tr!("Choose a folder inside the game folder.").to_string();
    let root = root.canonicalize().map_err(|_| invalid())?;
    let selected = selected.canonicalize().map_err(|_| invalid())?;
    if !selected.is_dir() {
        return Err(invalid());
    }
    let relative = selected.strip_prefix(root).map_err(|_| invalid())?;
    let mut parts = Vec::new();
    for part in relative.iter() {
        let part = part.to_str().filter(|part| !part.contains('\\')).ok_or_else(invalid)?;
        parts.push(part);
    }
    normalize_install_folder(&parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::{folder_choice, relative_destination};
    use std::fs;

    #[test]
    fn install_folder_distinguishes_inheritance_from_an_explicit_game_root() {
        assert_eq!(folder_choice("  ").unwrap(), None);
        assert_eq!(folder_choice(".").unwrap().as_deref(), Some("."));
        assert_eq!(folder_choice(r" mods\scripts ").unwrap().as_deref(), Some("mods/scripts"));
        assert!(folder_choice("../outside").is_err());
        assert!(folder_choice("/outside").is_err());
    }

    #[test]
    fn native_picker_destinations_are_relative_to_the_game_folder() {
        let temp = tempfile::tempdir().unwrap();
        let game = temp.path().join("Game");
        let scripts = game.join("reframework").join("autorun");
        let outside = temp.path().join("Game tools");
        fs::create_dir_all(&scripts).unwrap();
        fs::create_dir(&outside).unwrap();

        assert_eq!(relative_destination(&game, &game).unwrap(), ".");
        assert_eq!(relative_destination(&game, &scripts).unwrap(), "reframework/autorun");
        assert!(relative_destination(&game, &outside).is_err());

        #[cfg(unix)]
        {
            let link = game.join("Outside");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(relative_destination(&game, &link).is_err());
        }
    }
}
