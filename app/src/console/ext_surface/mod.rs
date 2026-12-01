//! Console-mode HUI surface renderer ([`ExtSurfaceView`]) and extension
//! shelf / menu helpers.
//!
//! Maps any validated `heronite_ext::hui::HuiSurface` (`Dialog`, `Wizard`,
//! `Page`, `Sheet`, `Widget`) and its `HuiNode` tree onto Console's native
//! `list::Row` / `Value` / `ListNav` + `Osk` controls, giving automatic
//! gamepad parity (`A` confirm/edit, `B` back/close, `X`/`Y` footer actions,
//! `LB`/`RB` tabs & wizard steps, `◀ ▶` toggles/selects/numbers) for every
//! extension surface.

use std::collections::HashMap;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::parse_ext_ref;
use heronite_ext::hui::{ButtonVariant, HuiNode, HuiSurface};
use heronite_i18n::tr;
use serde_json::{json, Value as Json};

use super::kit::{self, u};
use super::list::{ListNav, Outcome, Row, RowStyle, Value};
use super::osk::{Osk, OskEvent};
use super::{hint, Btn, Hint, Layer, Pad, PadTarget};
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::services::extensions::{self, ActiveSurfaceId, ExtensionsEvent, ExtensionsService};
use crate::theme;
use crate::ui::hui::effects::{drain_pending_effects, trigger_path_pick};
use crate::ui::hui::{cached_manifests, cached_snapshot, eval_ext_when, ext_display_name, ext_icon, surface_title, ExtWhenGame};
use crate::ui::open_external;

/// Metadata about what activating or editing a flattened console row does.
#[derive(Clone, Debug)]
enum RowBinding {
    Retry,
    Action(Json),
    Toggle { action: String, name: String },
    Choice { action: String, name: String, values: Vec<String> },
    Number { action: String, name: String },
    Text { action: String, name: String, label: String, current: String },
    Pick { pick_id: String, directory: bool, on_pick: String },
    Link(String),
}

struct Flattened {
    tabs: Vec<(String, String)>,
    active_tab: usize,
    rows: Vec<Row>,
    bindings: HashMap<String, RowBinding>,
    primary_action: Option<(String, Json)>,
    secondary_action: Option<(String, Json)>,
}

/// Console-mode gamepad view for an active extension HUI surface.
pub struct ExtSurfaceView {
    surface_id: ActiveSurfaceId,
    ext_id: String,
    ext_name: String,
    svc: Entity<ExtensionsService>,
    nav: ListNav,
    layer: Layer,
    active_tab: usize,
    last_msg: Option<Json>,
    last_good: Option<HuiSurface>,
}

