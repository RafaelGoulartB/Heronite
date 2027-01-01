//! The library and actions of an enabled store extension. Drawing or visiting
//! the page reads only the library, the manifest and the published snapshot.

use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::manifest::{DataScope, DataType, Manifest, NavPage};
use heronite_ext::ExtSnapshot;
use heronite_i18n::tr;
use serde_json::json;

use super::ext_page::ExtPage;
use super::shelf::{covers_width, games_card, has_more_tile, GameArt, Of, Shelf};
use super::{stores, Page, PageCtx, PageEvent};
use crate::console::kit::{self, u};
use crate::console::list::{ListNav, Outcome, Row};
use crate::console::{Hint, Pad, PadTarget};
use crate::icons::Icon;
use crate::services::extensions::extensions_started;
use crate::theme;
use crate::ui::controls::{icon_badge, icon_button_sm, panel_button, row_lead, ButtonKind};
use crate::ui::hui::{self, contribution_slot, ext_icon, slots, Contribution};

pub struct ExtStorePage {
    page: ExtPage,
    shelf: Shelf,
    list: ListNav,
    running: Option<String>,
    error: Option<String>,
}

impl EventEmitter<PageEvent> for ExtStorePage {}

struct Action<'a> {
    id: String,
    label: &'a str,
    icon: Icon,
    target: Target<'a>,
}

enum Target<'a> {
    Command(&'a str),
    Page(&'a NavPage),
}

/// The same actions on desktop and console. A store can offer a page
/// instead of commands. A workflow replacement needs its own caller's args.
fn actions(m: &Manifest) -> Vec<Action<'_>> {
    let visible = |kind, id: &str| {
        let (slot, key) = contribution_slot(kind, &m.id, id);
        !slots::is_hidden(slot, &key)
    };
    let commands: Vec<_> = m
        .contributes
        .commands
        .iter()
        .filter(|c| c.replaces.is_none() && visible(Contribution::Command, &c.id))
        .map(|c| Action {
            id: format!("command-{}", c.id),
            label: &c.label,
            icon: c.icon.as_deref().map_or(Icon::PlayArrow, ext_icon),
            target: Target::Command(&c.id),
        })
        .collect();
    if !commands.is_empty() {
        return commands;
    }
    m.contributes
        .nav_pages
        .iter()
        .filter(|p| p.replaces.is_none() && visible(Contribution::NavPage, &p.id))
        .map(|p| Action {
            id: format!("page-{}", p.id),
            label: &p.label,
            icon: p.icon.as_deref().map_or(Icon::OpenInNew, ext_icon),
            target: Target::Page(p),
        })
        .collect()
}

/// A store may publish the same global status its settings show.
fn status<'a>(m: &Manifest, snapshot: &'a ExtSnapshot) -> Option<&'a str> {
    let field = m.data_key("status")?;
    if field.kind != DataType::Status || field.scope != DataScope::Global {
        return None;
    }
    let text = snapshot.get_global(&m.id, "status")?.get("text")?.as_str()?.trim();
    (!text.is_empty()).then_some(text)
}

fn shelf_of(page: ExtPage) -> Of {
    Of::Extension { id: page.ids().expect("registered extension store").0, name: page.title() }
}

impl ExtStorePage {
    pub fn new(page: ExtPage, ctx: PageCtx, cx: &mut Context<Self>) -> Self {
        stores::watch(cx);
        let shelf = Shelf::new(shelf_of(page), &ctx.data_paths, &ctx.app, cx);
        Self { page, shelf, list: ListNav::default(), running: None, error: None }
    }

    fn manifest(&self) -> Option<Arc<Manifest>> {
        let (id, _) = self.page.ids()?;
        hui::cached_manifests().into_iter().find(|m| m.id == id && m.library.is_some())
    }

