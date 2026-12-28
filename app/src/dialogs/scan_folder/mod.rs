mod actions;
mod render;
use heronite_data::scan_folder as scan;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};

use super::{text_of, DialogCtx, DialogEvent};
use crate::icons::Icon;
use crate::ui::controls::{action_button, button, card, card_box, error_box, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::{new_input, on_commit};
use scan::Scan;

pub struct ScanFolderDialog {
    ctx: DialogCtx,
    directory: Entity<InputState>,
    scanned: String,
    scan: Option<Scan>,
    scanning: bool,
    generation: u64,
    /// Set to end the scan running (a newer one, or the dialog closed).
    stop: Arc<AtomicBool>,
    /// The games hidden from searches show in the list.
    show_hidden: bool,
    importing: bool,
    error: String,
    own_prefixes: bool,
    renaming: Option<usize>,
    rename: Entity<InputState>,
    programs_open: Option<usize>,
    /// The rows of a long list of games, built only while in view.
    games_list: ListState,
    /// The games the list shows (indices in `scan.games`), as `games_list`
    /// last knew them.
    list_rows: Vec<usize>,
    pending_dir: Option<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<DialogEvent> for ScanFolderDialog {}

impl ScanFolderDialog {
    pub fn new(ctx: DialogCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let directory = new_input(window, cx, "", tr!("The folder your games are in"));
        // A path typed or pasted is searched once the field is left.
        on_commit(&directory, window, cx, |this: &mut Self, value, _, cx| {
            if value != this.scanned {
                this.scan(cx);
            }
        });
        let rename = new_input(window, cx, "", "");
        let subs = vec![cx.subscribe_in(&rename, window, |this, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                let raw = input.read(cx).value().to_string();
                let clean = crate::dialogs::add_game::clean_title(&raw);
                if clean != raw {
                    input.update(cx, |s, cx| s.set_value(clean, window, cx));
                }
            }
            InputEvent::Blur | InputEvent::PressEnter { .. } => this.finish_rename(cx),
            _ => {}
        })];
        Self {
            ctx,
            directory,
            scanned: String::new(),
            scan: None,
            scanning: false,
            generation: 0,
            stop: Arc::new(AtomicBool::new(false)),
            show_hidden: false,
            importing: false,
            error: String::new(),
            own_prefixes: true,
            renaming: None,
            rename,
            programs_open: None,
            games_list: ListState::new(0, ListAlignment::Top, px(200.)),
            list_rows: Vec::new(),
            pending_dir: None,
            _subs: subs,
        }
    }

    /// Esc, offered by the host before it closes the dialog: closes a list
    /// of programs or a title being edited first.
    pub fn on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.programs_open.take().is_some() || self.renaming.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }

    /// Debug hook: `folder` searched at once, then the `+`-joined states:
    /// `limit=<n>` (the search stops after n files and folders), `hidden`
    /// (the hidden games show), `programs` (the first game with several
    /// programs shows them), `rename` (the first game's title in its field),
    /// `none` (nothing selected), `import` (adds the selected games).
    pub fn debug_state(&mut self, folder: &str, states: &str, window: &mut Window, cx: &mut Context<Self>) {
        let limit = states.split('+').find_map(|s| s.strip_prefix("limit=")).and_then(|n| n.parse().ok());
        self.scan_now(folder, Some(limit.unwrap_or(scan::MAX_ENTRIES)));
        for state in states.split('+') {
            match state {
                "hidden" => self.show_hidden = true,
                "programs" => self.programs_open = self.scan.as_ref().and_then(|s| s.games.iter().position(|g| g.programs.len() > 1)),
                "rename" => self.start_rename(0, window, cx),
                "none" => self.select_all(false),
                "import" => self.import(cx),
                _ => {}
            }
        }
        cx.notify();
    }

    fn selected(&self) -> usize {
        self.scan.as_ref().map_or(0, |s| s.games.iter().filter(|g| g.import && !g.hidden).count())
    }

    fn hidden(&self) -> usize {
        self.scan.as_ref().map_or(0, |s| s.games.iter().filter(|g| g.hidden).count())
    }

    /// The list starts again from its top: new results, or none.
    fn reset_rows(&mut self) {
        self.list_rows.clear();
        self.games_list.reset(0);
    }

    /// Keeps the list in step with the games it shows. Only the rows that
    /// changed (one hidden, the hidden ones shown) are measured again, and
    /// the list stays where it was scrolled.
    fn sync_rows(&mut self) {
        let show_hidden = self.show_hidden;
        let rows: Vec<usize> = self
            .scan
            .as_ref()
            .map_or_else(Vec::new, |s| s.games.iter().enumerate().filter(|(_, g)| show_hidden || !g.hidden).map(|(i, _)| i).collect());
        if rows == self.list_rows {
            return;
        }
        let old = &self.list_rows;
        let head = old.iter().zip(&rows).take_while(|(a, b)| a == b).count();
        let tail = old[head..].iter().rev().zip(rows[head..].iter().rev()).take_while(|(a, b)| a == b).count();
        self.games_list.splice(head..old.len() - tail, rows.len() - head - tail);
        self.list_rows = rows;
    }

    fn summary(&self) -> Option<String> {
        let scan = self.scan.as_ref()?;
        let hidden = self.hidden();
        let mut parts = vec![trn!(scan.games.len() - hidden, "{n} game found", "{n} games found")];
        let known = scan.games.iter().filter(|g| g.known == scan::Known::Path && !g.hidden).count();
        if known > 0 {
            parts.push(trn!(known, "{n} already in Collection", "{n} already in Collection"));
        }
        if hidden > 0 {
            parts.push(trn!(hidden, "{n} game hidden", "{n} games hidden"));
        }
        Some(parts.join(" \u{b7} "))
    }
}