impl EventEmitter<DialogEvent> for ExtSurfaceView {}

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
                cx.notify();
            }
            _ => {}
        })
        .detach();
        drain_pending_effects(surface_id, &svc, cx);
        let mut nav = ListNav::default();
        nav.set_style(RowStyle::Card);
        Self { surface_id, ext_id, ext_name, svc, nav, layer: Layer::default(), active_tab: 0, last_msg: None, last_good: initial }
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

    fn dispatch(&mut self, msg: Json, cx: &mut Context<Self>) {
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

    fn open_osk(&mut self, title: String, initial: String, action: String, name: String, cx: &mut Context<Self>) {
        let osk = cx.new(|_| Osk::new(title, &initial));
        let sub = cx.subscribe(&osk, move |this, _, ev: &OskEvent, cx| {
            this.layer.close();
            if let OskEvent::Done(text) = ev {
                this.dispatch(json!({ "action": action, "name": name, "value": text }), cx);
            }
            cx.notify();
        });
        self.layer.open(&osk, sub);
        cx.notify();
    }

    fn flatten(&self, surface: &HuiSurface, error: Option<&str>) -> Flattened {
        let mut tabs = Vec::new();
        let mut rows = Vec::new();
        let mut bindings = HashMap::new();
        let mut primary_action = None;
        let mut secondary_action = None;

        if let Some(err) = error {
            rows.push(Row::action("hui:retry", tr!("Retry")).icon(Icon::Refresh).desc(err.to_owned()).danger());
            bindings.insert("hui:retry".into(), RowBinding::Retry);
        }

        let (body, footer): (&[HuiNode], &[HuiNode]) = match surface {
            HuiSurface::Dialog { body, footer, .. } => (body, footer),
            HuiSurface::Wizard { steps, current_step, .. } => {
                for s in steps {
                    tabs.push((s.id.clone(), s.title.clone()));
                }
                let idx = (*current_step).min(steps.len().saturating_sub(1));
                let is_last = idx + 1 >= steps.len();
                let step_id = steps.get(idx).map(|s| s.id.clone()).unwrap_or_default();
                primary_action = Some((
                    if is_last { tr!("Finish").to_owned() } else { tr!("Next").to_owned() },
                    json!({ "action": if is_last { "wizard:finish" } else { "wizard:next" }, "step": idx, "stepId": step_id }),
                ));
                if idx > 0 {
                    secondary_action = Some((tr!("Back").to_owned(), json!({ "action": "wizard:back", "step": idx - 1 })));
                }
                match steps.get(idx) {
                    Some(s) => (&s.body, &s.footer),
                    None => (&[], &[]),
                }
            }
            HuiSurface::Page { body, .. } | HuiSurface::Sheet { body, .. } | HuiSurface::Widget { body } => (body, &[]),
        };

        let active_tab = if !tabs.is_empty() {
            match surface {
                HuiSurface::Wizard { current_step, .. } => (*current_step).min(tabs.len().saturating_sub(1)),
                _ => self.active_tab.min(tabs.len().saturating_sub(1)),
            }
        } else {
            self.active_tab
        };

        flatten_nodes(body, active_tab, &mut tabs, &mut rows, &mut bindings);

        if !footer.is_empty() {
            rows.push(Row::header(tr!("Actions")));
            for node in footer {
                if let HuiNode::Button { label, variant, disabled, action, .. } = node {
                    if !disabled {
                        let msg = json!({ "action": action });
                        if *variant == ButtonVariant::Primary && primary_action.is_none() {
                            primary_action = Some((label.clone(), msg.clone()));
                        } else if secondary_action.is_none() {
                            secondary_action = Some((label.clone(), msg.clone()));
                        }
                    }
                }
                flatten_node(node, active_tab, &mut tabs, &mut rows, &mut bindings);
            }
        }

        if rows.is_empty() {
            rows.push(Row::info("hui:empty", tr!("No items"), ""));
        }

        Flattened { tabs, active_tab, rows, bindings, primary_action, secondary_action }
    }
}

fn flatten_nodes(
    nodes: &[HuiNode],
    active_tab: usize,
    tabs: &mut Vec<(String, String)>,
    rows: &mut Vec<Row>,
    bindings: &mut HashMap<String, RowBinding>,
) {
    for n in nodes {
        flatten_node(n, active_tab, tabs, rows, bindings);
    }
}

