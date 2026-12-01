//! Console-mode HUI surface renderer ([`ExtSurfaceView`]) and what
//! extensions add to other console screens (`contrib`).
//!
//! Maps any validated `heronite_ext::hui::HuiSurface` (`Dialog`, `Wizard`,
//! `Page`, `Sheet`, `Widget`) and its `HuiNode` tree onto Console's native
//! `list::Row` / `Value` / `ListNav` + `Osk` controls, giving automatic
//! gamepad parity (`A` confirm/edit, `B` back/close, `X`/`Y` footer actions,
//! `LB`/`RB` tabs and wizard steps, `◀ ▶` toggles/selects/numbers) for every
//! extension surface.

mod contrib;
mod flatten;
pub mod picks;
mod text;

use std::collections::HashMap;
use std::path::Path;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::hui::HuiSurface;
use heronite_i18n::tr;
use serde_json::{json, Value as Json};

pub use contrib::{
    ext_console_shelves, ext_menu_entries, ext_menu_entry, ext_menu_item_label, ext_shelf_game_keys, ext_shelf_label, ext_shelf_surface,
    ExtMenuEntry, ExtTarget,
};
use flatten::{flatten, Ctx, Flat, RowBinding};

use super::kit::{self, u};
use super::layers::{open_osk, open_sheet, HasLayer};
use super::list::{ListNav, Outcome, Row, RowStyle, Value};
use super::{hint, Btn, Hint, Layer, Pad, PadTarget};
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::services::extensions::{self, ActiveSurfaceId, ExtensionsEvent, ExtensionsService};
use crate::theme;
use crate::ui::hui::effects::drain_pending_effects;
use crate::ui::hui::ext_display_name;
use crate::ui::hui::pictures::pictures;
use crate::ui::open_external;

/// Console-mode gamepad view for an active extension HUI surface.
pub struct ExtSurfaceView {
    surface_id: ActiveSurfaceId,
    ext_id: String,
    ext_name: String,
    svc: Entity<ExtensionsService>,
    nav: ListNav,
    layer: Layer,
    /// The tab each `Tabs` node shows (by node id).
    tabs: HashMap<String, usize>,
    /// Folder / file pickers an effect asked for, waiting for the browser.
    picks: Vec<picks::PickRequest>,
    /// What the last press could not do (a number that is not one).
    notice: Option<String>,
    last_msg: Option<Json>,
    last_good: Option<HuiSurface>,
}

impl EventEmitter<DialogEvent> for ExtSurfaceView {}

impl HasLayer for ExtSurfaceView {
    fn layer_mut(&mut self) -> &mut Layer {
        &mut self.layer
    }
}

impl ExtSurfaceView {
    pub fn new(surface_id: ActiveSurfaceId, cx: &mut Context<Self>) -> Self {
        let svc = extensions::extensions_service(cx);
        let (ext_id, initial) = {
            let read = svc.read(cx);
            let s = read.surface(surface_id);
            (s.map(|a| a.ext_id.clone()).unwrap_or_default(), s.and_then(|a| a.surface.clone()))
        };
        let ext_name = ext_display_name(&ext_id);
        cx.subscribe(&svc, |this, svc, ev: &ExtensionsEvent, cx| match ev {
            ExtensionsEvent::Action(extensions::ExtAppAction::CloseSurface(id)) if *id == this.surface_id => {
                cx.emit(DialogEvent::Close);
            }
            ExtensionsEvent::Changed => {
                if let Some(tree) = svc.read(cx).surface(this.surface_id).and_then(|a| a.surface.clone()) {
                    this.last_good = Some(tree);
                }
                drain_pending_effects(this.surface_id, &svc, cx);
                let asked = picks::take(this.surface_id, cx);
                this.picks.extend(asked);
                cx.notify();
            }
            _ => {}
        })
        .detach();
        drain_pending_effects(surface_id, &svc, cx);
        let picks = picks::take(surface_id, cx);
        let mut nav = ListNav::default();
        nav.set_style(RowStyle::Card);
        Self {
            surface_id,
            ext_id,
            ext_name,
            svc,
            nav,
            layer: Layer::default(),
            tabs: HashMap::new(),
            picks,
            notice: None,
            last_msg: None,
            last_good: initial,
        }
    }

