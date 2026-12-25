use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_wine::{CheckMode, JobKind, WineVersionInfo};

use super::render::size_text;
use super::{View, WineManagerPage};
use crate::console::kit::{self, u};
use crate::console::list::{Outcome, Row, Value};
use crate::console::osk::{Osk, OskEvent};
use crate::console::sheet::{Sheet, SheetEvent};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::icons::Icon;

/// Asks `question` in `sheet`, with what `yes` changes. Until that is known,
/// and again when it changed meanwhile, `yes` only asks once more.
fn ask(sheet: &Entity<Sheet>, question: String, note: &str, yes: Row, cx: &mut App) {
    sheet.update(cx, |s, cx| {
        s.set_message(Some(format!("{question} {note}")));
        s.set_rows(vec![Row::action("keep", tr!("Keep it")), yes]);
        cx.notify();
    });
}

impl WineManagerPage {
    fn console_versions(&self) -> Vec<WineVersionInfo> {
        let kind = self.source.kind();
        let q = self.console_query.to_lowercase();
        self.releases
            .iter()
            .filter(|r| r.kind == kind && r.downloadable())
            .filter(|r| q.is_empty() || r.version.to_lowercase().contains(&q))
            .cloned()
            .collect()
    }

    /// The tab on screen: a source's, or the prefixes' after them.
    fn console_tab(&self) -> usize {
        match self.view {
            View::Prefixes => self.sources.len(),
            _ => self.sources.iter().position(|s| s == &self.source).unwrap_or(0),
        }
    }

    fn console_prefixes(&self) -> Vec<heronite_wine::prefixes::Prefix> {
        self.visible_prefixes(&self.console_query.to_lowercase())
    }

    /// Another tab: it starts at its top, without the search of the one before.
    pub(super) fn leave_console_tab(&mut self) {
        self.console_query.clear();
        self.console_list.reset();
    }

    fn console_clear_search(&self) -> Option<Row> {
        (!self.console_query.is_empty()).then(|| {
            Row::action("clear-search", tr!("Search: \u{201c}{query}\u{201d}", query = self.console_query))
                .desc(tr!("A clears the search"))
                .icon(Icon::FaSearch)
        })
    }

