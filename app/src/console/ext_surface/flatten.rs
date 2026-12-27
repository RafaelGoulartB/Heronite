use std::collections::HashMap;

use gpui_kit::SharedString;
use heronite_ext::hui::{ButtonVariant, ChartKind, ChartSeries, HuiNode, HuiSurface, SelectOption, Size};
use heronite_i18n::tr;
use serde_json::{json, Value as Json};

use super::text::{bars, markdown_rows, num_text, sparkline};
use crate::console::list::Row;
use crate::console::number::{NumSpec, Shape};
use crate::icons::Icon;
use crate::ui::hui::image::{resolve, HuiImageSource};
use crate::ui::hui::pictures::HuiPictures;
pub(super) use crate::ui::hui::step_valid;
use crate::ui::hui::{ext_icon, surface_title};

#[derive(Clone, Debug)]
pub(super) enum RowBinding {
    Retry,
    Action(Json),
    /// A button: its action, and the question to ask first (`confirm`).
    Button {
        label: String,
        action: String,
        confirm: Option<String>,
    },
    Toggle {
        action: String,
        name: String,
    },
    Choice {
        action: String,
        name: String,
        values: Vec<String>,
    },
    Number {
        action: String,
        name: String,
        spec: NumSpec,
    },
    Text {
        action: String,
        name: String,
        label: String,
        current: String,
    },
    NumberText {
        action: String,
        name: String,
        label: String,
        spec: NumSpec,
    },
    Pick {
        pick_id: String,
        directory: bool,
        filters: Vec<String>,
        on_pick: String,
    },
    Link(String),
    /// A `Tabs` node: the id of each of its tabs.
    Tab {
        node: String,
        ids: Vec<String>,
    },
}

pub(super) struct Steps {
    pub titles: Vec<String>,
    pub current: usize,
}

pub(super) struct Flat {
    pub title: String,
    pub rows: Vec<Row>,
    pub bindings: HashMap<String, RowBinding>,
    pub steps: Option<Steps>,
    /// X: the surface's main action (a wizard's Next).
    pub primary: Option<(String, Json)>,
    pub secondary: Option<(String, Json)>,
    pub wizard: Option<usize>,
    /// The ids of the `Tabs` rows, in order.
    pub tab_rows: Vec<String>,
    /// What its text fields hold (by name), sent with a click like the desktop does.
    pub values: serde_json::Map<String, Json>,
}

pub(super) struct Ctx<'a> {
    pub ext_id: &'a str,
    /// The tab each `Tabs` node shows (by node id).
    pub tabs: &'a HashMap<String, usize>,
    /// For the addresses of pictures (`None`: nothing is resolved).
    pub app: Option<&'a gpui_kit::App>,
    /// The library's game titles, once the pictures' store is started.
    pub pics: Option<&'a HuiPictures>,
}

struct Out<'a> {
    cx: &'a Ctx<'a>,
    rows: Vec<Row>,
    bindings: HashMap<String, RowBinding>,
    tab_rows: Vec<String>,
    values: serde_json::Map<String, Json>,
}

impl Out<'_> {
    fn push(&mut self, row: Row, binding: Option<RowBinding>) {
        if let Some(b) = binding {
            self.bindings.insert(row.id.to_string(), b);
        }
        self.rows.push(row);
    }

    fn info(&mut self, id: impl Into<SharedString>, label: impl Into<SharedString>, value: impl Into<SharedString>) {
        self.rows.push(Row::info(id, label, value));
    }

    /// A caption with its own id (several may be alike).
    fn caption(&mut self, id: String, text: &str) {
        let mut row = Row::header(text.to_owned());
        row.id = id.into();
        self.rows.push(row);
    }
}

