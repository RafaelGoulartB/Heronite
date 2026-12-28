use std::path::{Path, PathBuf};

use gpui_kit::base::input::{InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_mods::install::normalize_install_folder;

use super::{ModsPanel, Tab};
use crate::icons::Icon;
use crate::services::mods::ModsEvent;
use crate::theme;
use crate::ui::controls::{button_sm, button_sm_enabled, ButtonKind};
use crate::ui::dialog::{dialog_scrolled, DialogProps};
use crate::ui::fields::{self, input_box_with, labeled};
use crate::ui::input_widget::Textarea;

enum Target {
    Add(PathBuf),
    Reinstall(String),
}

pub(super) struct Placement {
    target: Target,
    name: String,
    input: Entity<InputState>,
    root: Option<PathBuf>,
    error: Option<String>,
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

    fn open_placement(&mut self, target: Target, name: String, folder: &str, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.snapshot(cx);
        let root = view.and_then(|view| view.g.info.game_dir);
        let input = fields::new_input(window, cx, folder, tr!("Use default"));
        self.placement = Some(Placement { target, name, input, root, error: None });
        cx.notify();
    }

    fn browse_placement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(placement) = &self.placement else { return };
        let Some(root) = placement.root.clone() else { return };
        let id = placement.input.entity_id();
        choose_destination(root, window, cx, move |this, folder, window, cx| {
            let Some(placement) = this.placement.as_mut().filter(|p| p.input.entity_id() == id) else { return };
            match folder {
                Ok(folder) => {
                    placement.input.update(cx, |input, cx| input.set_value(folder, window, cx));
                    placement.error = None;
                }
                Err(message) => placement.error = Some(message),
            }
            cx.notify();
        });
    }

    fn commit_placement(&mut self, cx: &mut Context<Self>) {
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
        }
        cx.notify();
    }

    pub(super) fn placement_dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let placement = self.placement.as_ref()?;
        let action = match placement.target {
            Target::Add(_) => tr!("Install"),
            Target::Reinstall(_) => tr!("Reinstall"),
        };
        let browse = button_sm_enabled("mods-placement-browse", ButtonKind::Glass, tr!("Browse"), placement.root.is_some())
            .on_click(cx.listener(|this, _, window, cx| this.browse_placement(window, cx)));
        let path = placement.root.as_ref().map(|root| {
            labeled(tr!("Game folder"), selectable_game_path("mods-placement-game-path", root.display().to_string(), window, cx))
        });
        let mut body =
            div().flex().flex_col().gap(px(9.)).children(path).child(input_box_with(&placement.input, browse.into_any_element())).child(
                div().text_sm().text_color(theme::text_muted()).child(tr!("A folder inside the game folder. Blank uses the default.")),
            );
        let input = placement.input.clone();
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .child(button_sm("inherit", ButtonKind::Glass, tr!("Use default")).on_click(cx.listener(move |_, _, window, cx| {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                })))
                .child(button_sm("game-root", ButtonKind::Glass, tr!("Game folder")).on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(p) = &this.placement {
                        p.input.update(cx, |input, cx| input.set_value(".", window, cx));
                    }
                }))),
        );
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
            .child(
                button_sm("mods-placement-apply", ButtonKind::Primary, action)
                    .on_click(cx.listener(|this, _, _, cx| this.commit_placement(cx))),
            );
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
    use super::relative_destination;
    use std::fs;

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
