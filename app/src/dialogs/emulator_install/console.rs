use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::folder::{short, stays_hint};
use super::{activity, system_line, EmulatorInstallDialog, State};
use crate::console::browser::PickKind;
use crate::console::kit::{self, u};
use crate::console::layers::{open_browser, open_sheet, HasLayer};
use crate::console::list::{Outcome, Row};
use crate::console::{hint, Btn, Hint, Layer, Pad, PadTarget};
use crate::icons::Icon;
use crate::pages::emulators::icon::of_definition;
use crate::services::emulator_installs::JobState;
use crate::theme;

impl HasLayer for EmulatorInstallDialog {
    fn layer_mut(&mut self) -> &mut Layer {
        &mut self.layer
    }
}

/// What A does on a row in `state`, when it does something.
fn verb(state: &State) -> Option<&'static str> {
    match state {
        State::Install => Some(tr!("Install")),
        State::Found => Some(tr!("Add")),
        State::Job(job) => match &job.state {
            JobState::Running { .. } => Some(tr!("Cancel")),
            JobState::Done(i) if i.emulator.is_some() => Some(tr!("Add ROM folder")),
            JobState::Done(_) => None,
            JobState::Failed(_) => Some(tr!("Retry")),
        },
        State::Added | State::Nothing => None,
    }
}

impl EmulatorInstallDialog {
    fn console_rows(&self, cx: &App) -> Vec<Row> {
        let mut rows = vec![];
        for def in self.shown() {
            let id = def.id.as_str();
            let state = self.state(id, cx);
            let (value, desc) = match &state {
                State::Added => (tr!("Added").to_string(), String::new()),
                State::Found => (tr!("On this PC").to_string(), tr!("Found on this PC: add it as Detect emulators does.").to_string()),
                State::Install => {
                    let chosen = self.chosen(id, cx).map(|(_, o)| o);
                    let label = chosen.map(|o| o.label.clone()).unwrap_or_default();
                    let detail = chosen.map(|o| if o.available { o.detail.clone() } else { o.unavailable.clone().unwrap_or_default() });
                    (label, detail.unwrap_or_default())
                }
                State::Nothing => (String::new(), tr!("No automatic install here").to_string()),
                State::Job(job) => match &job.state {
                    JobState::Running { progress, .. } => {
                        let a = activity(progress.as_ref());
                        match a.fraction {
                            Some(f) => (format!("{}%", (f * 100.).round() as u32), a.text),
                            None => (tr!("Installing\u{2026}").to_string(), a.text),
                        }
                    }
                    JobState::Done(i) => (tr!("Installed").to_string(), i.note.clone().unwrap_or_default()),
                    JobState::Failed(why) => (tr!("Failed").to_string(), why.clone()),
                },
            };
            let mut row = Row::info(format!("e:{id}"), def.name.clone(), value).desc(desc).icon(of_definition(id));
            if matches!(&state, State::Job(j) if matches!(j.state, JobState::Failed(_))) {
                row = row.danger();
            }
            rows.push(row.enabled(!matches!(state, State::Added)));
        }
        if self.shows_downloads() {
            let downloads = self.installs.read(cx).downloads();
            rows.push(
                Row::info("downloads", tr!("Downloads folder"), short(&downloads.folder))
                    .desc(stays_hint())
                    .icon(Icon::FolderOpen)
                    .enabled(self.can_pick_downloads()),
            );
            if downloads.picked {
                rows.push(Row::action("downloads-default", tr!("Use the default folder")).icon(Icon::Undo));
            }
        }
        rows.push(Row::action("close", tr!("Close")));
        rows
    }