    /// Resolve against the current manifest again on activation. The store
    /// may have been updated or turned off since the button was drawn.
    fn activate(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        let Some(m) = self.manifest() else { return };
        let Some(action) = actions(&m).into_iter().find(|a| a.id == id) else { return };
        let Some(svc) = extensions_started(cx) else { return };
        self.error = None;
        match action.target {
            Target::Page(page) => {
                self.error = svc.update(cx, |s, cx| s.open_surface(&m.id, &page.surface, json!({ "pageId": page.id }), cx)).err();
            }
            Target::Command(command) => {
                self.running = Some(action.id);
                let task = svc.update(cx, |s, cx| s.invoke_command(&m.id, command, json!({}), true, cx));
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    this.update(cx, |this, cx| {
                        this.running = None;
                        this.error = result.err();
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn console_rows(&self, m: &Manifest, cx: &App) -> Vec<Row> {
        let mut rows = vec![Row::header(format!("{} \u{b7} {}", self.page.title(), tr!("Extension")))];
        let line = stores::extension_line(&m.id, cx);
        let description = m.description.as_deref().unwrap_or_default().trim();
        if GameArt::extension_counts(&m.id, cx).is_some_and(|(total, _)| total > 0) {
            let detail = if description.is_empty() { line } else { format!("{line} \u{b7} {description}") };
            rows.push(Row::action("see-all", m.name.clone()).desc(detail).verb(tr!("See all")));
        } else {
            rows.push(Row::info("library", m.name.clone(), line).desc(description.to_owned()));
        }
        if let Some(text) = status(m, &hui::cached_snapshot()) {
            rows.push(Row::info("status", tr!("Status"), text.to_owned()));
        }
        for action in actions(m) {
            let busy = self.running.as_ref() == Some(&action.id);
            let row = Row::action(action.id, action.label.to_owned()).action_icon(action.icon).enabled(self.running.is_none());
            rows.push(if busy { row.desc(tr!("Running\u{2026}")) } else { row });
        }
        if let Some(error) = &self.error {
            rows.push(Row::info("error", error.clone(), "").danger());
        }
        rows.push(Row::action("extensions", tr!("Extensions")).action_icon(Icon::Settings));
        rows
    }

    fn render_console(&mut self, m: &Manifest, cx: &App) -> AnyElement {
        let rows = self.console_rows(m, cx);
        let list = self.list.render_cards("ext-store-console", &rows, true);
        div()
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
                    .gap(u(36.))
                    .child(kit::wordmark(&stores::title().to_uppercase()))
                    .child(stores::console_tabs(Page::Ext(self.page)))
                    .child(div().flex_1())
                    .child(kit::clock()),
            )
            .child(div().flex().flex_col().flex_1().min_h_0().px(u(46.)).pb(u(16.)).child(list))
            .into_any_element()
    }
}

impl Render for ExtStorePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(m) = self.manifest() else {
            return div().child(tr!("This page is not available.")).into_any_element();
        };
        if crate::console::active() {
            return self.render_console(&m, cx);
        }
        let mut buttons = div().flex().flex_wrap().max_w_full().gap(px(8.));
        for (i, action) in actions(&m).into_iter().enumerate() {
            let id = action.id;
            let kind = if i == 0 { ButtonKind::Primary } else { ButtonKind::Glass };
            let label = if self.running.as_ref() == Some(&id) { tr!("Running\u{2026}") } else { action.label };
            buttons = buttons.child(
                icon_button_sm(
                    SharedString::from(format!("store-{}-{id}", m.id)),
                    kind,
                    action.icon,
                    label.to_owned(),
                    self.running.is_none(),
                    cx.listener(move |this, _, _, cx| this.activate(&id, cx)),
                )
                .max_w_full()
                .min_h(px(theme::BUTTON_H_SM))
                .h_auto()
                .py(px(5.))
                .whitespace_normal()
                .text_center(),
            );
        }
        let controls = row_lead(icon_badge(Icon::Extension), m.name.clone(), status(&m, &hui::cached_snapshot()), buttons);
        let mut rows = vec![controls.into_any_element()];
        if let Some(err) = &self.error {
            rows.push(div().py(px(12.)).text_size(px(13.)).text_color(theme::danger_text()).child(err.clone()).into_any_element());
        }
        let settings = panel_button("store-extensions", Icon::Settings, 17.)
            .role(Role::Button)
            .aria_label(tr!("Extensions"))
            .tooltip(crate::ui::tooltip(tr!("Extensions")))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PageEvent::OpenExtensions)));
        let width = covers_width(stores::content_width(window));
        let see_all = GameArt::extension_counts(&m.id, cx).filter(|(n, _)| *n > 0 && !has_more_tile(*n, width)).map(|_| {
            icon_button_sm(
                "store-all",
                ButtonKind::Glass,
                Icon::GridView,
                tr!("See all"),
                true,
                cx.listener(|this, _, _, cx| {
                    cx.emit(PageEvent::ShowGames(shelf_of(this.page)));
                }),
            )
        });
        self.shelf.set(shelf_of(self.page));
        let covers = self.shelf.render(width, window, cx);
        let games =
            games_card(tr!("Your library"), stores::extension_line(&m.id, cx), div().children(see_all), Some(settings), covers, rows);
        let lead = m.description.clone().unwrap_or_default();
        stores::sheet(format!("store-{}", m.id), Page::Ext(self.page), lead, window, cx, games).into_any_element()
    }
}