    pub fn surface_id(&self) -> ActiveSurfaceId {
        self.surface_id
    }

    fn current_surface(&self, cx: &App) -> (Option<HuiSurface>, Option<String>, bool) {
        let read = self.svc.read(cx);
        match read.surface(self.surface_id) {
            Some(s) => (s.surface.clone().or_else(|| self.last_good.clone()), s.error.clone(), s.busy),
            None => (self.last_good.clone(), None, false),
        }
    }

    /// The surface as rows, with the pictures and titles the store knows.
    fn flat(&self, surface: &HuiSurface, error: Option<&str>, cx: &mut App) -> Flat {
        let store = pictures(cx);
        let app: &App = cx;
        let pics = store.as_ref().map(|p| p.read(app));
        let ctx = Ctx { ext_id: &self.ext_id, tabs: &self.tabs, app: Some(app), pics };
        flatten(surface, error, &self.ext_name, &ctx)
    }

    /// Sends what the user did; a click or choice carries the text fields'
    /// values, as on the desktop.
    fn dispatch(&mut self, mut msg: Json, values: &serde_json::Map<String, Json>, cx: &mut Context<Self>) {
        if msg.get("name").is_none() && !values.is_empty() {
            if let Some(obj) = msg.as_object_mut() {
                obj.insert("values".into(), Json::Object(values.clone()));
            }
        }
        self.notice = None;
        self.last_msg = Some(msg.clone());
        let id = self.surface_id;
        self.svc.update(cx, |s, cx| {
            let _ = s.send_surface_msg(id, msg, cx);
        });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        let id = self.surface_id;
        self.svc.update(cx, |s, cx| s.close_surface(id, cx));
        cx.emit(DialogEvent::Close);
    }

    /// Opens the keyboard on `initial`; `done` gets the typed text.
    fn ask_text(
        &mut self,
        title: &str,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl Fn(&mut Self, String, &mut Context<Self>) + 'static,
    ) {
        open_osk(&mut self.layer, title, initial, window, cx, move |this, text, _, cx| done(this, text, cx));
    }

    /// The folder or file browser for `pick_id`; what is picked is granted
    /// to the extension and its handle goes back as `on_result` says.
    fn ask_path(
        &mut self,
        pick_id: String,
        directory: bool,
        filters: Vec<String>,
        on_result: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = if directory {
            super::browser::PickKind::Folder
        } else {
            super::browser::PickKind::File(filters.iter().map(|f| f.trim_start_matches('.').to_ascii_lowercase()).collect())
        };
        let title = if directory { tr!("Select folder") } else { tr!("Select file") };
        super::layers::open_browser(&mut self.layer, title, kind, None::<&Path>, window, cx, move |this, path, _, cx| {
            this.grant_pick(pick_id.clone(), on_result.clone(), path, cx);
        });
    }