impl Drop for ScanFolderDialog {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Render for ScanFolderDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(dir) = self.pending_dir.take() {
            self.directory.update(cx, |s, cx| s.set_value(dir, window, cx));
        }
        self.sync_rows();
        let dir_value = text_of(&self.directory, cx);
        let selected = self.selected();
        let busy = self.scanning || self.importing;

        let can_scan = !dir_value.is_empty() && !busy;
        let scan_button = action_button(
            "sf-scan",
            ButtonKind::Glass,
            if self.scanning {
                tr!("Looking for games\u{2026}")
            } else if self.scan.is_some() && dir_value == self.scanned {
                tr!("Scan again")
            } else {
                tr!("Scan folder")
            },
            can_scan,
            cx.listener(|this, _, _, cx| this.scan(cx)),
        );
        let body =
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(card_box().py(px(14.)).gap(px(12.)).child(self.render_folder(&dir_value, cx)).child(
                    div().flex().items_center().gap(px(12.)).child(scan_button).children(self.render_truncated(&dir_value, busy, cx)),
                ))
                .children(self.render_results(cx))
                .children(self.render_prefix_option(cx).map(|row| card([row.into_any_element()])))
                .children((!self.error.is_empty()).then(|| error_box(self.error.clone())));

        let footer = div()
            .flex()
            .gap(px(10.))
            .child(button("sf-close", ButtonKind::Ghost, tr!("Close")).on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close))))
            .child(action_button(
                "sf-import",
                ButtonKind::Primary,
                if self.importing { tr!("Adding\u{2026}").to_string() } else { tr!("Add {n} to Collection", n = selected) },
                selected > 0 && !busy,
                cx.listener(|this, _, _, cx| this.import(cx)),
            ))
            .into_any_element();
        let entity = cx.entity().downgrade();
        dialog(
            DialogProps::new(
                "scan-folder",
                Icon::FolderOpen,
                tr!("Add games from a folder"),
                760f32.min(f32::from(crate::ui::content_size(window).width) * 0.9) + 64.,
            )
            .lead(tr!(
                "Choose the folder your games are in. Heronite looks for the programs that start them, and you choose the games to add."
            )),
            body.into_any_element(),
            Some(footer),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
    }
}