impl PadTarget for ExtStorePage {
    fn on_pad(&mut self, pad: Pad, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(next) = stores::switch(Page::Ext(self.page), pad) {
            cx.emit(PageEvent::Navigate(next));
            return true;
        }
        let Some(m) = self.manifest() else { return false };
        let rows = self.console_rows(&m, cx);
        match self.list.on_pad(pad, &rows) {
            Outcome::Activate(id) if id.as_ref() == "see-all" => cx.emit(PageEvent::ShowGames(shelf_of(self.page))),
            Outcome::Activate(id) if id.as_ref() == "extensions" => cx.emit(PageEvent::OpenConsoleExtensions),
            Outcome::Activate(id) => self.activate(id.as_ref(), cx),
            Outcome::Ignored => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        self.manifest().map_or_else(Vec::new, |m| self.list.hints(&self.console_rows(&m, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::{actions, status, Action, Manifest, Target};
    use heronite_ext::{manifest::parse, ExtDataStore};
    use serde_json::json;

    fn store(extra: &str) -> Manifest {
        parse(&format!(
            r#"api = 1
id = "sample-store"
name = "Sample"
version = "1.0.0"
author = "Tests"
main = "main.js"

[permissions.library]
store = true
[library]
name = "Games"
store = "sample"
{extra}"#
        ))
        .unwrap()
    }

    #[test]
    fn store_actions_prefer_commands_to_a_duplicate_account_page() {
        let page = r#"[[contributes.nav_pages]]
id = "account"
surface = "login"
label = "My account"
"#;
        let m = store(page);
        assert!(matches!(actions(&m).as_slice(), [Action { target: Target::Page(p), .. }] if p.surface == "login"));
        let m = store(&format!("{page}[[contributes.commands]]\nid = \"open\"\nlabel = \"Account and sync\""));
        assert!(matches!(actions(&m).as_slice(), [Action { target: Target::Command("open"), .. }]));
        assert!(actions(&store("")).is_empty());
    }

    #[test]
    fn command_ids_are_distinct_even_when_labels_match_and_workflows_are_excluded() {
        let m = store(
            r#"[[contributes.commands]]
id = "personal"
label = "Sync"
[[contributes.commands]]
id = "family"
label = "Sync"
[[contributes.commands]]
id = "add"
label = "Add"
replaces = "library.add"
"#,
        );
        let ids = actions(&m).into_iter().map(|a| a.id).collect::<Vec<_>>();
        assert_eq!(ids, ["command-personal", "command-family"]);
    }

    #[test]
    fn status_is_only_the_stores_declared_global_status() {
        let fields = "[[data]]\nkey = \"status\"\nscope = \"global\"\ntype = \"status\"";
        let m = store(fields);
        let published = ExtDataStore::new();
        published.register_manifest(&m);
        published.set_global(&m.id, "status", json!({"text":"Ready","tone":"success"})).unwrap();
        let snapshot = published.snapshot();
        assert_eq!(status(&m, &snapshot), Some("Ready"));
        assert_eq!(status(&store(""), &snapshot), None);
        assert_eq!(status(&store(&fields.replace("global", "game")), &snapshot), None);
        assert_eq!(status(&store(&fields.replace("type = \"status\"", "type = \"string\"")), &snapshot), None);
        let mut other = store(fields);
        other.id = "other-store".into();
        assert_eq!(status(&other, &snapshot), None);
    }
}