pub(super) fn flatten(surface: &HuiSurface, error: Option<&str>, fallback_title: &str, cx: &Ctx) -> Flat {
    let mut out = Out { cx, rows: Vec::new(), bindings: HashMap::new(), tab_rows: Vec::new(), values: serde_json::Map::new() };
    let (mut primary, mut secondary, mut steps, mut wizard) = (None, None, None, None);

    if let Some(err) = error {
        out.push(Row::action("hui:retry", tr!("Retry")).icon(Icon::Refresh).desc(err.to_owned()).danger(), Some(RowBinding::Retry));
    }

    let empty: &[HuiNode] = &[];
    let (body, footer): (&[HuiNode], &[HuiNode]) = match surface {
        HuiSurface::Dialog { body, footer, .. } => (body, footer),
        HuiSurface::Wizard { steps: list, current_step, .. } => {
            let idx = (*current_step).min(list.len().saturating_sub(1));
            let is_last = idx + 1 >= list.len();
            let step = list.get(idx);
            let valid = step.is_none_or(step_valid);
            steps = Some(Steps { titles: list.iter().map(|s| s.title.clone()).collect(), current: idx });
            wizard = Some(idx);
            if valid {
                let step_id = step.map(|s| s.id.clone()).unwrap_or_default();
                let act = if is_last { "wizard:finish" } else { "wizard:next" };
                let label = if is_last { tr!("Finish") } else { tr!("Next") };
                primary = Some((label.to_owned(), json!({ "action": act, "step": idx, "stepId": step_id })));
            } else {
                out.info("hui:invalid", tr!("Choose what this step asks for to go on."), "");
            }
            if idx > 0 {
                secondary = Some((tr!("Back").to_owned(), json!({ "action": "wizard:back", "step": idx - 1 })));
            }
            step.map_or((empty, empty), |s| (&s.body[..], &s.footer[..]))
        }
        HuiSurface::Page { body, .. } | HuiSurface::Sheet { body, .. } => (body, empty),
        // Its title's actions are rows under it.
        HuiSurface::Widget { body, actions } => (&body[..], &actions[..]),
        // Drawn full-screen by the Collection (`HuiSurfaceView`), never as rows.
        HuiSurface::Overlay { body, .. } => (body, empty),
    };

    nodes(&mut out, body);
    if !footer.is_empty() {
        out.rows.push(Row::header(tr!("Actions")));
        for node in footer {
            if let HuiNode::Button { label, variant, disabled: false, action, confirm: None, .. } = node {
                let msg = json!({ "action": action });
                if *variant == ButtonVariant::Primary && primary.is_none() {
                    primary = Some((label.clone(), msg));
                } else if secondary.is_none() {
                    secondary = Some((label.clone(), msg));
                }
            }
            node_row(&mut out, node);
        }
    }
    if out.rows.is_empty() {
        out.info("hui:empty", tr!("No items"), "");
    }

    Flat {
        title: surface_title(surface, fallback_title).to_owned(),
        rows: out.rows,
        bindings: out.bindings,
        steps,
        primary,
        secondary,
        wizard,
        tab_rows: out.tab_rows,
        values: out.values,
    }
}

fn nodes(out: &mut Out, list: &[HuiNode]) {
    for n in list {
        node_row(out, n);
    }
}

fn pic(cx: &Ctx, src: &str) -> HuiImageSource {
    cx.app.map_or(HuiImageSource::None, |app| resolve(cx.ext_id, src, app))
}

fn gap(size: Size) -> usize {
    match size {
        Size::Sm => 1,
        Size::Md => 1,
        Size::Lg => 2,
    }
}

