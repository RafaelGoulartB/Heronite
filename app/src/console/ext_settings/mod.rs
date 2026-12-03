//! Extensions in console mode: what the installed extensions offer to run
//! (their commands and pages) and a page for each of them with its
//! settings, permissions and activity, all with the controller. Opened from
//! the console menu (☰ → Extensions).
//!
//! LB / RB turn between "Commands" and "Installed"; A on an installed
//! extension opens its page (LB / RB: its settings pages, Permissions,
//! Activity), X turns it on or off.

mod catalog;
mod detail;
mod fields;
mod rules;

use std::collections::HashMap;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use serde_json::json;

use self::detail::Detail;
use super::kit::{self, u};
use super::layers::HasLayer;
use super::list::{ListNav, Outcome, Row, RowStyle};
use super::{hint, Btn, Hint, Layer, Pad, PadTarget};
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::services::extensions::{extensions_service, ExtensionsEvent, ExtensionsService, InstalledExtSummary};
use crate::theme;
use crate::ui::hui::ext_icon;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Top {
    Commands,
    Installed,
}

/// What a row of the lists does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Pick {
    Command(String, String),
    Page(String, String),
    Extension(String),
}

/// The Extensions screen of console mode.
pub struct ExtensionsConsole {
    svc: Entity<ExtensionsService>,
    nav: ListNav,
    layer: Layer,
    top: Top,
    detail: Option<Detail>,
    /// What the last action said: `(is an error, text)`.
    notice: Option<(bool, String)>,
    /// The command running (its row id).
    running: Option<String>,
}

impl EventEmitter<DialogEvent> for ExtensionsConsole {}

impl HasLayer for ExtensionsConsole {
    fn layer_mut(&mut self) -> &mut Layer {
        &mut self.layer
    }
}

