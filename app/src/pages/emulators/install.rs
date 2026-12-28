//! Installing emulators from the page: the dialog, the line while installs run, the notice when
//! one ends, and the empty page's ways to get a first emulator.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};

use super::render::folder_hint;
use super::{EmulatorsPage, Notice};
use crate::dialogs::emulator_install::{activity, EmulatorInstallDialog};
use crate::icons::Icon;
use crate::services::emulator_installs::{self, Finished, JobState};
use crate::theme;
use crate::ui::controls::{button_sm, caption, icon_badge};
use crate::ui::icon;

/// What "Install an emulator" offers on this system.
pub(super) fn install_hint() -> &'static str {
    if cfg!(windows) {
        tr!("A portable build, winget or Scoop")
    } else {
        tr!("AppImage, Flatpak or your system's packages")
    }
}

impl EmulatorsPage {
    pub(super) fn open_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.ctx.data_paths.clone();
        let view = cx.new(|cx| EmulatorInstallDialog::new(paths, window, cx));
        self.open_dialog(view, window, cx);
    }

    /// An install ended (with the dialog open or not): the list again and how it went.
    pub(super) fn install_finished(&mut self, ev: &Finished, cx: &mut Context<Self>) {
        let name = ev.name.as_str();
        let (lines, error) = match &ev.result {
            Ok(installed) => {
                let first = match (&installed.emulator, installed.already_added) {
                    (Some(_), false) => tr!("Installed {name} and added it.", name),
                    (Some(_), true) => tr!("Installed {name}. It was already added.", name),
                    (None, _) => tr!("Installed {name}.", name),
                };
                (std::iter::once(first).chain(installed.note.clone()).collect::<Vec<_>>(), false)
            }
            Err(why) => (vec![tr!("Could not install {name}.", name), why.clone()], true),
        };
        self.toast(lines[0].clone(), error, cx);
        self.notice = Some(Notice { lines, error });
        self.reload(cx);
        cx.notify();
    }

    /// Opens the ROM folder dialog the install dialog asked for, once the page knows the emulator.
    pub(super) fn open_pending_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.pending_folder.clone() else { return };
        if !self.summaries.iter().any(|s| s.emulator.id == id) {
            return;
        }
        self.pending_folder = None;
        self.selected = Some(id.clone());
        self.open_folder_dialog(Some(id), None, window, cx);
    }

    /// "Installing PCSX2… 43%" and Show, while installs run.
    pub(super) fn render_installing(&self, cx: &mut Context<Self>) -> Option<Div> {
        let installs = emulator_installs::get(cx);
        let installs = installs.read(cx);
        let running: Vec<_> = installs.running().map(|(_, j)| j).collect();
        let text = match running.as_slice() {
            [] => return None,
            [job] => {
                let progress = match &job.state {
                    JobState::Running { progress, .. } => activity(progress.as_ref()).fraction,
                    _ => None,
                };
                match progress {
                    Some(f) => tr!("Installing {name}\u{2026} {percent}%", name = job.name, percent = (f * 100.).round() as u32),
                    None => tr!("Installing {name}\u{2026}", name = job.name),
                }
            }
            many => trn!(many.len(), "Installing {n} emulator\u{2026}", "Installing {n} emulators\u{2026}"),
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .mx(px(6.))
                .mb(px(14.))
                .text_size(px(13.))
                .text_color(theme::accent())
                .child(icon(Icon::Downloading, px(16.), theme::accent()))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .child(
                    button_sm("emus-installing-show", crate::ui::controls::ButtonKind::Glass, tr!("Show"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_install(window, cx))),
                ),
        )
    }

    /// No emulator yet: the two main ways to get one first, then the other options.
    pub(super) fn render_empty(&self, cx: &mut Context<Self>) -> Div {
        let way = |id: &'static str, ic: Icon, title: &'static str, line: &'static str, big: bool| {
            let text = div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(px(5.))
                .child(
                    div()
                        .font_family(theme::font_heading())
                        .text_size(px(if big { 18. } else { 15. }))
                        .font_weight(theme::W_BOLD)
                        .child(title),
                )
                .child(div().text_size(px(13.5)).line_height(px(19.)).text_color(theme::text_muted()).child(line));
            let arrow = icon(Icon::ChevronRight, px(20.), theme::text_muted());
            div()
                .id(id)
                .flex()
                .gap(px(14.))
                .p(px(if big { 22. } else { 16. }))
                .rounded(px(theme::r_card()))
                .bg(theme::card_fill())
                .border_1()
                .border_color(theme::card_border())
                .cursor_pointer()
                .hover(|s| s.bg(theme::accent_tint()).border_color(theme::accent_tint_border()))
                .when(big, |d| d.flex_col().flex_basis(px(260.)).flex_grow(1.))
                .when(!big, |d| d.items_center())
                .child(if big {
                    div().flex().items_center().justify_between().child(icon_badge(ic)).child(icon(
                        Icon::ArrowForward,
                        px(22.),
                        theme::accent(),
                    ))
                } else {
                    div().w(px(36.)).flex().justify_center().child(icon(ic, px(21.), theme::text_muted()))
                })
                .child(text.when(!big, |t| t.flex_1()))
                .when(!big, |d| d.child(arrow))
        };
        let main = div()
            .flex()
            .flex_wrap()
            .gap(px(12.))
            .child(
                way(
                    "emus-empty-detect",
                    Icon::TravelExplore,
                    tr!("Detect emulators\u{2026}"),
                    tr!("Find the emulators installed on this computer"),
                    true,
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_detect(window, cx))),
            )
            .child(
                way("emus-empty-install", Icon::Download, tr!("Install an emulator\u{2026}"), install_hint(), true)
                    .on_click(cx.listener(|this, _, window, cx| this.open_install(window, cx))),
            );
        let more = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                way("emus-empty-cards", Icon::Save, tr!("Memory cards"), tr!("Browse and export PS1 and PS2 saves"), false)
                    .on_click(cx.listener(|this, _, window, cx| this.open_memory_cards(None, window, cx))),
            )
            .child(
                way("emus-empty-add", Icon::Add, tr!("Add emulator\u{2026}"), tr!("From the catalog, or any program"), false)
                    .on_click(cx.listener(|this, _, window, cx| this.open_add_emulator(window, cx))),
            )
            .child(
                way("emus-empty-folder", Icon::FolderOpen, tr!("Scan a folder for emulators\u{2026}"), folder_hint(), false)
                    .on_click(cx.listener(|this, _, window, cx| this.open_scan_folder_for_emulators(window, cx))),
            )
            .child(
                way(
                    "emus-empty-srm",
                    Icon::Inbox,
                    tr!("Import from Steam ROM Manager\u{2026}"),
                    tr!("Bring over emulators, ROM folders and globs"),
                    false,
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_srm_import(None, window, cx))),
            );
        let stores = crate::pages::side_nav::link(
            false,
            "emus-nav-stores",
            Icon::Storefront,
            crate::pages::stores::title(),
            "Steam, Epic Games, GOG, Battle.net…",
        )
        .on_click(cx.listener(|_, _, _, cx| cx.emit(crate::pages::PageEvent::OpenStores)));
        div()
            .flex()
            .flex_col()
            .pt(px(14.))
            .children(self.render_installing(cx))
            .children(self.render_notice(cx))
            .child(main)
            .child(caption(tr!("More options")).mt(px(24.)))
            .child(more)
            .child(div().mt(px(20.)).child(stores))
    }
}
