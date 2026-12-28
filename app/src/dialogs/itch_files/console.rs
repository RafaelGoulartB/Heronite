use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::{installed_note, removal, ItchFilesDialog};
use crate::console::kit::{self, u};
use crate::console::list::{Outcome, Row};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::dialogs::store_install::file_note;
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::theme;

impl ItchFilesDialog {
    /// Why the files cannot be changed now.
    pub(super) fn busy_note(&self, cx: &App) -> Option<&'static str> {
        if self.running(cx) {
            Some(tr!("The game is running: close it first"))
        } else if self.svc.read(cx).queued(&self.app_name).is_some() {
            Some(tr!("This game is in the download queue"))
        } else {
            None
        }
    }

    fn console_rows(&self, cx: &App) -> Vec<Row> {
        if let Some(cave) = &self.confirm {
            return vec![Row::action("no", tr!("Cancel")), Row::action("yes", removal(cave).label).danger()];
        }
        let (free, running) = (!self.busy(cx), self.running(cx));
        let mut rows = Vec::new();
        for (i, file) in self.installed.iter().enumerate() {
            let note = installed_note(file);
            let note = if file.main { format!("{} \u{b7} {note}", tr!("Main")) } else { note };
            let id = format!("file:{i}");
            rows.push(Row::group(id.clone(), file.name.clone()).summary(note).icon(Icon::Folder));
            rows.push(Row::action(format!("play:{i}"), tr!("Play")).icon(Icon::PlayArrow).enabled(free).child_of(id.clone()));
            if !file.main {
                rows.push(Row::action(format!("main:{i}"), tr!("Make main")).icon(Icon::Check).enabled(!running).child_of(id.clone()));
            }
            let action = removal(&file.cave);
            rows.push(Row::action(format!("remove:{i}"), action.label).icon(action.icon).danger().enabled(free).child_of(id));
        }
        if !self.signed_in {
            rows.push(Row::action("close", tr!("Close")));
            return rows;
        }
        rows.push(Row::header(tr!("Other files on itch.io")));
        match &self.available {
            None => rows.push(Row::info("wait", tr!("Asking itch.io for the game's files\u{2026}"), "")),
            Some(Err(err)) => rows.push(Row::info("error", err.lines().next().unwrap_or("").to_string(), "")),
            Some(Ok(files)) if files.is_empty() => rows.push(Row::info("none", tr!("Every file for this system is installed."), "")),
            Some(Ok(files)) => {
                for file in files {
                    let row = Row::action(format!("install:{}", file.id), file.name.clone());
                    rows.push(row.desc(file_note(file)).icon(Icon::Download).enabled(free));
                }
            }
        }
        rows.push(Row::action("close", tr!("Close")));
        rows
    }

    pub(super) fn render_console(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.console_rows(cx);
        let error = self.error.clone().or_else(|| self.busy_note(cx).map(str::to_string)).map(SharedString::from);
        let selected = self.confirm.as_deref().and_then(|id| self.installed.iter().find(|file| file.cave == id));
        let message = if let Some(cave) = &self.confirm {
            removal(cave).message
        } else {
            tr!("Play starts the main file. You can keep several installed, and they share the game's settings and play time.")
        };
        // Many files: the list scrolls inside the dialog.
        let list = self.console_list.render("console-itch-files", &rows, true).flex_1().min_h_0();
        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(u(12.))
            .children(selected.map(|file| kit::body_text(file.name.clone()).text_color(theme::text_primary()).truncate()))
            .child(kit::body_text(message))
            .children(error.map(|e| kit::body_text(e).text_color(theme::danger_text())))
            .child(list);
        kit::modal(self.title.clone(), 760., body).into_any_element()
    }
}

impl PadTarget for ItchFilesDialog {
    fn on_pad(&mut self, pad: Pad, _: &mut Window, cx: &mut Context<Self>) -> bool {
        if pad == Pad::B && self.confirm.take().is_some() {
            self.console_list.reset();
            cx.notify();
            return true;
        }
        let rows = self.console_rows(cx);
        match self.console_list.on_pad(pad, &rows) {
            Outcome::Activate(id) => {
                let (what, n) = id.split_once(':').unwrap_or((id.as_ref(), ""));
                let cave = n.parse::<usize>().ok().and_then(|i| self.installed.get(i)).map(|f| f.cave.clone());
                match (what, cave) {
                    ("play", Some(cave)) => self.play(cave, cx),
                    ("main", Some(cave)) => self.set_main(cave, cx),
                    ("remove", Some(cave)) => {
                        self.confirm = Some(cave);
                        self.console_list.reset();
                    }
                    ("install", _) => {
                        if let Ok(file) = n.parse() {
                            self.install(file, cx);
                        }
                    }
                    ("yes", _) => {
                        if let Some(cave) = self.confirm.take() {
                            self.remove(cave, cx);
                        }
                        self.console_list.reset();
                    }
                    ("no", _) => {
                        self.confirm = None;
                        self.console_list.reset();
                    }
                    ("close", _) => cx.emit(DialogEvent::Close),
                    _ => {}
                }
            }
            Outcome::Ignored => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, _: &App) -> Vec<Hint> {
        vec![hint(Btn::A, tr!("Select")), hint(Btn::B, if self.confirm.is_some() { tr!("Cancel") } else { tr!("Close") })]
    }
}