    fn console_prefix_rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::action("pfx-new", tr!("New prefix\u{2026}")).icon(Icon::Add)];
        if self.prefixes.list.is_none() {
            rows.push(Row::info("pfx-loading", tr!("Looking for prefixes\u{2026}"), ""));
        }
        rows.extend(self.console_clear_search());
        for (i, p) in self.console_prefixes().iter().enumerate() {
            let state = format!("{} \u{b7} {}", self.prefix_size(p), self.prefix_users(p));
            let folder = p.path.parent().map(|d| d.display().to_string()).unwrap_or_default();
            rows.push(Row::info(SharedString::from(format!("pfx:{i}")), p.name.clone(), state).desc(folder).icon(Icon::Folder));
        }
        rows
    }

    fn open_prefix_sheet(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(p) = self.console_prefixes().get(index).cloned() else { return };
        let mut rows = Vec::new();
        if super::prefixes::filled(&p) && self.prefixes_copying().is_none() {
            rows.push(Row::action("dup", tr!("Duplicate\u{2026}")).icon(Icon::ContentCopy));
        }
        if self.prefixes_copying().as_ref() == Some(&p.path) {
            rows.push(Row::action("cancel-copy", tr!("Cancel the copy")).icon(Icon::Close));
        }
        if super::prefixes::can_trash(&p) {
            rows.push(Row::action("trash", tr!("Move to trash\u{2026}")).icon(Icon::FaTrash).danger());
        }
        if rows.is_empty() {
            return;
        }
        let message = Some(format!("{} \u{b7} {}", p.path.display(), self.prefix_users(&p)));
        let sheet = cx.new(|_| Sheet::new(p.name.clone(), message, rows));
        let mut asked = None;
        let sub = cx.subscribe(&sheet, move |this, sheet, ev: &SheetEvent, cx| {
            let SheetEvent::Activate(id) = ev;
            match id.as_ref() {
                "dup" => {
                    this.layer.close();
                    let source = p.path.clone();
                    let osk = cx.new(|_| Osk::new(tr!("Name of the copy"), &tr!("{name} copy", name = p.name)));
                    let sub = cx.subscribe(&osk, move |this, _, ev: &OskEvent, cx| {
                        if let OskEvent::Done(text) = ev {
                            let name = text.trim().to_string();
                            if !name.is_empty() {
                                this.duplicate_prefix(source.clone(), name, cx);
                            }
                        }
                        this.layer.close();
                        cx.notify();
                    });
                    this.layer.open(&osk, sub);
                }
                "cancel-copy" => {
                    this.layer.close();
                    this.cancel_prefix_copy();
                }
                "trash" | "trash-yes" => {
                    // Said before it is read again: the sheet does not follow that.
                    let unknown = this.unknown_note();
                    this.retry_usage(cx);
                    // As it is now: other games may use it since.
                    let Some(p) = this.prefix_at(&p.path).filter(super::prefixes::can_trash) else {
                        this.layer.close();
                        cx.notify();
                        return;
                    };
                    let note = this.trash_note(&p);
                    if id.as_ref() == "trash-yes" && note.is_some() && note == asked {
                        this.layer.close();
                        this.trash_prefix(p.path.clone(), cx);
                    } else {
                        let yes = Row::action("trash-yes", tr!("Move to trash")).icon(Icon::FaTrash).danger();
                        let text = note.as_deref().unwrap_or(unknown);
                        ask(&sheet, tr!("Move {name} to the trash?", name = p.name), text, yes, cx);
                        asked = note;
                    }
                }
                _ => this.layer.close(),
            }
            cx.notify();
        });
        self.layer.open(&sheet, sub);
    }

    fn open_new_prefix(&mut self, cx: &mut Context<Self>) {
        let osk = cx.new(|_| Osk::new(tr!("New prefix name"), ""));
        let sub = cx.subscribe(&osk, |this, _, ev: &OskEvent, cx| {
            if let OskEvent::Done(text) = ev {
                let name = text.trim().to_string();
                if !name.is_empty() {
                    this.create_prefix(name, cx);
                }
            }
            this.layer.close();
            cx.notify();
        });
        self.layer.open(&osk, sub);
    }

    fn open_console_add_source(&mut self, cx: &mut Context<Self>) {
        let osk = cx.new(|_| Osk::new(tr!("Add GitHub Proton source"), ""));
        let sub = cx.subscribe(&osk, |this, _, ev: &OskEvent, cx| {
            if let OskEvent::Done(text) = ev {
                let input = text.trim().to_string();
                if !input.is_empty() {
                    this.add_custom_source_quick(input, cx);
                }
            }
            this.layer.close();
            cx.notify();
        });
        self.layer.open(&osk, sub);
    }

    fn open_console_remove_source(&mut self, cx: &mut Context<Self>) {
        if !self.source.is_custom() {
            return;
        }
        let kind = self.source.kind().to_owned();
        let msg = tr!("Remove {name}? Builds already installed stay on disk.", name = kind);
        let sheet = cx.new(|_| {
            Sheet::new(
                kind.clone(),
                Some(msg),
                vec![Row::action("keep", tr!("Keep it")), Row::action("rm-src-yes", tr!("Remove")).icon(Icon::FaTrash).danger()],
            )
        });
        let sub = cx.subscribe(&sheet, move |this, _, ev: &SheetEvent, cx| {
            let SheetEvent::Activate(id) = ev;
            this.layer.close();
            if id.as_ref() == "rm-src-yes" {
                this.remove_custom_source(kind.clone(), cx);
            }
            cx.notify();
        });
        self.layer.open(&sheet, sub);
    }

    fn console_rows(&self) -> Vec<Row> {
        if self.view == View::Prefixes {
            return self.console_prefix_rows();
        }
        let mut rows = vec![
            Row::toggle("steam", tr!("Install Proton into Steam"), self.download_to_steam)
                .desc(tr!("New Proton builds also go to Steam's compatibility tools")),
            Row::action("refresh", if self.checking() { tr!("Fetching releases\u{2026}") } else { tr!("Refresh the release list") })
                .icon(Icon::Refresh)
                .enabled(!self.checking() && !self.offline),
            Row::action("add-source", tr!("Add source")).icon(Icon::Add).enabled(!self.offline),
        ];
        if self.source.is_custom() {
            rows.push(Row::action("remove-source", tr!("Remove source")).icon(Icon::FaTrash).danger());
        }
        rows.extend(self.console_clear_search());
        rows.push(Row::header(self.source.kind().to_owned()));
        for r in self.console_versions() {
            let job = self.job(&r.version);
            let state = match &job {
                Some(_) => size_text(job.as_ref(), &r).to_string(),
                None if r.installed() && r.has_update() => tr!("Update available \u{b7} {size}", size = size_text(None, &r)),
                None if r.installed() => {
                    let state = tr!("Installed \u{b7} {size}", size = size_text(None, &r));
                    if self.is_default(&r) {
                        format!("{state} \u{b7} {}", tr!("Default"))
                    } else {
                        state
                    }
                }
                None => format!("{} \u{b7} {}", super::release_date(&r), size_text(None, &r)),
            };
            let row = Row::info(SharedString::from(format!("v:{}", r.version)), r.version.clone(), state);
            rows.push(if r.installed() { row.icon(Icon::Check) } else { row.icon(Icon::CloudDownload) });
        }
        rows
    }

    fn open_version_sheet(&mut self, version: &str, cx: &mut Context<Self>) {
        let Some(r) = self.releases.iter().find(|r| r.version == version).cloned() else { return };
        let job = self.job(version);
        let mut rows = Vec::new();
        match &job {
            Some(j) if j.kind != JobKind::Remove => rows.push(Row::action("cancel", tr!("Cancel the download")).icon(Icon::Close)),
            Some(_) => {}
            None if r.installed() => {
                if r.has_update() {
                    rows.push(Row::action("install", tr!("Update")).icon(Icon::Update));
                }
                rows.push(Row::action("remove", tr!("Remove\u{2026}")).icon(Icon::FaTrash).danger());
            }
            None => rows.push(Row::action("install", tr!("Install")).icon(Icon::Download)),
        }
        if rows.is_empty() {
            return;
        }
        let message = Some(format!("{} \u{b7} {}", r.kind, size_text(job.as_ref(), &r)));
        let sheet = cx.new(|_| Sheet::new(r.version.clone(), message, rows));
        let mut asked = None;
        let sub = cx.subscribe(&sheet, move |this, sheet, ev: &SheetEvent, cx| {
            let SheetEvent::Activate(id) = ev;
            match id.as_ref() {
                "install" => {
                    this.layer.close();
                    this.manager.start_install(r.clone());
                }
                "cancel" => {
                    this.layer.close();
                    this.manager.cancel(&r.version);
                }
                "remove" | "remove-yes" => {
                    let unknown = this.unknown_note();
                    this.retry_usage(cx);
                    let note = this.removal_note(&r);
                    if id.as_ref() == "remove-yes" && note.is_some() && note == asked {
                        this.layer.close();
                        this.manager.start_remove(r.clone());
                    } else {
                        let yes = Row::action("remove-yes", tr!("Remove")).icon(Icon::FaTrash).danger();
                        let text = note.as_deref().unwrap_or(unknown);
                        ask(&sheet, tr!("Remove {version}?", version = r.version), text, yes, cx);
                        asked = note;
                    }
                }
                _ => this.layer.close(),
            }
            cx.notify();
        });
        self.layer.open(&sheet, sub);
    }

    fn open_console_search(&mut self, cx: &mut Context<Self>) {
        let title = if self.view == View::Prefixes { tr!("Search prefixes") } else { tr!("Search versions") };
        let osk = cx.new(|_| Osk::new(title, &self.console_query));
        let sub = cx.subscribe(&osk, |this, _, ev: &OskEvent, cx| {
            if let OskEvent::Done(text) = ev {
                this.console_query = text.trim().to_string();
                this.console_list.reset();
            }
            this.layer.close();
            cx.notify();
        });
        self.layer.open(&osk, sub);
    }

    pub(super) fn render_console(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
        let rows = self.console_rows();
        let tab = self.console_tab();
        let mut tabs: Vec<SharedString> = self.sources.iter().map(|s| SharedString::from(s.kind().to_owned())).collect();
        tabs.push(tr!("Prefixes").into());
        let about: String = if self.view == View::Prefixes {
            tr!("Where your games keep their Windows files and saves. A opens what can be done with a prefix; choose a game's prefix in its Wine settings.").to_owned()
        } else {
            self.source.explanation()
        };
        let list = self.console_list.render_cards("console-wine", &rows, !self.layer.is_open());
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(u(36.))
                    .h(u(76.))
                    .px(u(46.))
                    .child(kit::wordmark(tr!("WINE MANAGER")))
                    .child(kit::tabs(&tabs, tab))
                    .child(div().flex_1())
                    .child(kit::clock()),
            )
            .child(div().px(u(46.)).pb(u(14.)).max_w(u(900.)).child(kit::body_text(about)))
            .child(div().flex().flex_col().flex_1().min_h_0().px(u(46.)).pb(u(16.)).child(if self.loaded {
                list.into_any_element()
            } else {
                kit::body_text(tr!("Reading the release lists\u{2026}")).into_any_element()
            }))
            .children(self.layer.view())
            .into_any_element()
    }
}