    fn grant_pick(&mut self, pick_id: String, on_result: String, path: std::path::PathBuf, cx: &mut Context<Self>) {
        let display = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned());
        let ext_id = self.ext_id.clone();
        let task = self.svc.update(cx, |s, cx| s.grant_folder_or_file(&ext_id, &pick_id, path, None, None, cx));
        cx.spawn(async move |this, cx| {
            let msg = match task.await {
                Ok(handle) => json!({ "action": on_result, "pickId": pick_id, "handleId": handle.0, "display": display }),
                Err(err) => json!({ "action": on_result, "pickId": pick_id, "error": err }),
            };
            this.update(cx, |this, cx| this.dispatch(msg, &serde_json::Map::new(), cx)).ok();
        })
        .detach();
    }

    /// A button that asks first: a sheet with the question.
    fn ask_confirm(&mut self, label: String, prompt: String, msg: Json, window: &mut Window, cx: &mut Context<Self>) {
        let rows = vec![Row::action("yes", label).danger().icon(Icon::Check), Row::action("no", tr!("Cancel")).icon(Icon::Close)];
        open_sheet(&mut self.layer, tr!("Are you sure?"), Some(prompt), rows, window, cx, move |this, id, _, cx| {
            if id == "yes" {
                this.dispatch(msg.clone(), &serde_json::Map::new(), cx);
            }
        });
    }

    fn set_tab(&mut self, node: &str, ids: &[String], index: usize, values: &serde_json::Map<String, Json>, cx: &mut Context<Self>) {
        let Some(tab) = ids.get(index) else { return };
        self.tabs.insert(node.to_owned(), index);
        self.dispatch(json!({ "action": "tab", "tab": tab }), values, cx);
    }

    /// LB / RB: another tab of the `Tabs` the focus is in (the first one
    /// when it is in none).
    fn shift_tab(&mut self, flat: &Flat, forward: bool, cx: &mut Context<Self>) -> bool {
        let at = |id: &str| flat.rows.iter().position(|r| r.id.as_ref() == id).unwrap_or(0);
        let Some(id) = flat.tab_rows.iter().rev().find(|id| at(id) <= self.nav.focus).or(flat.tab_rows.first()) else { return false };
        let Some(RowBinding::Tab { node, ids }) = flat.bindings.get(id) else { return false };
        let current = self.tabs.get(node).copied().or_else(|| {
            flat.rows.iter().find_map(|r| match &r.value {
                Value::Choice { index, .. } if r.id.as_ref() == id.as_str() => Some(*index),
                _ => None,
            })
        });
        let len = ids.len();
        let from = current.unwrap_or(0);
        let next = if forward { (from + 1) % len } else { (from + len - 1) % len };
        let (node, ids) = (node.clone(), ids.clone());
        self.set_tab(&node, &ids, next, &flat.values, cx);
        true
    }

    fn activate(&mut self, flat: &Flat, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match flat.bindings.get(id).cloned() {
            Some(RowBinding::Retry) => {
                let msg = self.last_msg.clone().unwrap_or_else(|| json!({ "action": "retry" }));
                self.dispatch(msg, &flat.values, cx);
            }
            Some(RowBinding::Action(msg)) => self.dispatch(msg, &flat.values, cx),
            Some(RowBinding::Button { label, action, confirm }) => {
                let msg = json!({ "action": action });
                match confirm {
                    Some(prompt) => self.ask_confirm(label, prompt, msg, window, cx),
                    None => self.dispatch(msg, &flat.values, cx),
                }
            }
            Some(RowBinding::Text { action, name, label, current }) => {
                self.ask_text(&label, &current, window, cx, move |this, text, cx| {
                    this.dispatch(json!({ "action": action, "name": name, "value": text }), &serde_json::Map::new(), cx);
                });
            }
            Some(RowBinding::NumberText { action, name, label, spec }) => {
                let current = flat.rows.iter().find(|r| r.id.as_ref() == id).map(|r| match &r.value {
                    Value::Text(t) => t.to_string(),
                    _ => String::new(),
                });
                self.ask_text(&label, &current.unwrap_or_default(), window, cx, move |this, text, cx| match spec.parse(&text) {
                    Some(v) => {
                        this.dispatch(json!({ "action": action, "name": name, "value": spec.to_json(v) }), &serde_json::Map::new(), cx)
                    }
                    None => {
                        this.notice = Some(tr!("Enter a valid number.").to_owned());
                        cx.notify();
                    }
                });
            }
            Some(RowBinding::Pick { pick_id, directory, filters, on_pick }) => {
                picks::request_pick(self.surface_id, self.ext_id.clone(), pick_id, directory, filters, on_pick, self.svc.clone(), cx);
            }
            Some(RowBinding::Link(url)) => open_external(&url),
            _ => {}
        }
    }

    fn changed(&mut self, flat: &Flat, id: &str, value: Value, cx: &mut Context<Self>) {
        let none = serde_json::Map::new();
        match (flat.bindings.get(id).cloned(), value) {
            (Some(RowBinding::Toggle { action, name }), Value::Toggle(on)) => {
                self.dispatch(json!({ "action": action, "name": name, "value": on }), &none, cx);
            }
            (Some(RowBinding::Choice { action, name, values }), Value::Choice { index, .. }) => {
                if let Some(v) = values.get(index) {
                    self.dispatch(json!({ "action": action, "name": name, "value": v }), &none, cx);
                }
            }
            (Some(RowBinding::Number { action, name, spec }), value) => {
                if let Some(v) = spec.read(&value) {
                    self.dispatch(json!({ "action": action, "name": name, "value": spec.to_json(v) }), &none, cx);
                }
            }
            (Some(RowBinding::Tab { node, ids }), Value::Choice { index, .. }) => self.set_tab(&node, &ids, index, &flat.values, cx),
            _ => {}
        }
    }
}