fn flatten_node(
    node: &HuiNode,
    active_tab: usize,
    tabs: &mut Vec<(String, String)>,
    rows: &mut Vec<Row>,
    bindings: &mut HashMap<String, RowBinding>,
) {
    match node {
        HuiNode::Stack { children, .. } | HuiNode::Row { children, .. } => flatten_nodes(children, active_tab, tabs, rows, bindings),
        HuiNode::Section { title, description, children, .. } => {
            rows.push(Row::header(title.clone()));
            if let Some(desc) = description.as_ref().filter(|d| !d.is_empty()) {
                rows.push(Row::info(format!("desc:{title}"), desc.clone(), ""));
            }
            flatten_nodes(children, active_tab, tabs, rows, bindings);
        }
        HuiNode::Card { title, children, .. } => {
            if let Some(t) = title.as_ref().filter(|t| !t.is_empty()) {
                rows.push(Row::header(t.clone()));
            }
            flatten_nodes(children, active_tab, tabs, rows, bindings);
        }
        HuiNode::Tabs { tabs: items, .. } => {
            if tabs.is_empty() {
                for t in items {
                    tabs.push((t.id.clone(), t.label.clone()));
                }
            }
            let idx = active_tab.min(items.len().saturating_sub(1));
            if let Some(tab) = items.get(idx) {
                flatten_nodes(&tab.body, active_tab, tabs, rows, bindings);
            }
        }
        HuiNode::Text { id, text, .. } => rows.push(Row::info(id.clone(), text.clone(), "")),
        HuiNode::Rich { id, markdown } => {
            let summary = markdown.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim_start_matches('#').trim();
            rows.push(Row::info(id.clone(), summary.to_owned(), ""));
        }
        HuiNode::Badge { id, text, icon: ic, .. } => {
            let mut r = Row::info(id.clone(), text.clone(), "");
            if let Some(name) = ic {
                r = r.icon(ext_icon(name));
            }
            rows.push(r);
        }
        HuiNode::Kv { id, items } => {
            for (i, kv) in items.iter().enumerate() {
                rows.push(Row::info(format!("{id}-kv-{i}"), kv.label.clone(), kv.value.clone()));
            }
        }
        HuiNode::Stat { id, label, value, detail, .. } => {
            let mut r = Row::info(id.clone(), label.clone(), value.clone());
            if let Some(d) = detail {
                r = r.desc(d.clone());
            }
            rows.push(r);
        }
        HuiNode::Banner { id, title, text, icon: ic, .. } => {
            let mut r = Row::info(id.clone(), title.clone().unwrap_or_else(|| text.clone()), "");
            if title.is_some() {
                r = r.desc(text.clone());
            }
            if let Some(name) = ic {
                r = r.icon(ext_icon(name));
            }
            rows.push(r);
        }
        HuiNode::Empty { id, title, detail, action_label, action, .. } => {
            if let (Some(lbl), Some(act)) = (action_label, action) {
                let mut r = Row::action(id.clone(), lbl.clone());
                r = r.desc(detail.clone().unwrap_or_else(|| title.clone()));
                rows.push(r);
                bindings.insert(id.clone(), RowBinding::Action(json!({ "action": act })));
            } else {
                let mut r = Row::info(id.clone(), title.clone(), "");
                if let Some(d) = detail {
                    r = r.desc(d.clone());
                }
                rows.push(r);
            }
        }
        HuiNode::Progress { id, label, value, indeterminate } => {
            let pct = if *indeterminate {
                tr!("Working…").to_owned()
            } else {
                format!("{}%", (value.unwrap_or(0.0).clamp(0.0, 1.0) * 100.0).round() as u32)
            };
            rows.push(Row::info(id.clone(), label.clone().unwrap_or_else(|| tr!("Progress").to_owned()), pct));
        }
        HuiNode::List { id, items } => {
            for it in items {
                let rid = format!("{id}:{}", it.id);
                let mut r = if it.action.is_some() {
                    Row::action(rid.clone(), it.title.clone())
                } else {
                    Row::info(rid.clone(), it.title.clone(), it.badge.clone().unwrap_or_default())
                };
                if let Some(sub) = &it.subtitle {
                    r = r.desc(sub.clone());
                }
                if let Some(ic) = &it.icon {
                    r = r.icon(ext_icon(ic));
                }
                if let Some(act) = &it.action {
                    bindings.insert(rid, RowBinding::Action(json!({ "action": act, "id": it.id })));
                }
                rows.push(r);
            }
        }
        HuiNode::Table { id, rows: trows, .. } => {
            for tr_row in trows {
                let rid = format!("{id}:{}", tr_row.id);
                let label = tr_row.cells.first().cloned().unwrap_or_else(|| tr_row.id.clone());
                let val = tr_row.cells.get(1..).map(|rest| rest.join(" \u{b7} ")).unwrap_or_default();
                let r = if let Some(act) = &tr_row.action {
                    bindings.insert(rid.clone(), RowBinding::Action(json!({ "action": act, "id": tr_row.id })));
                    Row::action(rid, label).desc(val)
                } else {
                    Row::info(rid, label, val)
                };
                rows.push(r);
            }
        }
        HuiNode::GameGrid { id, game_keys, on_select } => {
            for (i, key) in game_keys.iter().enumerate() {
                let rid = format!("{id}:g:{i}");
                let r = if let Some(act) = on_select {
                    bindings.insert(rid.clone(), RowBinding::Action(json!({ "action": act, "gameKey": key })));
                    Row::action(rid, key.clone()).icon(Icon::SportsEsports)
                } else {
                    Row::info(rid, key.clone(), "").icon(Icon::SportsEsports)
                };
                rows.push(r);
            }
        }
        HuiNode::ExternalGrid { id, items, on_select } => {
            for it in items {
                let rid = format!("{id}:eg:{}", it.id);
                let mut r = if let Some(act) = on_select {
                    bindings.insert(rid.clone(), RowBinding::Action(json!({ "action": act, "id": it.id })));
                    Row::action(rid, it.title.clone())
                } else {
                    Row::info(rid, it.title.clone(), it.badge.clone().unwrap_or_default())
                };
                if let Some(sub) = &it.subtitle {
                    r = r.desc(sub.clone());
                }
                rows.push(r);
            }
        }
        HuiNode::Diff { id, items } => {
            for (i, d) in items.iter().enumerate() {
                rows.push(Row::info(format!("{id}:d:{i}"), d.label.clone(), format!("{} \u{2192} {}", d.before, d.after)));
            }
        }
        HuiNode::TextInput { id, name, label, value, disabled, on_change, .. } => {
            let lbl = label.clone().unwrap_or_else(|| name.clone());
            rows.push(Row::text(id.clone(), lbl.clone(), value.clone()).enabled(!disabled));
            bindings.insert(
                id.clone(),
                RowBinding::Text {
                    action: on_change.clone().unwrap_or_else(|| name.clone()),
                    name: name.clone(),
                    label: lbl,
                    current: value.clone(),
                },
            );
        }
        HuiNode::Search { id, name, value, on_submit, on_change, .. } => {
            let lbl = tr!("Search").to_owned();
            rows.push(Row::text(id.clone(), lbl.clone(), value.clone()).icon(Icon::FaSearch));
            bindings.insert(
                id.clone(),
                RowBinding::Text {
                    action: on_submit.clone().or_else(|| on_change.clone()).unwrap_or_else(|| name.clone()),
                    name: name.clone(),
                    label: lbl,
                    current: value.clone(),
                },
            );
        }
        HuiNode::Number { id, name, label, value, min, max, step, disabled, on_change } => {
            let lo = min.map(|v| v.round() as i64).unwrap_or(-100_000);
            let hi = max.map(|v| v.round() as i64).unwrap_or(100_000);
            let st = step.map(|v| v.round().max(1.0) as i64).unwrap_or(1);
            rows.push(
                Row::number(id.clone(), label.clone().unwrap_or_else(|| name.clone()), value.round() as i64, lo, hi, st, "")
                    .enabled(!disabled),
            );
            bindings
                .insert(id.clone(), RowBinding::Number { action: on_change.clone().unwrap_or_else(|| name.clone()), name: name.clone() });
        }
        HuiNode::Switch { id, name, label, checked, disabled, on_change }
        | HuiNode::Checkbox { id, name, label, checked, disabled, on_change } => {
            rows.push(Row::toggle(id.clone(), label.clone(), *checked).enabled(!disabled));
            bindings
                .insert(id.clone(), RowBinding::Toggle { action: on_change.clone().unwrap_or_else(|| name.clone()), name: name.clone() });
        }
        HuiNode::Select { id, name, label, value, options, disabled, on_change } => {
            let labels: Vec<SharedString> = options.iter().map(|o| SharedString::from(o.label.clone())).collect();
            let values: Vec<String> = options.iter().map(|o| o.value.clone()).collect();
            let idx = value.as_deref().and_then(|v| values.iter().position(|x| x == v)).unwrap_or(0);
            rows.push(Row::choice(id.clone(), label.clone().unwrap_or_else(|| name.clone()), labels, idx).enabled(!disabled));
            bindings.insert(
                id.clone(),
                RowBinding::Choice { action: on_change.clone().unwrap_or_else(|| name.clone()), name: name.clone(), values },
            );
        }
        HuiNode::Segmented { id, name, value, options, disabled, on_change } => {
            let labels: Vec<SharedString> = options.iter().map(|o| SharedString::from(o.label.clone())).collect();
            let values: Vec<String> = options.iter().map(|o| o.value.clone()).collect();
            let idx = value.as_deref().and_then(|v| values.iter().position(|x| x == v)).unwrap_or(0);
            rows.push(Row::choice(id.clone(), name.clone(), labels, idx).enabled(!disabled));
            bindings.insert(
                id.clone(),
                RowBinding::Choice { action: on_change.clone().unwrap_or_else(|| name.clone()), name: name.clone(), values },
            );
        }
        HuiNode::FolderPicker { id, name, label, pick_id, display, on_pick, .. } => {
            let shown = display.clone().unwrap_or_else(|| tr!("No folder selected").to_owned());
            rows.push(Row::action(id.clone(), label.clone().unwrap_or_else(|| tr!("Folder").to_owned())).icon(Icon::Folder).desc(shown));
            bindings.insert(
                id.clone(),
                RowBinding::Pick { pick_id: pick_id.clone(), directory: true, on_pick: on_pick.clone().unwrap_or_else(|| name.clone()) },
            );
        }
        HuiNode::FilePicker { id, name, label, pick_id, display, on_pick, .. } => {
            let shown = display.clone().unwrap_or_else(|| tr!("No file selected").to_owned());
            rows.push(Row::action(id.clone(), label.clone().unwrap_or_else(|| tr!("File").to_owned())).icon(Icon::Description).desc(shown));
            bindings.insert(
                id.clone(),
                RowBinding::Pick { pick_id: pick_id.clone(), directory: false, on_pick: on_pick.clone().unwrap_or_else(|| name.clone()) },
            );
        }
        HuiNode::Button { id, label, variant, icon: ic, disabled, action, .. } => {
            let mut r = Row::action(id.clone(), label.clone()).enabled(!disabled);
            if *variant == ButtonVariant::Danger {
                r = r.danger();
            }
            if let Some(name) = ic {
                r = r.icon(ext_icon(name));
            }
            rows.push(r);
            bindings.insert(id.clone(), RowBinding::Action(json!({ "action": action })));
        }
        HuiNode::Link { id, label, url, icon: ic } => {
            rows.push(Row::action(id.clone(), label.clone()).icon(ic.as_deref().map(ext_icon).unwrap_or(Icon::OpenInNew)));
            bindings.insert(id.clone(), RowBinding::Link(url.clone()));
        }
        HuiNode::Chart { id, title, series, .. } => {
            let summary = series.first().map(|s| format!("{}: {}", s.label, s.points.len())).unwrap_or_default();
            rows.push(Row::info(id.clone(), title.clone().unwrap_or_else(|| tr!("Chart").to_owned()), summary).icon(Icon::BarChart));
        }
        HuiNode::Unsupported { id, raw_type } => {
            rows.push(Row::info(id.clone(), tr!("Unsupported component: {kind}", kind = raw_type), ""));
        }
        HuiNode::Divider { .. } | HuiNode::Spacer { .. } | HuiNode::Image { .. } | HuiNode::Icon { .. } => {}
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
        let flat = self.flatten(&surface, error.as_deref());
        if !flat.tabs.is_empty() && matches!(pad, Pad::LB | Pad::RB) {
            let len = flat.tabs.len();
            let next = if pad == Pad::RB { (flat.active_tab + 1) % len } else { (flat.active_tab + len - 1) % len };
            self.active_tab = next;
            self.nav.reset();
            if let Some((tab_id, _)) = flat.tabs.get(next) {
                self.dispatch(json!({ "action": "tab", "tab": tab_id }), cx);
            }
            cx.notify();
            return true;
        }
        if !busy && pad == Pad::X {
            if let Some((_, msg)) = flat.primary_action {
                self.dispatch(msg, cx);
                return true;
            }
        }
        if !busy && pad == Pad::Y {
            if let Some((_, msg)) = flat.secondary_action {
                self.dispatch(msg, cx);
                return true;
            }
        }
        match self.nav.on_pad(pad, &flat.rows) {
            Outcome::Activate(id) if !busy => match flat.bindings.get(id.as_ref()).cloned() {
                Some(RowBinding::Retry) => {
                    let msg = self.last_msg.clone().unwrap_or_else(|| json!({ "action": "retry" }));
                    self.dispatch(msg, cx);
                }
                Some(RowBinding::Action(msg)) => self.dispatch(msg, cx),
                Some(RowBinding::Text { action, name, label, current }) => self.open_osk(label, current, action, name, cx),
                Some(RowBinding::Pick { pick_id, directory, on_pick }) => {
                    trigger_path_pick(self.surface_id, self.ext_id.clone(), pick_id, directory, on_pick, self.svc.clone(), cx);
                }
                Some(RowBinding::Link(url)) => open_external(&url),
                _ => {}
            },
            Outcome::Changed(id, val) if !busy => match (flat.bindings.get(id.as_ref()).cloned(), val) {
                (Some(RowBinding::Toggle { action, name }), Value::Toggle(on)) => {
                    self.dispatch(json!({ "action": action, "name": name, "value": on }), cx);
                }
                (Some(RowBinding::Choice { action, name, values }), Value::Choice { index, .. }) => {
                    if let Some(v) = values.get(index) {
                        self.dispatch(json!({ "action": action, "name": name, "value": v }), cx);
                    }
                }
                (Some(RowBinding::Number { action, name }), Value::Number { value, .. }) => {
                    self.dispatch(json!({ "action": action, "name": name, "value": value }), cx);
                }
                _ => {}
            },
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
            let flat = self.flatten(&surface, error.as_deref());
            if flat.tabs.len() > 1 {
                h.push(hint(Btn::Bumpers, tr!("Tab")));
            }
            if let Some((lbl, _)) = flat.primary_action {
                h.push(hint(Btn::X, lbl));
            }
            if let Some((lbl, _)) = flat.secondary_action {
                h.push(hint(Btn::Y, lbl));
            }
        }
        h.push(hint(Btn::B, tr!("Back")));
        h
    }
}

