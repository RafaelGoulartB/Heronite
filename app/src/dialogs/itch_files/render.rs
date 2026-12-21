use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_itch::files::{GameFile, InstalledFile};

use super::{installed_note, ItchFilesDialog};
use crate::dialogs::store_install::file_note;
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button, button_sm, button_sm_enabled, caption, card, icon_button_sm, ButtonKind};
use crate::ui::dialog::{dialog_scrolled, DialogProps};
use crate::ui::fields::{meta_text, paragraph};
use crate::ui::icon;

/// A file's row: its name and note, then `right`.
fn file_row(name: String, note: String, pill: Option<Div>, right: Div) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .py(px(9.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_w_0()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(14.))
                                .font_weight(theme::W_BOLD)
                                .text_color(theme::text_primary())
                                .child(name),
                        )
                        .children(pill),
                )
                .child(div().truncate().text_size(px(12.5)).text_color(theme::text_muted()).child(note)),
        )
        .child(right.flex().flex_none().items_center().gap(px(6.)))
}

impl ItchFilesDialog {
    fn installed_row(&self, i: usize, file: &InstalledFile, free: bool, running: bool, cx: &mut Context<Self>) -> Div {
        let id = |what: &str| SharedString::from(format!("itch-file-{what}-{i}"));
        if self.confirm.as_deref() == Some(file.cave.as_str()) {
            let cave = file.cave.clone();
            let right = div()
                .child(button_sm(id("keep"), ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                    this.confirm = None;
                    cx.notify();
                })))
                .child(
                    button_sm(id("remove"), ButtonKind::Danger, tr!("Uninstall"))
                        .on_click(cx.listener(move |this, _, _, cx| this.uninstall(cave.clone(), cx))),
                );
            return file_row(file.name.clone(), tr!("Uninstall this file? Its folder is deleted.").into(), None, right);
        }
        let (play, main, remove) = (file.cave.clone(), file.cave.clone(), file.cave.clone());
        let mut right = div();
        if !file.main {
            let mut b = button_sm_enabled(id("main"), ButtonKind::Ghost, tr!("Make main"), !running);
            if !running {
                b = b.on_click(cx.listener(move |this, _, _, cx| this.set_main(main.clone(), cx)));
            }
            right = right.child(b);
        }
        right = right
            .child(icon_button_sm(
                id("play"),
                if file.main { ButtonKind::Primary } else { ButtonKind::Glass },
                Icon::PlayArrow,
                tr!("Play"),
                free,
                cx.listener(move |this, _, _, cx| this.play(play.clone(), cx)),
            ))
            .child(
                crate::ui::controls::icon_button(id("uninstall"), Icon::DeleteOutline, 20., free)
                    .tooltip(crate::ui::tooltip(tr!("Uninstall")))
                    .when(free, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm = Some(remove.clone());
                            cx.notify();
                        }))
                    }),
            );
        let pill = file.main.then(|| crate::pages::status_pill(tr!("Main"), theme::accent()));
        file_row(file.name.clone(), installed_note(file), pill, right)
    }

    fn available_row(&self, file: &GameFile, free: bool, cx: &mut Context<Self>) -> Div {
        let id = file.id;
        let right = div().child(icon_button_sm(
            SharedString::from(format!("itch-file-install-{id}")),
            ButtonKind::Glass,
            Icon::Download,
            tr!("Install"),
            free,
            cx.listener(move |this, _, _, cx| this.install(id, cx)),
        ));
        file_row(file.name.clone(), file_note(file), None, right)
    }

    fn available_section(&self, free: bool, cx: &mut Context<Self>) -> AnyElement {
        match &self.available {
            None => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(Icon::FaSpinner, px(16.), theme::text_primary()))
                .child(meta_text(tr!("Asking itch.io for the game's files\u{2026}")))
                .into_any_element(),
            Some(Err(err)) => div()
                .text_size(px(13.))
                .text_color(theme::danger_text())
                .child(err.lines().next().unwrap_or("").to_string())
                .into_any_element(),
            Some(Ok(files)) if files.is_empty() => meta_text(tr!("Every file for this system is installed.")).into_any_element(),
            Some(Ok(files)) => {
                let rows: Vec<AnyElement> = files.iter().map(|f| self.available_row(f, free, cx).into_any_element()).collect();
                card(rows).into_any_element()
            }
        }
    }
}

impl Render for ItchFilesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console(cx);
        }
        let (free, running) = (!self.busy(cx), self.running(cx));
        let installed: Vec<AnyElement> =
            self.installed.iter().enumerate().map(|(i, f)| self.installed_row(i, f, free, running, cx).into_any_element()).collect();
        let mut body = div().flex().flex_col().child(paragraph(tr!(
            "Play starts the main file. You can keep several installed, and they share the game's settings and play time."
        )));
        if let Some(note) = self.busy_note(cx) {
            body = body.child(div().mt(px(10.)).text_size(px(13.)).text_color(theme::caution_text()).child(note));
        }
        if let Some(err) = &self.error {
            body = body.child(div().mt(px(10.)).text_size(px(13.)).text_color(theme::danger_text()).child(err.clone()));
        }
        if !installed.is_empty() {
            body = body.child(caption(tr!("Installed"))).child(card(installed));
        }
        body = body.child(caption(tr!("Other files on itch.io"))).child(self.available_section(free, cx));
        let close =
            button("itch-files-close", ButtonKind::Glass, tr!("Close")).on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close)));
        let entity = cx.entity().downgrade();
        dialog_scrolled(
            DialogProps { id: "itch-files".into(), title: self.title.clone().into(), width: 640., height: None },
            &self.scroll,
            body.into_any_element(),
            Some(close.into_any_element()),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
        .into_any_element()
    }
}