impl PadTarget for WineManagerPage {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        let tab = self.console_tab();
        let n = self.sources.len() + 1;
        match pad {
            Pad::LB | Pad::RB => {
                let next = if pad == Pad::RB { (tab + 1) % n } else { (tab + n - 1) % n };
                match self.sources.get(next).cloned() {
                    Some(src) => self.select_source(src),
                    None => self.select_prefixes(cx),
                }
                self.leave_console_tab();
            }
            Pad::Y => self.open_console_search(cx),
            Pad::X if self.view == View::Prefixes => self.load_usage(cx),
            Pad::X if !self.checking() && !self.offline => {
                let active = self.source.clone();
                self.check(&active, CheckMode::Manual);
            }
            _ => {
                let rows = self.console_rows();
                match self.console_list.on_pad(pad, &rows) {
                    Outcome::Changed(id, Value::Toggle(on)) if id.as_ref() == "steam" => self.set_download_to_steam(on, cx),
                    Outcome::Activate(id) => match id.as_ref() {
                        "refresh" => {
                            let active = self.source.clone();
                            self.check(&active, CheckMode::Manual);
                        }
                        "add-source" => self.open_console_add_source(cx),
                        "remove-source" => self.open_console_remove_source(cx),
                        "pfx-new" => self.open_new_prefix(cx),
                        v if v.starts_with("pfx:") => {
                            if let Ok(i) = v[4..].parse::<usize>() {
                                self.open_prefix_sheet(i, cx);
                            }
                        }
                        "clear-search" => self.console_query.clear(),
                        v if v.starts_with("v:") => self.open_version_sheet(&v[2..], cx),
                        _ => {}
                    },
                    Outcome::Ignored => return false,
                    _ => {}
                }
            }
        }
        cx.notify();
        true
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        if let Some(h) = self.layer.hints(cx) {
            return h;
        }
        vec![hint(Btn::A, tr!("Select")), hint(Btn::Bumpers, tr!("Source")), hint(Btn::Y, tr!("Search")), hint(Btn::X, tr!("Refresh"))]
    }
}