impl Render for ExtSurfaceView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (surface, error, busy) = self.current_surface(cx);
        let (title, flat) = match &surface {
            Some(s) => (surface_title(s, &self.ext_name).to_owned(), self.flatten(s, error.as_deref())),
            None => (
                self.ext_name.clone(),
                Flattened {
                    tabs: Vec::new(),
                    active_tab: 0,
                    rows: Vec::new(),
                    bindings: HashMap::new(),
                    primary_action: None,
                    secondary_action: None,
                },
            ),
        };
        let list = self.nav.render("console-ext-surface", &flat.rows, !self.layer.is_open());
        let tab_bar = (!flat.tabs.is_empty()).then(|| {
            div().flex().flex_wrap().gap(u(8.)).children(flat.tabs.iter().enumerate().map(|(i, (_, lbl))| {
                let on = i == flat.active_tab;
                div()
                    .px(u(14.))
                    .py(u(6.))
                    .rounded_full()
                    .bg(if on { theme::console_focus().into() } else { kit::ink(0.08) })
                    .text_size(u(14.))
                    .font_weight(if on { theme::W_BOLD } else { theme::W_500 })
                    .text_color(if on { theme::console_on_focus() } else { theme::text_muted() })
                    .child(lbl.clone())
            }))
        });
        div()
            .absolute()
            .inset_0()
            .child(kit::scrim())
            .child(
                div().absolute().inset_0().flex().items_center().justify_center().child(kit::panel_in(
                    "console-ext-panel",
                    div()
                        .w(u(820.))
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
                                        .child(tr!("Extension \u{b7} {name}", name = self.ext_name)),
                                )
                                .when(busy, |d| d.child(div().text_size(u(13.)).text_color(theme::text_muted()).child(tr!("Working…")))),
                        )
                        .child(kit::title(title, 28.))
                        .children(tab_bar)
                        .child(list.flex_1().min_h_0()),
                )),
            )
            .children(self.layer.view())
    }
}