    /// Opens the console browser at the downloads folder; the folder picked becomes it.
    fn console_pick_downloads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.installs.read(cx).downloads().folder.clone();
        // A folder not made yet (the default before the first download) opens at its parent.
        let start = start.ancestors().find(|p| p.is_dir()).map(std::path::Path::to_path_buf);
        open_browser(
            &mut self.layer,
            tr!("Folder for emulator downloads"),
            PickKind::Folder,
            start.as_deref(),
            window,
            cx,
            |this: &mut Self, p, _, cx| this.set_downloads(Some(p), cx),
        );
    }

    fn focused_id(&self, cx: &App) -> Option<String> {
        let rows = self.console_rows(cx);
        self.console_list.focused(&rows).and_then(|r| r.id.strip_prefix("e:").map(String::from))
    }

    /// Can pick another way to install the emulator `id` (X).
    fn has_methods(&self, id: &str, cx: &App) -> bool {
        matches!(self.state(id, cx), State::Install)
            || matches!(self.state(id, cx), State::Job(j) if matches!(j.state, JobState::Failed(_)))
    }

    fn console_activate(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.state(id, cx) {
            State::Install => self.install(id, cx),
            State::Found => self.add_found(id, cx),
            State::Job(job) => match job.state {
                JobState::Running { .. } => self.cancel(id, cx),
                JobState::Done(_) => self.add_rom_folder(id, cx),
                JobState::Failed(_) => self.install(id, cx),
            },
            State::Added | State::Nothing => {}
        }
    }

    fn methods_sheet(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(def) = Self::definition(id) else { return };
        let chosen = self.chosen(id, cx).map(|(i, _)| i);
        let rows: Vec<Row> = self
            .options
            .get(id)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(i, o)| {
                let desc = if o.available { o.detail.clone() } else { o.unavailable.clone().unwrap_or_default() };
                let label = if chosen == Some(i) { format!("{} \u{2713}", o.label) } else { o.label.clone() };
                Row::action(format!("m:{i}"), label).desc(desc).enabled(o.available)
            })
            .collect();
        let id = id.to_string();
        open_sheet(
            &mut self.layer,
            tr!("How to install {name}", name = def.name),
            None,
            rows,
            window,
            cx,
            move |this: &mut Self, pick, _, cx| {
                let method = pick
                    .strip_prefix("m:")
                    .and_then(|i| i.parse::<usize>().ok())
                    .and_then(|i| this.options.get(&id)?.get(i))
                    .map(|o| o.method);
                if let Some(m) = method {
                    this.pick(&id, m, cx);
                }
            },
        );
    }

    pub(super) fn render_console(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.console_rows(cx);
        let system = self.installs.read(cx).system().map(|s| system_line(s));
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(u(8.))
            .child(kit::body_text(tr!(
                "Heronite downloads or installs the emulator for you, then adds it here, ready for its ROM folders."
            )))
            .children(system.map(|s| kit::body_text(s).text_color(theme::text_muted())));
        if let Some(e) = self.error.clone() {
            body = body.child(kit::body_text(e).text_color(theme::danger_text()));
        }
        let list = self.console_list.render("console-emu-install", &rows, !self.layer.is_open());
        div()
            .absolute()
            .inset_0()
            .child(kit::modal(tr!("Install emulators"), 900., body.child(list.flex_1().min_h_0())))
            .children(self.layer.view())
            .into_any_element()
    }
}

impl PadTarget for EmulatorInstallDialog {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        if pad == Pad::B {
            self.close(cx);
            return true;
        }
        if pad == Pad::X {
            if let Some(id) = self.focused_id(cx).filter(|id| self.has_methods(id, cx)) {
                self.methods_sheet(&id, window, cx);
            }
            cx.notify();
            return true;
        }
        let rows = self.console_rows(cx);
        match self.console_list.on_pad(pad, &rows) {
            Outcome::Activate(id) => match id.as_ref() {
                "close" => self.close(cx),
                "downloads" => self.console_pick_downloads(window, cx),
                "downloads-default" => self.set_downloads(None, cx),
                other => {
                    if let Some(eid) = other.strip_prefix("e:") {
                        self.console_activate(eid, cx);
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
        if let Some(h) = self.layer.hints(cx) {
            return h;
        }
        let mut h = vec![];
        let focused = self.focused_id(cx);
        if let Some(id) = &focused {
            if let Some(v) = verb(&self.state(id, cx)) {
                h.push(hint(Btn::A, v));
            }
            if self.has_methods(id, cx) {
                h.push(hint(Btn::X, tr!("Other ways")));
            }
        } else {
            h.push(hint(Btn::A, tr!("Select")));
        }
        h.push(hint(Btn::B, tr!("Close")));
        h
    }
}
