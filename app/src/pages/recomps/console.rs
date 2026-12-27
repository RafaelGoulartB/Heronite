//! The page in console mode: the installed recomps, then the catalogue as a list to search.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::fuzzy::fold;
use heronite_i18n::{tr, trn};
use heronite_recomp::catalog::consoles;
use heronite_recomp::{console_name, Recomp};

use super::import::launchers;
use super::recomp::build_name;
use super::render::activity;
use super::{RecompsPage, Sort};
use crate::console::kit::{self, u};
use crate::console::layers::{open_osk, open_sheet, HasLayer};
use crate::console::list::{Outcome, Row, Value};
use crate::console::{hint, Btn, Hint, Layer, Pad, PadTarget};
use crate::icons::Icon;
use crate::pages::store_folder::StoreFolder;
use crate::pages::{Page, PageEvent};
use crate::services::recomps::{wine, JobState};
use crate::theme;

/// The most recomps listed: the search and the filters reach the others.
const MOST: usize = 60;

impl HasLayer for RecompsPage {
    fn layer_mut(&mut self) -> &mut Layer {
        &mut self.layer
    }
}

impl RecompsPage {
    /// The consoles there are recomps of, "every console" first.
    fn console_ids(&self, cx: &App) -> Vec<Option<String>> {
        let mut ids: Vec<String> = self.svc.read(cx).catalog().iter().flat_map(|c| &c.recomps).map(|r| r.console.clone()).collect();
        ids.sort_by_key(|id| consoles::order(id));
        ids.dedup();
        std::iter::once(None).chain(ids.into_iter().map(Some)).collect()
    }

    /// What a recomp's line says: its download, or its console and whether it is installed.
    fn console_line(&self, r: &Recomp, cx: &App) -> String {
        let svc = self.svc.read(cx);
        match svc.job_of(r) {
            Some(job) if job.running() => activity(job),
            Some(job) => match &job.state {
                JobState::Failed(why) => why.clone(),
                _ => String::new(),
            },
            None => {
                let state = svc.installed_of(r).map(|i| match svc.update_of(&i.app_name) {
                    Some(_) => tr!("Update available"),
                    None => tr!("Installed"),
                });
                [Some(console_name(&r.console)), state].into_iter().flatten().collect::<Vec<_>>().join("  \u{b7}  ")
            }
        }
    }

    fn console_rows(&mut self, cx: &App) -> Vec<Row> {
        let mut rows = Vec::new();
        let svc = self.svc.read(cx);
        if !svc.installed().is_empty() {
            rows.push(Row::header(tr!("Installed")));
        }
        let updates = svc.update_count();
        if updates > 0 {
            let line = trn!(updates, "{n} update available", "{n} updates available");
            rows.push(Row::action("update-all", tr!("Update all")).desc(line).icon(Icon::Update));
        }
        for i in svc.installed() {
            let line = match svc.catalog().and_then(|c| c.find(&i.from)) {
                Some(r) => self.console_line(r, cx),
                None => i.version.clone(),
            };
            rows.push(Row::action(format!("i:{}", i.app_name), i.name.clone()).desc(line).icon(Page::Recomps.icon()));
        }
        let offered = svc.offered().count();
        if offered > 0 {
            let from: Vec<_> = svc.offered().cloned().collect();
            let line =
                tr!("Installed with {launcher}. Bring them into your Collection, with their play time.", launcher = launchers(from.iter()));
            let label = trn!(offered, "Import {n} recomp", "Import {n} recomps");
            rows.push(Row::action("import", label).desc(line).icon(Icon::FolderOpen).enabled(!svc.importing()));
        }
        rows.push(Row::header(tr!("Browse")));
        let query = self.search.read(cx).value().trim().to_string();
        let shown = if query.is_empty() { tr!("All recomps").to_string() } else { query };
        rows.push(Row::text("search", tr!("Search"), shown).icon(Icon::FaSearch));
        let ids = self.console_ids(cx);
        let names = ids.iter().map(|id| id.as_deref().map_or(tr!("Every console"), console_name).into()).collect();
        let at = ids.iter().position(|id| *id == self.filter.console).unwrap_or(0);
        rows.push(Row::choice("console", tr!("Console"), names, at).icon(Page::Emulators.icon()));
        let sort = Sort::ALL.iter().position(|s| *s == self.filter.sort).unwrap_or(0);
        rows.push(Row::choice("sort", tr!("Sort by"), Sort::ALL.map(|s| s.label().into()).into(), sort).icon(Icon::Sort));
        if wine() {
            rows.push(Row::toggle("native", tr!("Only with a Linux version"), self.filter.native).icon(Icon::Tune));
        }
        let found = self.shown_recomps(cx).map(|shown| (shown.recomps.len(), shown.first(MOST).cloned().collect::<Vec<_>>()));
        match found {
            Some((0, _)) if self.svc.read(cx).catalog().is_some_and(|c| c.recomps.is_empty()) => {
                let why = self.svc.read(cx).problems().first().map(|(_, why)| why.clone()).unwrap_or_default();
                rows.push(Row::action("refresh", tr!("Try again")).desc(why).icon(Icon::Refresh));
            }
            Some((0, _)) => rows.push(Row::info("none", tr!("No recomp fits the search and the filters."), "")),
            Some((n, recomps)) => {
                rows.push(Row::header(trn!(n, "{n} recomp", "{n} recomps")));
                rows.extend(recomps.iter().map(|r| {
                    Row::action(format!("r:{}", r.key()), r.name.clone()).desc(self.console_line(r, cx)).icon(Page::Recomps.icon())
                }));
            }
            None => rows.push(Row::info("reading", tr!("Reading the catalogues\u{2026}"), "")),
        }
        rows.extend(self.folder.read(cx).console_rows());
        rows
    }