// ---------------------------------------------------------------------------
// Console extension shelves (`ext:<id>.<shelf>`) & menu items (`ext:<id>.<item>`).

/// Resolves an extension shelf's display label for `"ext:<id>.<shelf>"`.
pub fn ext_shelf_label(kind: &str) -> Option<String> {
    let (ext_id, shelf_id) = parse_ext_ref(kind)?;
    let manifests = cached_manifests();
    manifests
        .iter()
        .find(|m| m.id == ext_id)
        .and_then(|m| m.contributes.console_shelves.iter().find(|s| s.id == shelf_id))
        .map(|s| s.label.clone())
        .or_else(|| Some(format!("{ext_id} \u{b7} {shelf_id}")))
}

/// Lists all enabled extensions' contributed console shelves as `(kind, label)`.
pub fn ext_console_shelves() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for m in cached_manifests() {
        for shelf in &m.contributes.console_shelves {
            out.push((format!("ext:{}.{}", m.id, shelf.id), shelf.label.clone()));
        }
    }
    out
}

/// Reads the published game keys for `"ext:<id>.<shelf>"` in 0 ms from `ExtSnapshot::game_lists`.
#[allow(dead_code, reason = "console shelf helper for console shell integration")]
pub fn ext_shelf_game_keys(kind: &str) -> Vec<String> {
    let Some((ext_id, shelf_id)) = parse_ext_ref(kind) else { return Vec::new() };
    cached_snapshot().get_list(ext_id, shelf_id).map(|s| s.to_vec()).unwrap_or_default()
}