impl PadTarget for ExtSurfaceView {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        let (surface, error, busy) = self.current_surface(cx);
        if pad == Pad::B {
            self.close(cx);
            return true;
        }
        let Some(surface) = surface else { return true };
        let flat = self.flat(&surface, error.as_deref(), cx);
        if matches!(pad, Pad::LB | Pad::RB) {
            let forward = pad == Pad::RB;
            // A wizard's bumpers are Back and Next; elsewhere they turn the tabs.
            let step = if forward { &flat.primary } else { &flat.secondary };
            if flat.wizard.is_some() {
                if let (Some((_, msg)), false) = (step, busy) {
                    self.dispatch(msg.clone(), &flat.values, cx);
                }
                return true;
            }
            if self.shift_tab(&flat, forward, cx) {
                self.nav.reset();
                return true;
            }
        }
        if !busy && pad == Pad::X {
            if let Some((_, msg)) = flat.primary.clone() {
                self.dispatch(msg, &flat.values, cx);
                return true;
            }
        }
        if !busy && pad == Pad::Y {
            if let Some((_, msg)) = flat.secondary.clone() {
                self.dispatch(msg, &flat.values, cx);
                return true;
            }
        }
        match self.nav.on_pad(pad, &flat.rows) {
            Outcome::Activate(id) if !busy => self.activate(&flat, &id, window, cx),
            Outcome::Changed(id, val) if !busy => self.changed(&flat, &id, val, cx),
            Outcome::Moved | Outcome::Edge(_) | Outcome::Ignored | Outcome::Activate(_) | Outcome::Changed(_, _) => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        if let Some(h) = self.layer.hints(cx) {
            return h;
        }
        let (surface, error, _) = self.current_surface(cx);
        let mut h = vec![hint(Btn::A, tr!("Select"))];
        if let Some(surface) = surface {
            // Hints read the rows only for their labels: no picture is asked for.
            let ctx = Ctx { ext_id: &self.ext_id, tabs: &self.tabs, app: Some(cx), pics: None };
            let flat = flatten(&surface, error.as_deref(), &self.ext_name, &ctx);
            if flat.wizard.is_some() || !flat.tab_rows.is_empty() {
                h.push(hint(Btn::Bumpers, if flat.wizard.is_some() { tr!("Step") } else { tr!("Tab") }));
            }
            if let Some((lbl, _)) = flat.primary {
                h.push(hint(Btn::X, lbl));
            }
            if let Some((lbl, _)) = flat.secondary {
                h.push(hint(Btn::Y, lbl));
            }
        }
        h.push(hint(Btn::B, tr!("Back")));
        h
    }
}