fn node_row(out: &mut Out, node: &HuiNode) {
    match node {
        HuiNode::Layout { children, .. } | HuiNode::Stack { children, .. } | HuiNode::Row { children, .. } => nodes(out, children),
        // Keep every control reachable with a gamepad.
        HuiNode::Disclosure { id, title, children, .. } => {
            out.caption(format!("{id}:title"), title);
            nodes(out, children);
        }
        HuiNode::Section { id, title, description, children, .. } => {
            out.caption(format!("{id}:title"), title);
            if let Some(desc) = description.as_ref().filter(|d| !d.is_empty()) {
                out.rows.extend(markdown_rows(&format!("{id}:desc"), desc));
            }
            nodes(out, children);
        }
        HuiNode::Card { id, title, children, .. } => {
            if let Some(t) = title.as_ref().filter(|t| !t.is_empty()) {
                out.caption(format!("{id}:title"), t);
            }
            nodes(out, children);
        }
        HuiNode::Tabs { id, active, tabs } => {
            if tabs.is_empty() {
                return;
            }
            let start = active.as_deref().and_then(|a| tabs.iter().position(|t| t.id == a)).unwrap_or(0);
            let at = out.cx.tabs.get(id).copied().unwrap_or(start).min(tabs.len() - 1);
            let labels: Vec<SharedString> = tabs.iter().map(|t| SharedString::from(t.label.clone())).collect();
            let row_id = format!("tab:{id}");
            if tabs.len() > 1 {
                out.push(
                    Row::choice(row_id.clone(), tr!("Section"), labels, at).icon(Icon::ViewList),
                    Some(RowBinding::Tab { node: id.clone(), ids: tabs.iter().map(|t| t.id.clone()).collect() }),
                );
                out.tab_rows.push(row_id);
            }
            nodes(out, &tabs[at].body);
        }
        HuiNode::Divider { id } => out.caption(id.clone(), " "),
        HuiNode::Spacer { id, size } => {
            for i in 0..gap(*size) {
                out.caption(format!("{id}:{i}"), " ");
            }
        }
        HuiNode::Text { id, text, .. } => out.rows.extend(markdown_rows(id, text)),
        HuiNode::Rich { id, markdown } => out.rows.extend(markdown_rows(id, markdown)),
        // A video plays only in an overlay (drawn full-screen, not as rows).
        HuiNode::Video { .. } => {}
        HuiNode::Image { id, src, alt, .. } => {
            let label = alt.clone().filter(|a| !a.is_empty()).unwrap_or_else(|| tr!("Picture").to_owned());
            match pic(out.cx, src) {
                HuiImageSource::File(path) => out.rows.push(Row::info(id.clone(), label, "").icon(Icon::Image).image(Some(path))),
                HuiImageSource::GameArt(key) | HuiImageSource::GameHero(key) => out.info(id.clone(), label, key),
                HuiImageSource::Url(_) | HuiImageSource::None => out.rows.push(Row::info(id.clone(), label, "").icon(Icon::Image)),
            }
        }
        HuiNode::Icon { id, name, .. } => out.rows.push(Row::info(id.clone(), name.replace(['-', '_'], " "), "").icon(ext_icon(name))),
        HuiNode::Badge { id, text, icon, .. } => {
            let mut r = Row::info(id.clone(), text.clone(), "");
            if let Some(name) = icon {
                r = r.icon(ext_icon(name));
            }
            out.rows.push(r);
        }
        HuiNode::Kv { id, items } => {
            for (i, kv) in items.iter().enumerate() {
                out.info(format!("{id}-kv-{i}"), kv.label.clone(), kv.value.clone());
            }
        }
        HuiNode::Stat { id, label, value, detail, .. } => {
            let mut r = Row::info(id.clone(), label.clone(), value.clone());
            if let Some(d) = detail {
                r = r.desc(d.clone());
            }
            out.rows.push(r);
        }
        HuiNode::Banner { id, title, text, icon, .. } => {
            let mut r = Row::info(id.clone(), title.clone().unwrap_or_else(|| text.clone()), "");
            if title.is_some() {
                r = r.desc(text.clone());
            }
            if let Some(name) = icon {
                r = r.icon(ext_icon(name));
            }
            out.rows.push(r);
        }
        HuiNode::Empty { id, title, detail, icon, action_label, action } => {
            let ic = icon.as_deref().map(ext_icon);
            if let (Some(lbl), Some(act)) = (action_label, action) {
                let mut r = Row::action(id.clone(), lbl.clone()).desc(detail.clone().unwrap_or_else(|| title.clone()));
                r.icon = ic;
                out.push(r, Some(RowBinding::Action(json!({ "action": act }))));
            } else {
                let mut r = Row::info(id.clone(), title.clone(), "");
                if let Some(d) = detail {
                    r = r.desc(d.clone());
                }
                r.icon = ic;
                out.rows.push(r);
            }
        }
        HuiNode::Progress { id, label, value, indeterminate } => {
            let shown = if *indeterminate {
                tr!("Working\u{2026}").to_owned()
            } else {
                let share = value.unwrap_or(0.0).clamp(0.0, 1.0);
                format!("{} {}%", bars(share, 1.0, 12), (share * 100.0).round() as u32)
            };
            out.info(id.clone(), label.clone().unwrap_or_else(|| tr!("Progress").to_owned()), shown);
        }
        HuiNode::List { id, items } => {
            for it in items {
                let rid = format!("{id}:{}", it.id);
                let mut r = match it.action {
                    Some(_) => Row::action(rid.clone(), it.title.clone()),
                    None => Row::info(rid.clone(), it.title.clone(), it.badge.clone().unwrap_or_default()),
                };
                if let Some(sub) = &it.subtitle {
                    r = r.desc(sub.clone());
                }
                if let Some(ic) = &it.icon {
                    r = r.icon(ext_icon(ic));
                }
                let binding = it.action.as_ref().map(|act| RowBinding::Action(json!({ "action": act, "id": it.id })));
                out.push(r, binding);
            }
        }
        HuiNode::Table { id, columns, rows: trows } => {
            for tr_row in trows {
                let rid = format!("{id}:{}", tr_row.id);
                let label = tr_row.cells.first().cloned().unwrap_or_else(|| tr_row.id.clone());
                // The other cells, each under the name of its column.
                let rest: Vec<String> = tr_row
                    .cells
                    .iter()
                    .enumerate()
                    .skip(1)
                    .map(|(i, c)| match columns.get(i) {
                        Some(col) if !col.label.is_empty() => format!("{}: {c}", col.label),
                        _ => c.clone(),
                    })
                    .collect();
                let joined = rest.join(" \u{b7} ");
                match &tr_row.action {
                    Some(act) => {
                        out.push(Row::action(rid, label).desc(joined), Some(RowBinding::Action(json!({ "action": act, "id": tr_row.id }))))
                    }
                    None => out.info(rid, label, joined),
                }
            }
        }
        HuiNode::GameGrid { id, game_keys, on_select } => {
            for (i, key) in game_keys.iter().enumerate() {
                let rid = format!("{id}:g:{i}");
                let title = out.cx.pics.and_then(|p| p.game_title(key)).unwrap_or_else(|| key.clone());
                match on_select {
                    Some(act) => out.push(
                        Row::action(rid, title).icon(Icon::SportsEsports),
                        Some(RowBinding::Action(json!({ "action": act, "gameKey": key }))),
                    ),
                    None => out.rows.push(Row::info(rid, title, "").icon(Icon::SportsEsports)),
                }
            }
        }
        HuiNode::ExternalGrid { id, items, on_select } => {
            for it in items {
                let rid = format!("{id}:eg:{}", it.id);
                let mut r = match on_select {
                    Some(_) => Row::action(rid.clone(), it.title.clone()),
                    None => Row::info(rid.clone(), it.title.clone(), it.badge.clone().unwrap_or_default()),
                };
                if let Some(sub) = &it.subtitle {
                    r = r.desc(sub.clone());
                }
                if let Some(HuiImageSource::File(path)) = it.image.as_deref().map(|s| pic(out.cx, s)) {
                    r = r.image(Some(path));
                }
                let binding = on_select.as_ref().map(|act| RowBinding::Action(json!({ "action": act, "id": it.id })));
                out.push(r, binding);
            }
        }
        HuiNode::Chart { id, kind, title, series } => chart(out, id, *kind, title.as_deref(), series),
        HuiNode::Diff { id, items } => {
            for (i, d) in items.iter().enumerate() {
                out.info(format!("{id}:d:{i}"), d.label.clone(), format!("{} \u{2192} {}", d.before, d.after));
            }
        }
        HuiNode::TextInput { id, name, label, value, disabled, on_change, .. } => {
            let lbl = label.clone().unwrap_or_else(|| name.clone());
            out.values.insert(name.clone(), json!(value));
            let binding = RowBinding::Text {
                action: on_change.clone().unwrap_or_else(|| name.clone()),
                name: name.clone(),
                label: lbl.clone(),
                current: value.clone(),
            };
            out.push(Row::text(id.clone(), lbl, value.clone()).enabled(!disabled), Some(binding));
        }
        HuiNode::Search { id, name, value, on_submit, on_change, .. } => {
            let lbl = tr!("Search").to_owned();
            out.values.insert(name.clone(), json!(value));
            let binding = RowBinding::Text {
                action: on_submit.clone().or_else(|| on_change.clone()).unwrap_or_else(|| name.clone()),
                name: name.clone(),
                label: lbl.clone(),
                current: value.clone(),
            };
            out.push(Row::text(id.clone(), lbl, value.clone()).icon(Icon::FaSearch), Some(binding));
        }
        HuiNode::Number { id, name, label, value, min, max, step, disabled, on_change } => {
            let spec = NumSpec::new(*min, *max, *step, *value);
            let lbl = label.clone().unwrap_or_else(|| name.clone());
            let action = on_change.clone().unwrap_or_else(|| name.clone());
            let row = spec.row(id.clone(), lbl.clone(), *value).enabled(!disabled);
            let binding = match spec.shape() {
                Shape::Typed => RowBinding::NumberText { action, name: name.clone(), label: lbl, spec },
                _ => RowBinding::Number { action, name: name.clone(), spec },
            };
            out.push(row, Some(binding));
        }
        HuiNode::Switch { id, name, label, checked, disabled, on_change }
        | HuiNode::Checkbox { id, name, label, checked, disabled, on_change } => {
            let binding = RowBinding::Toggle { action: on_change.clone().unwrap_or_else(|| name.clone()), name: name.clone() };
            out.push(Row::toggle(id.clone(), label.clone(), *checked).enabled(!disabled), Some(binding));
        }
        HuiNode::Select { id, name, label, value, options, disabled, on_change } => {
            let lbl = label.clone().unwrap_or_else(|| name.clone());
            choice(out, id, name, &lbl, value.as_deref(), options, *disabled, on_change.as_deref());
        }
        HuiNode::Segmented { id, name, label, value, options, disabled, on_change, .. } => {
            let lbl = label.clone().unwrap_or_else(|| name.clone());
            choice(out, id, name, &lbl, value.as_deref(), options, *disabled, on_change.as_deref());
        }
        HuiNode::FolderPicker { id, name, label, pick_id, display, on_pick, .. } => {
            let shown = display.clone().unwrap_or_else(|| tr!("No folder selected").to_owned());
            let row = Row::action(id.clone(), label.clone().unwrap_or_else(|| tr!("Folder").to_owned())).icon(Icon::Folder).desc(shown);
            let binding = RowBinding::Pick {
                pick_id: pick_id.clone(),
                directory: true,
                filters: Vec::new(),
                on_pick: on_pick.clone().unwrap_or_else(|| name.clone()),
            };
            out.push(row, Some(binding));
        }
        HuiNode::FilePicker { id, name, label, pick_id, display, filters, on_pick, .. } => {
            let shown = display.clone().unwrap_or_else(|| tr!("No file selected").to_owned());
            let row = Row::action(id.clone(), label.clone().unwrap_or_else(|| tr!("File").to_owned())).icon(Icon::Description).desc(shown);
            let binding = RowBinding::Pick {
                pick_id: pick_id.clone(),
                directory: false,
                filters: filters.clone(),
                on_pick: on_pick.clone().unwrap_or_else(|| name.clone()),
            };
            out.push(row, Some(binding));
        }
        HuiNode::Button { id, label, variant, icon, disabled, action, confirm } => {
            let mut r = Row::action(id.clone(), label.clone()).enabled(!disabled);
            if *variant == ButtonVariant::Danger {
                r = r.danger();
            }
            if let Some(name) = icon {
                r = r.icon(ext_icon(name));
            }
            let binding = RowBinding::Button { label: label.clone(), action: action.clone(), confirm: confirm.clone() };
            out.push(r, Some(binding));
        }
        HuiNode::Link { id, label, url, icon } => {
            let r = Row::action(id.clone(), label.clone()).icon(icon.as_deref().map(ext_icon).unwrap_or(Icon::OpenInNew));
            out.push(r, Some(RowBinding::Link(url.clone())));
        }
        HuiNode::Unsupported { id, raw_type } => {
            out.info(id.clone(), tr!("Unsupported component: {kind}", kind = raw_type), "");
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn choice(
    out: &mut Out,
    id: &str,
    name: &str,
    label: &str,
    value: Option<&str>,
    options: &[SelectOption],
    disabled: bool,
    on_change: Option<&str>,
) {
    let labels: Vec<SharedString> = options.iter().map(|o| SharedString::from(o.label.clone())).collect();
    let values: Vec<String> = options.iter().map(|o| o.value.clone()).collect();
    let idx = value.and_then(|v| values.iter().position(|x| x == v)).unwrap_or(0);
    let binding = RowBinding::Choice { action: on_change.unwrap_or(name).to_owned(), name: name.to_owned(), values };
    out.push(Row::choice(id.to_owned(), label.to_owned(), labels, idx).enabled(!disabled), Some(binding));
}

/// A chart as rows: a bar for each point (bar and donut), a sparkline for each series (line).
fn chart(out: &mut Out, id: &str, kind: ChartKind, title: Option<&str>, series: &[ChartSeries]) {
    out.caption(format!("{id}:title"), title.filter(|t| !t.is_empty()).unwrap_or(tr!("Chart")));
    let top = series.iter().flat_map(|s| s.points.iter().map(|p| p.1)).fold(0.0_f64, f64::max);
    for (si, s) in series.iter().enumerate() {
        if series.len() > 1 || kind == ChartKind::Line {
            let label = if s.label.is_empty() { tr!("Series").to_owned() } else { s.label.clone() };
            if kind == ChartKind::Line {
                let values: Vec<f64> = s.points.iter().map(|p| p.1).collect();
                let last = values.last().copied().map(num_text).unwrap_or_default();
                out.rows.push(Row::info(format!("{id}:s{si}"), label, format!("{} {last}", sparkline(&values))).icon(Icon::BarChart));
                continue;
            }
            out.caption(format!("{id}:s{si}"), &label);
        }
        let total: f64 = s.points.iter().map(|p| p.1.max(0.)).sum();
        for (pi, (name, v)) in s.points.iter().enumerate() {
            let shown = match kind {
                ChartKind::Donut if total > 0. => format!("{} {}%", bars(v.max(0.), total, 12), (v.max(0.) / total * 100.).round() as u32),
                _ => format!("{} {}", bars(v.max(0.), top, 12), num_text(*v)),
            };
            out.info(format!("{id}:s{si}:{pi}"), name.clone(), shown);
        }
    }
}

#[cfg(test)]
mod tests {
    use heronite_ext::hui::parse_hui_surface;

    use super::*;

    #[test]
    fn decorative_art_keeps_the_same_console_rows_and_actions() {
        let surface = parse_hui_surface(
            "demo",
            "playlist",
            json!({"kind":"page", "title":"Playlist","body":[
                {"type":"layout","backgroundImage":"ext-asset:sky.png","children":[
                    {"type":"card","title":"Solar Trail","backgroundImage":"game-hero:one","children":[
                        {"type":"button","id":"play","label":"Play","action":"play"}
                    ]}
                ]}
            ]}),
        )
        .unwrap();
        let tabs = HashMap::new();
        let flat = flatten(&surface, None, "Demo", &Ctx { ext_id: "demo", tabs: &tabs, app: None, pics: None });
        assert_eq!(flat.rows.len(), 2);
        assert!(matches!(flat.bindings.get("ext:demo:playlist:play"), Some(RowBinding::Button { .. })));
    }

    #[test]
    fn layouts_flatten_and_disclosures_keep_controls_and_picker_validation() {
        let surface = parse_hui_surface(
            "demo",
            "setup",
            json!({
                "kind":"wizard","title":"Import","steps":[{"id":"pick","title":"Source","body":[
                    {"type":"layout","children":[
                        {"type":"disclosure","title":"Location","children":[
                            {"type":"folderPicker","id":"pick","name":"path","pickId":"source"},
                            {"type":"button","id":"help","label":"Learn more","action":"help"}
                        ]}
                    ]}
                ]}]
            }),
        )
        .unwrap();
        let tabs = HashMap::new();
        let flat = flatten(&surface, None, "Demo", &Ctx { ext_id: "demo", tabs: &tabs, app: None, pics: None });
        assert!(flat.primary.is_none());
        assert!(matches!(flat.bindings.get("ext:demo:setup:pick"), Some(RowBinding::Pick { .. })));
        assert!(matches!(flat.bindings.get("ext:demo:setup:help"), Some(RowBinding::Button { .. })));
    }
}
