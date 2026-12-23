mod console;

use std::path::PathBuf;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_emulation::{remove_rom_scanner, remove_user_emulator};
use heronite_i18n::{tr, trn};
use heronite_launch::emulators::UserEmulator;

use super::DialogEvent;
use crate::theme;
use crate::ui::controls::{button, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::paragraph;

#[derive(Clone, Debug)]
pub enum ConfirmAction {
    RemoveEmulator {
        id: String,
        /// The emulator, when it runs from a build Heronite downloaded: those files are deleted too.
        managed: Option<Box<UserEmulator>>,
    },
    RemoveScanner {
        id: String,
    },
}

pub struct EmulatorConfirmDialog {
    paths: DataPaths,
    action: ConfirmAction,
    title: String,
    message: String,
    working: bool,
    error: Option<SharedString>,
    console_list: crate::console::list::ListNav,
}

impl EventEmitter<DialogEvent> for EmulatorConfirmDialog {}

/// Text of the emulator removal confirmation.
pub fn remove_emulator_message(name: &str, games: usize, folders: usize) -> String {
    let mut text = tr!("Remove {name}?", name);
    if folders > 0 {
        text.push(' ');
        text.push_str(&trn!(folders, "Its {n} ROM folder will be removed too.", "Its {n} ROM folders will be removed too."));
    }
    if games > 0 {
        text.push(' ');
        text.push_str(&trn!(
            games,
            "{n} game uses it. It stays in your Collection and keeps the executable it was added with.",
            "{n} games use it. They stay in your Collection and keep the executable they were added with."
        ));
    }
    text
}

impl EmulatorConfirmDialog {
    /// `managed`: the emulator and the folder of its build, when it runs from a build Heronite
    /// downloaded.
    pub fn remove_emulator(
        paths: DataPaths,
        id: String,
        name: &str,
        games: usize,
        folders: usize,
        managed: Option<(UserEmulator, PathBuf)>,
    ) -> Self {
        let mut message = remove_emulator_message(name, games, folders);
        // The downloads folder is the user's to pick: name the one whose files go.
        let managed = managed.map(|(emulator, folder)| {
            let home = crate::env::home().unwrap_or_default();
            message.push(' ');
            message.push_str(&tr!(
                "Heronite downloaded it: the files it put in {folder} are deleted too. Anything else there, such as saves, stays.",
                folder = crate::ui::tilde(&folder, &home)
            ));
            emulator
        });
        Self {
            paths,
            action: ConfirmAction::RemoveEmulator { id, managed: managed.map(Box::new) },
            title: tr!("Remove emulator").into(),
            message,
            working: false,
            error: None,
            console_list: Default::default(),
        }
    }

    pub fn remove_scanner(paths: DataPaths, id: String, directory: &str) -> Self {
        Self {
            paths,
            action: ConfirmAction::RemoveScanner { id },
            title: tr!("Remove ROM folder").into(),
            message: tr!("Stop scanning {directory}? Games already added stay in the Collection.", directory),
            working: false,
            error: None,
            console_list: Default::default(),
        }
    }

    pub fn debug_yes(&mut self, cx: &mut Context<Self>) {
        self.confirm(cx);
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        self.working = true;
        let (paths, action) = (self.paths.clone(), self.action.clone());
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    match action {
                        ConfirmAction::RemoveEmulator { id, managed } => {
                            remove_user_emulator(&paths, &id)?;
                            if let Some(e) = managed {
                                heronite_emulation::install::remove_managed_files(&paths, &e)?;
                            }
                            Ok(())
                        }
                        ConfirmAction::RemoveScanner { id } => remove_rom_scanner(&paths, &id).map(|_| ()),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.working = false;
                match res {
                    Ok(()) => cx.emit(DialogEvent::ChangedAndClose),
                    Err(e) => {
                        this.error = Some(format!("{e:#}").into());
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

impl Render for EmulatorConfirmDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console();
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(paragraph(self.message.clone()))
            .children(self.error.clone().map(|e| div().text_color(theme::danger_text()).child(e)));
        let footer = div()
            .flex()
            .gap(px(10.))
            .child(
                button("emu-confirm-no", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close))),
            )
            .child(
                button("emu-confirm-yes", ButtonKind::Danger, if self.working { tr!("Removing\u{2026}") } else { tr!("Remove") })
                    .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
            );
        let entity = cx.entity().downgrade();
        dialog(
            DialogProps { id: "emulator-confirm".into(), title: self.title.clone().into(), width: 520., height: None },
            body.into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
    }
}