/// The step names of a wizard as pills, the current one lit.
fn stepper(steps: &flatten::Steps) -> Div {
    div().flex().flex_wrap().gap(u(8.)).children(steps.titles.iter().enumerate().map(|(i, title)| {
        let on = i == steps.current;
        div()
            .px(u(14.))
            .py(u(6.))
            .rounded_full()
            .bg(if on { theme::console_focus().into() } else { kit::ink(0.08) })
            .text_size(u(14.))
            .font_weight(if on { theme::W_BOLD } else { theme::W_500 })
            .text_color(if on { theme::console_on_focus() } else { theme::text_muted() })
            .child(format!("{}. {title}", i + 1))
    }))
}

impl Render for ExtSurfaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.layer.is_open() && !self.picks.is_empty() {
            let ask = self.picks.remove(0);
            self.ask_path(ask.pick_id, ask.directory, ask.filters, ask.on_result, window, cx);
        }
        let (surface, error, busy) = self.current_surface(cx);
        let flat = surface.as_ref().map(|s| self.flat(s, error.as_deref(), cx));
        let full = matches!(surface, Some(HuiSurface::Page { .. }));
        let (title, rows, steps) = match flat {
            Some(f) => (f.title, f.rows, f.steps),
            None => (self.ext_name.clone(), Vec::new(), None),
        };
        let list = self.nav.render("console-ext-surface", &rows, !self.layer.is_open());
        div()
            .absolute()
            .inset_0()
            .child(kit::scrim())
            .child(
                div().absolute().inset_0().flex().items_center().justify_center().child(kit::panel_in(
                    "console-ext-panel",
                    div()
                        .w(u(if full { 1180. } else { 820. }))
                        .max_h(u(if full { 740. } else { 720. }))
                        .flex()
                        .flex_col()
                        .gap(u(14.))
                        .p(u(28.))
                        .rounded(u(24.))
                        .bg(theme::console_sidebar())
                        .border_1()
                        .border_color(kit::ink(0.1))
                        .shadow(kit::shadow(0.5, 18., 48.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(u(13.))
                                        .font_weight(theme::W_500)
                                        .text_color(theme::accent())
                                        .child(tr!("Extension \u{b7} {name}", name = self.ext_name.clone())),
                                )
                                .when(busy, |d| {
                                    d.child(div().text_size(u(13.)).text_color(theme::text_muted()).child(tr!("Working\u{2026}")))
                                }),
                        )
                        .child(kit::title(title, 28.))
                        .children(steps.as_ref().map(stepper))
                        .children(self.notice.clone().map(|n| div().text_size(u(14.)).text_color(theme::danger_text()).child(n)))
                        .child(list.flex_1().min_h_0()),
                )),
            )
            .children(self.layer.view())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use heronite_ext::hui::{ButtonVariant, HuiNode, HuiSurface, TabItem, WizardStep};
    use serde_json::json;

    use super::flatten::{flatten, step_valid, Ctx, RowBinding};
    use crate::console::list::Value;

    fn page(body: Vec<HuiNode>) -> HuiSurface {
        HuiSurface::Page { title: "T".into(), body }
    }

    fn button(confirm: Option<&str>) -> HuiNode {
        HuiNode::Button {
            id: "b".into(),
            label: "Delete".into(),
            variant: ButtonVariant::Danger,
            icon: None,
            disabled: false,
            action: "del".into(),
            confirm: confirm.map(Into::into),
        }
    }

    #[test]
    fn controls_map_to_rows_with_their_bindings() {
        let body = vec![
            HuiNode::Switch {
                id: "sw".into(),
                name: "autoSync".into(),
                label: "Auto".into(),
                checked: true,
                on_change: Some("toggle".into()),
                disabled: false,
            },
            HuiNode::Number {
                id: "num".into(),
                name: "limit".into(),
                label: Some("Limit".into()),
                value: 10.0,
                min: Some(1.0),
                max: Some(20.0),
                step: Some(2.0),
                on_change: Some("set_limit".into()),
                disabled: false,
            },
            HuiNode::Unsupported { id: "unk".into(), raw_type: "futureWidget".into() },
            button(Some("Sure?")),
        ];
        {
            let tabs = HashMap::new();
            let ctx = Ctx { ext_id: "x", tabs: &tabs, app: None, pics: None };
            let flat = flatten(&page(body), None, "Ext", &ctx);
            assert_eq!(flat.rows.len(), 4);
            assert!(
                matches!(flat.bindings.get("sw"), Some(RowBinding::Toggle { action, name }) if action == "toggle" && name == "autoSync")
            );
            assert!(matches!(flat.bindings.get("num"), Some(RowBinding::Number { action, .. }) if action == "set_limit"));
            assert!(matches!(flat.bindings.get("b"), Some(RowBinding::Button { confirm: Some(c), .. }) if c == "Sure?"));
            assert!(!flat.bindings.contains_key("unk"));
        }
    }

    #[test]
    fn each_tabs_node_keeps_its_own_tab() {
        let tabs_node = |id: &str| HuiNode::Tabs {
            id: id.into(),
            active: None,
            tabs: ["a", "b"]
                .map(|t| TabItem {
                    id: t.into(),
                    label: t.to_uppercase(),
                    icon: None,
                    body: vec![HuiNode::Text {
                        id: format!("{id}-{t}"),
                        text: format!("{id}{t}"),
                        tone: Default::default(),
                        size: Default::default(),
                        bold: false,
                    }],
                })
                .to_vec(),
        };
        {
            let tabs = HashMap::from([("one".to_owned(), 1)]);
            let ctx = Ctx { ext_id: "x", tabs: &tabs, app: None, pics: None };
            let flat = flatten(&page(vec![tabs_node("one"), tabs_node("two")]), None, "Ext", &ctx);
            let texts: Vec<_> = flat.rows.iter().filter(|r| matches!(r.value, Value::Info(_))).map(|r| r.label.to_string()).collect();
            assert_eq!(texts, ["oneb", "twoa"]);
            assert_eq!(flat.tab_rows, ["tab:one", "tab:two"]);
        }
    }

    #[test]
    fn a_wizard_step_waits_for_its_required_pickers() {
        let picker = |display: Option<&str>| HuiNode::FolderPicker {
            id: "p".into(),
            name: "dir".into(),
            label: None,
            pick_id: "games".into(),
            handle_id: None,
            display: display.map(Into::into),
            on_pick: None,
        };
        let step = |body| WizardStep { id: "s".into(), title: "S".into(), body, footer: Vec::new() };
        assert!(!step_valid(&step(vec![picker(None)])));
        assert!(step_valid(&step(vec![picker(Some("Games"))])));
        let surface = |body| HuiSurface::Wizard { title: "W".into(), steps: vec![step(body)], current_step: 0 };
        {
            let tabs = HashMap::new();
            let ctx = Ctx { ext_id: "x", tabs: &tabs, app: None, pics: None };
            let blocked = flatten(&surface(vec![picker(None)]), None, "Ext", &ctx);
            assert!(blocked.primary.is_none());
            let open = flatten(&surface(vec![picker(Some("Games"))]), None, "Ext", &ctx);
            assert_eq!(open.primary.map(|(_, m)| m["action"].clone()), Some(json!("wizard:finish")));
        }
    }

    #[test]
    fn chart_rows_draw_bars() {
        use heronite_ext::hui::{ChartKind, ChartSeries};
        let chart = HuiNode::Chart {
            id: "c".into(),
            kind: ChartKind::Bar,
            title: Some("Hours".into()),
            series: vec![ChartSeries { label: "h".into(), points: vec![("a".into(), 2.0), ("b".into(), 4.0)], tone: Default::default() }],
        };
        {
            let tabs = HashMap::new();
            let ctx = Ctx { ext_id: "x", tabs: &tabs, app: None, pics: None };
            let flat = flatten(&page(vec![chart]), None, "Ext", &ctx);
            let values: Vec<_> =
                flat.rows.iter().filter_map(|r| if let Value::Info(v) = &r.value { Some(v.to_string()) } else { None }).collect();
            assert_eq!(values.len(), 2);
            assert!(values[1].starts_with('\u{2588}') && values[1].ends_with(" 4"));
        }
    }
}