    fn console_activate(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            "update-all" => self.update_all(cx),
            "import" => {
                let keys: Vec<String> = self.svc.read(cx).offered().map(|f| f.key()).collect();
                self.svc.update(cx, |s, cx| s.import(&keys, cx));
            }
            "refresh" => self.svc.update(cx, |s, cx| s.refresh(cx)),
            "search" => {
                let now = self.search.read(cx).value().to_string();
                open_osk(&mut self.layer, tr!("Search recomps and games"), &now, window, cx, |this: &mut Self, text, window, cx| {
                    this.search.update(cx, |s, cx| s.set_value(text.clone(), window, cx));
                    this.set_filter(|f| f.query = fold(text.trim()), cx);
                });
            }
            _ => {
                if let Some(app) = id.strip_prefix("i:") {
                    let app = app.to_string();
                    self.installed_sheet(&app, window, cx);
                } else if let Some(key) = id.strip_prefix("r:") {
                    if let Some(r) = self.find(key, cx) {
                        self.recomp_sheet(&r, window, cx);
                    }
                } else {
                    let folder = self.folder.clone();
                    StoreFolder::console_activate(&folder, id, &mut self.layer, window, cx);
                }
            }
        }
    }

    fn console_changed(&mut self, id: &str, value: Value, cx: &mut Context<Self>) {
        match value {
            Value::Toggle(on) => self.set_filter(|f| f.native = on, cx),
            Value::Choice { index, .. } if id == "console" => {
                let picked = self.console_ids(cx).into_iter().nth(index).flatten();
                self.set_filter(|f| f.console = picked, cx);
            }
            Value::Choice { index, .. } => self.set_filter(|f| f.sort = Sort::ALL.get(index).copied().unwrap_or_default(), cx),
            _ => {}
        }
    }

    fn installed_sheet(&mut self, app_name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let svc = self.svc.read(cx);
        let Some(i) = svc.installed().iter().find(|i| i.app_name == app_name).cloned() else { return };
        let recomp = svc.catalog().and_then(|c| c.find(&i.from)).cloned();
        let running = recomp.as_ref().and_then(|r| svc.job_of(r)).is_some_and(|j| j.running());
        let mut rows = vec![Row::action("play", tr!("Play")).icon(Icon::PlayArrow).enabled(!running && !i.broken)];
        if running {
            rows.push(Row::action("cancel", tr!("Cancel the download")).icon(Icon::Cancel));
        } else if let Some((_, build)) = svc.update_of(app_name) {
            rows.push(Row::action("update", tr!("Update")).desc(build.version.clone()).icon(Icon::Download));
        }
        rows.push(Row::action("show", tr!("Show in the Collection")).icon(Page::Collection.icon()));
        rows.push(Row::action("remove", tr!("Uninstall\u{2026}")).icon(Icon::FaTrash).danger().enabled(!running));
        let title = i.name.clone();
        open_sheet(&mut self.layer, title, Some(i.version.clone()), rows, window, cx, move |this: &mut Self, pick, _, cx| match pick {
            "play" => cx.emit(PageEvent::Play(i.game_key())),
            "update" => this.update(&i.app_name, cx),
            "cancel" => {
                if let Some(r) = &recomp {
                    this.svc.update(cx, |s, _| s.cancel(r));
                }
            }
            "show" => cx.emit(PageEvent::ShowGame(i.game_key())),
            "remove" => cx.emit(PageEvent::Uninstall(i.game_key())),
            _ => {}
        });
    }

    fn recomp_sheet(&mut self, r: &Recomp, window: &mut Window, cx: &mut Context<Self>) {
        let svc = self.svc.read(cx);
        if let Some(i) = svc.installed_of(r).cloned() {
            return self.installed_sheet(&i.app_name, window, cx);
        }
        let rows: Vec<Row> = if svc.job_of(r).is_some_and(|j| j.running()) {
            vec![Row::action("cancel", tr!("Cancel the download")).icon(Icon::Cancel)]
        } else {
            let builds = r.builds_here(wine()).enumerate();
            builds
                .map(|(n, b)| {
                    let from = tr!("{version}, from {catalogue}", version = b.version, catalogue = b.source.name());
                    Row::action(format!("b:{n}"), tr!("Install: {build}", build = build_name(b))).desc(from).icon(Icon::Download)
                })
                .collect()
        };
        let needs = match rows.is_empty() {
            true => tr!("There is no file Heronite can install on this computer.").to_string(),
            false => tr!("It needs your own copy of {game}", game = r.game),
        };
        let about: String = r.about.lines().next().unwrap_or_default().chars().take(240).collect();
        let message = [about, needs].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
        let r = r.clone();
        open_sheet(&mut self.layer, r.name.clone(), Some(message), rows, window, cx, move |this: &mut Self, pick, _, cx| {
            if pick == "cancel" {
                this.svc.update(cx, |s, _| s.cancel(&r));
            } else if let Some(n) = pick.strip_prefix("b:").and_then(|n| n.parse::<usize>().ok()) {
                if let Some(build) = r.builds_here(wine()).nth(n).cloned() {
                    this.install(&r, &build, cx);
                }
            }
        });
    }

    pub(super) fn render_console(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.console_rows(cx);
        let open = self.layer.is_open();
        let list = self.console_list.render_cards("console-recomps", &rows, !open);
        let lead = tr!("Console games rebuilt by fans to run natively on a PC. You bring your own copy of each game.");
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
                    .h(u(76.))
                    .px(u(46.))
                    .child(kit::wordmark(&Page::Recomps.title().to_uppercase()))
                    .child(div().flex_1())
                    .child(kit::clock()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(u(10.))
                    .px(u(46.))
                    .pb(u(16.))
                    .child(kit::body_text(lead).text_color(theme::text_muted()))
                    .child(list),
            )
            .children(self.layer.view())
            .into_any_element()
    }
}

impl PadTarget for RecompsPage {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        let rows = self.console_rows(cx);
        let used = match self.console_list.on_pad(pad, &rows) {
            Outcome::Activate(id) => {
                self.console_activate(&id, window, cx);
                true
            }
            Outcome::Changed(id, value) => {
                self.console_changed(&id, value, cx);
                true
            }
            Outcome::Ignored => false,
            _ => true,
        };
        cx.notify();
        used
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        self.layer.hints(cx).unwrap_or_else(|| vec![hint(Btn::A, tr!("Select"))])
    }
}