/// Resolves a Console sidebar menu item `"ext:<id>.<item>"` to `(label, icon, command_or_surface)`.
pub fn ext_menu_item_label(item: &str) -> Option<String> {
    let (ext_id, item_id) = parse_ext_ref(item)?;
    let manifests = cached_manifests();
    let m = manifests.iter().find(|m| m.id == ext_id)?;
    m.contributes
        .sidebar
        .iter()
        .find(|a| a.id == item_id)
        .map(|a| a.label.clone())
        .or_else(|| m.contributes.nav_pages.iter().find(|p| p.id == item_id).map(|p| p.label.clone()))
}

/// Builds Console game-page rows for installed extensions' `contributes.game_menu`
/// items (0 ms `when` / `checked` evaluation against `ExtSnapshot`).
#[allow(dead_code, reason = "console game-action helper for console shell integration")]
pub fn ext_game_action_rows(game_key: &str, game: ExtWhenGame) -> Vec<(Row, String, String)> {
    let ext_data = crate::services::extensions::theme_data(Some(game_key));
    let mut out = Vec::new();
    for m in cached_manifests() {
        for item in &m.contributes.game_menu {
            if let Some(expr) = &item.when {
                if !eval_ext_when(expr, &m.id, ext_data.as_deref(), game) {
                    continue;
                }
            }
            if let Some(cmd) = &item.command {
                let checked = item.checked.as_deref().is_some_and(|e| eval_ext_when(e, &m.id, ext_data.as_deref(), game));
                let row_id = format!("ext:{}:{}", m.id, item.id);
                let ic = item.icon.as_deref().map(ext_icon).unwrap_or(Icon::Extension);
                let row = if item.checked.is_some() {
                    Row::toggle(row_id, item.label.clone(), checked).icon(ic)
                } else {
                    Row::action(row_id, item.label.clone()).icon(ic)
                };
                out.push((row, m.id.clone(), cmd.clone()));
            }
            for sub in &item.items {
                let Some(cmd) = &sub.command else { continue };
                if let Some(expr) = &sub.when {
                    if !eval_ext_when(expr, &m.id, ext_data.as_deref(), game) {
                        continue;
                    }
                }
                let checked = sub.checked.as_deref().is_some_and(|e| eval_ext_when(e, &m.id, ext_data.as_deref(), game));
                let row_id = format!("ext:{}:{}:{}", m.id, item.id, sub.id);
                let label = format!("{} \u{b7} {}", item.label, sub.label);
                let ic = sub.icon.as_deref().or(item.icon.as_deref()).map(ext_icon).unwrap_or(Icon::Extension);
                let row =
                    if sub.checked.is_some() { Row::toggle(row_id, label, checked).icon(ic) } else { Row::action(row_id, label).icon(ic) };
                out.push((row, m.id.clone(), cmd.clone()));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use heronite_ext::hui::HuiNode;

    use super::{ext_shelf_game_keys, flatten_nodes, parse_ext_ref, RowBinding};

    #[test]
    fn parse_ext_ref_splits_valid_and_rejects_malformed() {
        assert_eq!(parse_ext_ref("ext:backloggd-status.shelf_a"), Some(("backloggd-status", "shelf_a")));
        assert_eq!(parse_ext_ref("ext:simple.item"), Some(("simple", "item")));
        assert_eq!(parse_ext_ref("favorites"), None);
        assert_eq!(parse_ext_ref("ext:nodot"), None);
        assert_eq!(parse_ext_ref("ext:.empty"), None);
        assert_eq!(parse_ext_ref("ext:empty."), None);
        assert_eq!(parse_ext_ref("ext:a.b.c"), None);
    }

    #[test]
    fn ext_shelf_game_keys_handles_missing_shelf_gracefully() {
        assert!(ext_shelf_game_keys("ext:nonexistent.shelf").is_empty());
        assert!(ext_shelf_game_keys("not-ext").is_empty());
    }

    #[test]
    fn flatten_nodes_maps_controls_and_unsupported_without_panicking() {
        let nodes = vec![
            HuiNode::Switch {
                id: "sw".into(),
                name: "autoSync".into(),
                label: "Auto-sync".into(),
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
        ];
        let mut tabs = Vec::new();
        let mut rows = Vec::new();
        let mut bindings = HashMap::new();
        flatten_nodes(&nodes, 0, &mut tabs, &mut rows, &mut bindings);
        assert_eq!(rows.len(), 3);
        assert!(matches!(bindings.get("sw"), Some(RowBinding::Toggle { action, name }) if action == "toggle" && name == "autoSync"));
        assert!(matches!(bindings.get("num"), Some(RowBinding::Number { action, name }) if action == "set_limit" && name == "limit"));
        assert!(!bindings.contains_key("unk"));
    }
}