impl ExtensionsConsole {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let svc = extensions_service(cx);
        cx.subscribe(&svc, |_, _, ev: &ExtensionsEvent, cx| {
            if matches!(ev, ExtensionsEvent::Changed) {
                cx.notify();
            }
        })
        .detach();
        let mut nav = ListNav::default();
        nav.set_style(RowStyle::Card);
        let any_commands = svc.read(cx).installed().iter().any(|e| e.enabled() && e.manifest.as_ref().is_some_and(|m| has_commands(m)));
        Self {
            svc,
            nav,
            layer: Layer::default(),
            top: if any_commands { Top::Commands } else { Top::Installed },
            detail: None,
            notice: None,
            running: None,
        }
    }

    fn installed(&self, cx: &App) -> Vec<InstalledExtSummary> {
        self.svc.read(cx).installed().to_vec()
    }

    /// The rows of the list the screen shows, and what each does.
    fn list(&self, cx: &App) -> (Vec<Row>, HashMap<String, Pick>) {
        let (mut rows, mut picks) = (Vec::new(), HashMap::new());
        if self.svc.read(cx).disabled() {
            // Off for this run (the reason is above the list): what is
            // installed, each turned on or off for the next start.
            for ext in self.svc.read(cx).off_list() {
                let id = format!("e:{}", ext.id);
                let state = if ext.enabled { tr!("Enabled") } else { tr!("Disabled") };
                let version = if ext.version.is_empty() { String::new() } else { format!("v{} \u{b7} ", ext.version) };
                rows.push(Row::action(id.clone(), ext.name.clone()).icon(Icon::Extension).desc(format!("{version}{state}")).verb(state));
                picks.insert(id, Pick::Extension(ext.id.clone()));
            }
            if rows.is_empty() {
                rows.push(Row::info("none", tr!("No extensions installed yet"), ""));
            }
            return (rows, picks);
        }
        let installed = self.installed(cx);
        match self.top {
            Top::Commands => {
                for ext in installed.iter().filter(|e| e.enabled() && e.error.is_none() && e.stopped().is_none()) {
                    let Some(m) = &ext.manifest else { continue };
                    if !has_commands(m) {
                        continue;
                    }
                    let mut head = Row::header(m.name.clone());
                    head.id = format!("h:{}", ext.id).into();
                    rows.push(head);
                    for c in &m.contributes.commands {
                        let id = format!("c:{}:{}", ext.id, c.id);
                        let busy = self.running.as_deref() == Some(id.as_str());
                        let row = Row::action(id.clone(), c.label.clone()).icon(c.icon.as_deref().map_or(Icon::PlayArrow, ext_icon));
                        rows.push(if busy { row.desc(tr!("Running\u{2026}")) } else { row });
                        picks.insert(id, Pick::Command(ext.id.clone(), c.id.clone()));
                    }
                    for p in &m.contributes.nav_pages {
                        let id = format!("p:{}:{}", ext.id, p.id);
                        rows.push(
                            Row::action(id.clone(), p.label.clone())
                                .icon(p.icon.as_deref().map_or(Icon::OpenInNew, ext_icon))
                                .verb(tr!("Open")),
                        );
                        picks.insert(id, Pick::Page(ext.id.clone(), p.surface.clone()));
                    }
                }
                if rows.is_empty() {
                    rows.push(Row::info("none", tr!("No extension offers commands or pages."), ""));
                }
            }
            Top::Installed => {
                for ext in &installed {
                    let id = format!("e:{}", ext.id);
                    let (state, danger) = if ext.error.is_some() {
                        (tr!("Cannot load").to_owned(), true)
                    } else if ext.stopped().is_some() {
                        (tr!("Stopped after errors").to_owned(), true)
                    } else if ext.enabled() {
                        (tr!("Enabled").to_owned(), false)
                    } else {
                        (tr!("Disabled").to_owned(), false)
                    };
                    let version = ext.manifest.as_ref().map(|m| format!("v{}", m.version)).unwrap_or_default();
                    let row = Row::action(id.clone(), ext.name().to_owned())
                        .icon(Icon::Extension)
                        .desc(format!("{version} \u{b7} {state}"))
                        .verb(state);
                    rows.push(if danger { row.danger() } else { row });
                    picks.insert(id, Pick::Extension(ext.id.clone()));
                }
                if rows.is_empty() {
                    rows.push(Row::info("none", tr!("No extensions installed yet"), ""));
                }
            }
        }
        (rows, picks)
    }

    fn run_command(&mut self, row_id: String, ext_id: String, command: String, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        self.running = Some(row_id);
        self.notice = None;
        let task = self.svc.update(cx, |s, cx| s.invoke_command(&ext_id, &command, json!({}), true, cx));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            this.update(cx, |this, cx| {
                this.running = None;
                this.notice = Some(match res {
                    Ok(_) => (false, tr!("Action completed.").to_owned()),
                    Err(e) => (true, e),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn toggle_enabled(&mut self, ext_id: &str, cx: &mut Context<Self>) {
        let on = {
            let s = self.svc.read(cx);
            if s.disabled() {
                s.off_list().iter().find(|e| e.id == ext_id).map(|e| !e.enabled)
            } else {
                s.installed_ext(ext_id).map(|e| !(e.enabled() && e.stopped().is_none()))
            }
        };
        let Some(on) = on else { return };
        let task = self.svc.update(cx, |s, cx| s.set_enabled(ext_id, on, cx));
        cx.spawn(async move |this, cx| {
            if let Err(e) = task.await {
                this.update(cx, |this, cx| {
                    this.notice = Some((true, e));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn list_pad(&mut self, pad: Pad, cx: &mut Context<Self>) -> bool {
        let (rows, picks) = self.list(cx);
        let focused = self.nav.focused(&rows).and_then(|r| picks.get(r.id.as_ref()).cloned());
        match pad {
            // Off for this run: only what is installed (no commands to run).
            Pad::LB | Pad::RB if self.svc.read(cx).disabled() => {}
            Pad::LB | Pad::RB => {
                self.top = if self.top == Top::Commands { Top::Installed } else { Top::Commands };
                self.nav.reset();
            }
            Pad::X => {
                if let Some(Pick::Extension(id)) = focused {
                    self.toggle_enabled(&id, cx);
                }
            }
            _ => match self.nav.on_pad(pad, &rows) {
                Outcome::Activate(row) => match picks.get(row.as_ref()).cloned() {
                    Some(Pick::Command(ext, cmd)) => self.run_command(row.to_string(), ext, cmd, cx),
                    Some(Pick::Page(ext, surface)) => {
                        if let Err(e) = self.svc.update(cx, |s, cx| s.open_surface(&ext, &surface, json!({}), cx)) {
                            self.notice = Some((true, e));
                        }
                    }
                    // Off for this run: no page to open, A turns it on or off for the next start.
                    Some(Pick::Extension(id)) if self.svc.read(cx).disabled() => self.toggle_enabled(&id, cx),
                    Some(Pick::Extension(id)) => self.open_detail(id, cx),
                    None => {}
                },
                Outcome::Moved | Outcome::Edge(_) | Outcome::Ignored | Outcome::Changed(..) => {}
            },
        }
        cx.notify();
        true
    }
}

fn has_commands(m: &heronite_ext::manifest::Manifest) -> bool {
    !m.contributes.commands.is_empty() || !m.contributes.nav_pages.is_empty()
}

impl PadTarget for ExtensionsConsole {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        if self.detail.is_some() {
            return self.detail_pad(pad, window, cx);
        }
        if pad == Pad::B {
            cx.emit(DialogEvent::Close);
            return true;
        }
        self.list_pad(pad, cx)
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        if let Some(h) = self.layer.hints(cx) {
            return h;
        }
        if self.detail.is_some() {
            return self.detail_hints();
        }
        if self.svc.read(cx).disabled() {
            return vec![hint(Btn::A, tr!("Turn on or off")), hint(Btn::B, tr!("Back"))];
        }
        let mut h = vec![hint(Btn::A, if self.top == Top::Commands { tr!("Run") } else { tr!("Open") }), hint(Btn::Bumpers, tr!("Tab"))];
        if self.top == Top::Installed {
            h.push(hint(Btn::X, tr!("Turn on or off")));
        }
        h.push(hint(Btn::B, tr!("Back")));
        h
    }
}

impl Render for ExtensionsConsole {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = !self.layer.is_open();
        let (title, tab_names, at, rows) = match &self.detail {
            Some(d) => {
                let read = self.svc.read(cx);
                let ext = read.installed_ext(&d.ext_id).cloned();
                let page = d.page(ext.as_ref(), &read.grants(&d.ext_id), read.undo_entries(&d.ext_id).len(), &read.snapshot());
                (ext.map_or_else(|| d.ext_id.clone(), |e| e.name().to_owned()), d.tab_names(), d.tab, page.rows)
            }
            // Off for this run: the installed ones only.
            None if self.svc.read(cx).disabled() => (tr!("Extensions").to_owned(), Vec::new(), 0, self.list(cx).0),
            None => {
                let names: Vec<SharedString> = vec![tr!("Commands").into(), tr!("Installed").into()];
                (tr!("Extensions").to_owned(), names, usize::from(self.top == Top::Installed), self.list(cx).0)
            }
        };
        // Off for this run: one list, no tabs to turn between.
        let tabs = (!tab_names.is_empty()).then(|| kit::tabs_within(&tab_names, at, 900.));
        let body = match self.detail.as_mut() {
            Some(d) => d.nav.render("console-ext-detail", &rows, active),
            None => self.nav.render("console-ext-list", &rows, active),
        };
        let (count, off) = {
            let s = self.svc.read(cx);
            match s.off_reason() {
                Some(off) => (s.off_list().len(), Some(off)),
                None => (s.installed().len(), None),
            }
        };
        div()
            .absolute()
            .inset_0()
            .child(kit::scrim())
            .child(
                div().absolute().inset_0().flex().items_center().justify_center().child(kit::panel_in(
                    "console-ext-manager",
                    div()
                        .w(u(980.))
                        .max_h(u(720.))
                        .flex()
                        .flex_col()
                        .gap(u(14.))
                        .p(u(28.))
                        .rounded(u(24.))
                        .bg(theme::console_sidebar())
                        .border_1()
                        .border_color(kit::ink(0.1))
                        .shadow(kit::shadow(0.5, 18., 48.))
                        .child(div().flex().items_center().justify_between().child(kit::title(title, 28.)).child(
                            div().text_size(u(13.)).text_color(theme::text_muted()).child(trn!(count, "{n} extension", "{n} extensions")),
                        ))
                        .children(tabs)
                        .children(off.map(|off| {
                            div()
                                .flex()
                                .flex_col()
                                .gap(u(4.))
                                .child(div().text_size(u(15.)).text_color(theme::text_primary()).child(off.text()))
                                .child(
                                    div()
                                        .text_size(u(13.))
                                        .text_color(theme::text_muted())
                                        .child(tr!("They stay installed. What you turn on or off here applies from the next start.")),
                                )
                        }))
                        .children(self.notice.clone().map(|(error, text)| {
                            div().text_size(u(14.)).text_color(if error { theme::danger_text() } else { theme::text_muted() }).child(text)
                        }))
                        .child(body.flex_1().min_h_0()),
                )),
            )
            .children(self.layer.view())
    }
}
