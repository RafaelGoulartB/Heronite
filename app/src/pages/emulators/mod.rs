//! Emulators page: the one place to manage emulators.

mod actions;
mod console;
mod debug;
mod dialogs;
pub(crate) mod icon;
mod install;
mod palette;
mod render;

use std::time::SystemTime;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_emulation::manager::{data_stamp, overview, EmulatorSummary};
use heronite_emulation::{AutoScanReport, SystemEnv};
use heronite_i18n::{tr, trn};

use super::shelf::{Of, Shelf};
use super::{PageCtx, PageEvent};

#[derive(Clone)]
struct Notice {
    lines: Vec<String>,
    error: bool,
}

#[derive(Clone, PartialEq, Eq)]
enum Menu {
    Add,
    Emulator,
    Folder(String),
}

pub struct EmulatorsPage {
    ctx: PageCtx,
    summaries: Vec<EmulatorSummary>,
    loaded: bool,
    stamp: Vec<Option<SystemTime>>,
    busy: Option<SharedString>,
    notice: Option<Notice>,
    dialog: Option<AnyView>,
    dialog_sub: Option<Subscription>,
    confirm_notice: Option<String>,
    debug: Option<String>,
    console_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
    palette_pending: Option<String>,
    watch: Option<Task<()>>,
    selected: Option<String>,
    /// The games of the emulator shown, or of all of them.
    shelf: Shelf,
    menu: Option<Menu>,
    search: Entity<InputState>,
    query: String,
    /// The emulator whose ROM folder dialog opens once the page knows it (after an install).
    pending_folder: Option<String>,
}

impl EventEmitter<PageEvent> for EmulatorsPage {}

/// The notice for a finished scan of ROM folders.
fn scan_notice(report: &AutoScanReport) -> Notice {
    let mut lines = vec![tr!(
        "Scanned {folders}: added {games}.",
        folders = trn!(report.scanned, "{n} folder", "{n} folders"),
        games = trn!(report.imported, "{n} new game", "{n} new games")
    )];
    lines.extend(report.errors.iter().cloned());
    Notice { lines, error: !report.errors.is_empty() && report.imported == 0 }
}

impl EmulatorsPage {
    pub fn new(ctx: PageCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = crate::ui::fields::new_input(window, cx, "", tr!("Search\u{2026}"));
        cx.subscribe_in(&search, window, |this, state, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.query = state.read(cx).value().trim().to_lowercase();
                cx.notify();
            }
        })
        .detach();
        let installs = crate::services::emulator_installs::get(cx);
        cx.observe(&installs, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&installs, |this, _, ev, cx| this.install_finished(ev, cx)).detach();
        let shelf = Shelf::new(Of::Emulated, &ctx.data_paths, &ctx.app, cx);
        let this = Self {
            ctx,
            summaries: vec![],
            loaded: false,
            stamp: vec![],
            busy: None,
            notice: None,
            dialog: None,
            dialog_sub: None,
            confirm_notice: None,
            debug: crate::env::value("HERONITE_DEBUG_EMU_PAGE"),
            console_list: Default::default(),
            layer: Default::default(),
            palette_pending: None,
            watch: None,
            selected: None,
            shelf,
            menu: None,
            search,
            query: String::new(),
            pending_folder: None,
        };
        this.reload(cx);
        this
    }

    /// The Collection shows or hides the page.
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if !shown {
            self.watch = None;
            return;
        }
        if self.watch.is_some() {
            return;
        }
        let paths = self.ctx.data_paths.clone();
        self.watch = Some(cx.spawn(async move |this, cx| loop {
            let p = paths.clone();
            let stamp = cx.background_spawn(async move { data_stamp(&p) }).await;
            let Ok(changed) = this.update(cx, |this, _| this.loaded && this.stamp != stamp) else { break };
            if changed && this.update(cx, |this, cx| this.reload(cx)).is_err() {
                break;
            }
            cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
        }));
    }

    fn reload(&self, cx: &mut Context<Self>) {
        let paths = self.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let (res, stamp) = cx
                .background_spawn(async move {
                    let stamp = data_stamp(&paths);
                    (overview(&paths, &SystemEnv), stamp)
                })
                .await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(s) => {
                        this.summaries = s;
                        this.stamp = stamp;
                        this.loaded = true;
                    }
                    Err(e) => this.notice = Some(Notice { lines: vec![format!("{e:#}")], error: true }),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toast(&self, text: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        cx.emit(PageEvent::Toast(text.into(), error));
    }

    fn emulators(&self) -> Vec<heronite_launch::emulators::UserEmulator> {
        self.summaries.iter().map(|s| s.emulator.clone()).collect()
    }

    fn total_folders(&self) -> usize {
        self.summaries.iter().map(|s| s.scanners.len()).sum()
    }

    /// Shows `id`'s emulator, or the overview for `None`.
    fn select(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        crate::ui::scroll_of("page-emulators", cx).set_offset(Point::default());
        self.selected = id;
        self.menu = None;
        cx.notify();
    }

    fn toggle_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.menu = if self.menu.as_ref() == Some(&menu) { None } else { Some(menu) };
        cx.notify();
    }

    /// The emulator shown, while it is still there.
    fn selected_summary(&self) -> Option<EmulatorSummary> {
        let id = self.selected.as_deref()?;
        self.summaries.iter().find(|s| s.emulator.id == id).cloned()
    }
}

impl Render for EmulatorsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.debug.is_some() && self.loaded {
            self.run_debug(window, cx);
        }
        if self.loaded {
            if let Some(id) = self.palette_pending.take() {
                self.run_command(&id, window, cx);
            }
        }
        if self.loaded {
            self.open_pending_folder(window, cx);
        }
        if crate::console::active() {
            return self.render_console(window, cx);
        }
        let page = self.render_desktop(window, cx);
        div().size_full().relative().child(page).children(self.dialog.clone()).into_any_element()
    }
}
