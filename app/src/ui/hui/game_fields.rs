//! Native game rows read the same snapshot as badges and the enabled,
//! localised manifests used by the rest of the interface.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::hui::Tone;
use heronite_ext::manifest::{GameFieldFormat, GameFieldTarget, GameFieldTone, Manifest};
use heronite_ext::ExtSnapshot;
use heronite_i18n::tr;
use serde_json::Value;

use super::{badge_tone, contribution_slot, ext_icon, slots, tone_colors, Contribution, CACHE};
use crate::services::extensions::ExtensionsService;
use crate::{theme, ui};

/// The identity of the rendered button, including the game it was drawn for.
#[derive(Clone, PartialEq, Eq)]
pub struct GameFieldAction {
    pub ext_id: String,
    pub command: String,
    pub target: GameFieldTarget,
    game: String,
    field: String,
    label: SharedString,
}

pub type OnGameField = Rc<dyn Fn(&GameFieldAction, &mut Window, &mut App)>;

impl GameFieldAction {
    pub fn args(&self) -> Value {
        serde_json::json!({ "gameKey": self.game })
    }

    /// A press can outlive the row, its declaration or its permission to see
    /// this game. Use the live service here, even before the next UI refresh.
    pub fn is_current(&self, displayed: Option<&str>, service: &ExtensionsService) -> bool {
        let Some(installed) = service.installed_ext(&self.ext_id) else { return false };
        let Some(manager) = service.manager() else { return false };
        let fields = GameFields(super::ui_manifests(std::slice::from_ref(installed)));
        fields.can_invoke(&service.snapshot(), self, displayed, slots::is_hidden) && manager.broker().sees_game(&self.ext_id, &self.game)
    }
}

/// All presentation comes from one snapshot. No script runs to draw or hover.
#[derive(Clone)]
pub struct GameFieldRow {
    pub label: SharedString,
    pub text: SharedString,
    id: SharedString,
    icon: Option<SharedString>,
    tone: Option<Tone>,
    tooltip: Option<SharedString>,
    action: Option<GameFieldAction>,
}

#[derive(Clone, Default)]
pub(super) struct GameFields(Vec<Arc<Manifest>>);

impl GameFields {
    pub(super) fn new(manifests: &[Arc<Manifest>]) -> Self {
        let mut sources: Vec<_> = manifests.iter().filter(|m| !m.contributes.game_fields.is_empty()).cloned().collect();
        // The installed list is ordered by translated name. Keep rows in the
        // same order across languages and as publishers finish their work.
        sources.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        Self(sources)
    }

    fn rows(&self, snapshot: &ExtSnapshot, game: &str, target: GameFieldTarget, hidden: impl Fn(&str, &str) -> bool) -> Vec<GameFieldRow> {
        let mut rows = Vec::new();
        for m in &self.0 {
            for field in m.contributes.game_fields.iter().filter(|f| f.target == target) {
                let Some(value) = snapshot.get_game(game, &m.id, &field.from) else { continue };
                let (slot, id) = contribution_slot(Contribution::GameField, &m.id, &field.id);
                if hidden(slot, &id) {
                    continue;
                }
                let Some(text) = field_text(value, field.format) else { continue };
                let tone = match field.tone {
                    Some(GameFieldTone::Fixed(t)) => Some(t),
                    Some(GameFieldTone::Status) => value.get("tone").and_then(|t| serde_json::from_value(t.clone()).ok()),
                    None => None,
                };
                let context = field.tooltip_from.as_ref().and_then(|k| snapshot.get_game(game, &m.id, k)).and_then(Value::as_str);
                let tooltip = match (field.tooltip.as_deref(), context.and_then(plain_text)) {
                    (Some(title), Some(line)) => Some(format!("{title}\n{line}").into()),
                    (Some(line), None) | (None, Some(line)) => Some(line.to_owned().into()),
                    (None, None) => None,
                };
                let action = field.command.as_ref().and_then(|command| {
                    let cmd = m.contributes.commands.iter().find(|c| c.id == *command)?;
                    let (slot, id) = contribution_slot(Contribution::Command, &m.id, command);
                    (!hidden(slot, &id)).then(|| GameFieldAction {
                        ext_id: m.id.clone(),
                        command: cmd.id.clone(),
                        label: format!("{} · {}", cmd.label.trim(), m.name).into(),
                        field: field.id.clone(),
                        game: game.to_owned(),
                        target,
                    })
                });
                // GPUI remembers a pending press by element id. A different
                // game or command must never inherit that press.
                let command = action.as_ref().map_or("", |a| a.command.as_str());
                rows.push(GameFieldRow {
                    id: format!("game-field/{id}/{command}/{game}").into(),
                    label: field.label.clone().into(),
                    text,
                    icon: field.icon.clone().map(Into::into),
                    tone: tone.map(badge_tone),
                    tooltip,
                    action,
                });
            }
        }
        rows
    }

    fn can_invoke(
        &self,
        snapshot: &ExtSnapshot,
        action: &GameFieldAction,
        displayed: Option<&str>,
        hidden: impl Fn(&str, &str) -> bool,
    ) -> bool {
        displayed == Some(action.game.as_str())
            && self.rows(snapshot, &action.game, action.target, hidden).iter().any(|row| row.action.as_ref() == Some(action))
    }
}

fn plain_text(text: &str) -> Option<&str> {
    let text = text.trim();
    heronite_package::id::check_text("game field", text, 200, false).ok()?;
    Some(text)
}

fn field_text(value: &Value, format: Option<GameFieldFormat>) -> Option<SharedString> {
    let text = match value {
        Value::Number(n) if format == Some(GameFieldFormat::Grouped) => return Some(heronite_i18n::grouped_number(n).into()),
        Value::Number(n) => return Some(n.to_string().into()),
        Value::Bool(b) => return Some(if *b { tr!("Yes") } else { tr!("No") }.into()),
        Value::String(s) => s.as_str(),
        Value::Object(status) => status.get("text")?.as_str()?,
        _ => return None,
    };
    Some(plain_text(text)?.to_owned().into())
}

pub fn game_fields(game: &str, target: GameFieldTarget) -> Vec<GameFieldRow> {
    let guard = CACHE.read().unwrap_or_else(|e| e.into_inner());
    let Some(cache) = guard.as_ref() else { return Vec::new() };
    cache.game_fields.rows(&cache.snapshot, game, target, slots::is_hidden)
}

impl GameFieldRow {
    /// Quick facts truncate, Details keep their usual wrapping.
    fn value(&self, compact: bool, value: StyledText) -> Div {
        if self.icon.is_none() && self.tone.is_none() && self.action.is_none() {
            return div().min_w_0().overflow_hidden().child(value);
        }
        let color = self.tone.map_or_else(|| theme::ink_a(0.94), |t| tone_colors(t).0);
        let text =
            div().min_w_0().when(compact, |d| d.truncate()).when(self.action.is_some(), |d| d.underline()).text_color(color).child(value);
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .when_some(self.icon.as_deref(), |d, name| match name {
                "dot" => d.child(div().flex_none().size(px(7.)).rounded_full().bg(color)),
                _ => d.child(ui::icon(ext_icon(name), px(15.), color)),
            })
            .child(text)
    }

    fn tooltip_content(&self, label_clipped: bool, value_clipped: bool) -> Option<(Option<SharedString>, SharedString)> {
        let command = self.action.as_ref().map(|action| action.label.clone());
        if label_clipped || value_clipped {
            let mut body = format!("{}\n{}", self.label, self.text);
            if let Some(tip) = &self.tooltip {
                body.push('\n');
                body.push_str(tip);
            }
            return Some((command, body.into()));
        }
        match &self.tooltip {
            Some(tip) => Some((command, tip.clone())),
            None => command.map(|label| (None, label)),
        }
    }

    /// Keep the layouts of the actual text nodes, including the value after any icon.
    pub(crate) fn render(&self, compact: bool, on_field: &OnGameField, build: impl FnOnce(Div, Div) -> Div) -> AnyElement {
        let label = StyledText::new(self.label.clone());
        let value = StyledText::new(self.text.clone());
        let layouts = (label.layout().clone(), value.layout().clone());
        let row = build(div().min_w_0().truncate().child(label), self.value(compact, value));
        FieldElement { row, layouts, field: Rc::new(self.clone()), on_field: on_field.clone() }.into_any_element()
    }

    /// Decorate the native row, so its whole area is a single target.
    fn decorate(&self, row: Stateful<Div>, on_field: OnGameField) -> AnyElement {
        let row = row.when_some(self.tooltip.clone(), |d, tip| d.aria_description(tip));
        let Some(action) = self.action.clone() else {
            return row.role(Role::Group).aria_label(format!("{} · {}", self.label, self.text)).into_any_element();
        };
        let button = row
            .role(Role::Button)
            .aria_label(format!("{} · {} · {}", self.label, self.text, action.label))
            .tab_index(0)
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(theme::ink_a(0.06)))
            .focus_visible(|s| s.bg(theme::accent_tint()));
        let button = button.on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_field(&action, window, cx);
        });
        // Let GPUI focus the button before stopping the press at its parent.
        div().min_w_0().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(button).into_any_element()
    }
}

#[derive(IntoElement)]
struct FieldElement {
    row: Div,
    layouts: (TextLayout, TextLayout),
    field: Rc<GameFieldRow>,
    on_field: OnGameField,
}

impl RenderOnce for FieldElement {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (label, value) = self.layouts;
        let field = self.field;
        let tip = window.use_keyed_state(field.id.clone(), cx, |_, _| FieldTooltip {
            field: field.clone(),
            label_clipped: false,
            value_clipped: false,
        });
        let show = tip.read(cx).has_content();
        let measured = tip.clone();
        let source = field.clone();
        let row = self.row.on_children_prepainted(move |bounds, window, cx| {
            let [label_cell, value_cell] = bounds.as_slice() else { return };
            let scale = window.scale_factor();
            measured.update(cx, |tip, _| {
                tip.field = source.clone();
                tip.label_clipped = clipped(&label, &source.label, *label_cell, scale);
                tip.value_clipped = clipped(&value, &source.text, *value_cell, scale);
                // Only a row gaining or losing its hover handler needs another frame.
                if show != tip.has_content() {
                    window.request_animation_frame();
                }
            });
        });
        field.decorate(row.id(field.id.clone()).when(show, |d| d.tooltip(move |_, _| tip.clone().into())), self.on_field)
    }
}

/// GPUI keeps the same tooltip view open across resizes. Read the latest
/// layout and displayed strings when hovered, even if the snapshot changed.
struct FieldTooltip {
    field: Rc<GameFieldRow>,
    label_clipped: bool,
    value_clipped: bool,
}

impl FieldTooltip {
    fn has_content(&self) -> bool {
        self.label_clipped || self.value_clipped || self.field.tooltip.is_some() || self.field.action.is_some()
    }
}

impl Render for FieldTooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.field.tooltip_content(self.label_clipped, self.value_clipped) {
            Some((Some(title), body)) => {
                ui::titled_tip_box(title, body).max_w(window.viewport_size().width).whitespace_normal().into_any_element()
            }
            Some((None, text)) => ui::tooltip(text)(window, cx).into_any_element(),
            None => Empty.into_any_element(),
        }
    }
}

fn clipped(layout: &TextLayout, full: &str, cell: Bounds<Pixels>, scale: f32) -> bool {
    // GPUI has already applied any ellipsis. Also check for overflow hidden
    // without an ellipsis, using only the room left for the text itself.
    if layout.text() != full {
        return true;
    }
    layout.line_layout_for_index(0).is_some_and(|line| line_clipped(&line, layout.line_height(), layout.bounds(), cell, scale))
}

fn line_clipped(line: &WrappedLineLayout, line_height: Pixels, text: Bounds<Pixels>, cell: Bounds<Pixels>, scale: f32) -> bool {
    // A field is one logical line. Soft-wrapped Details values can fit even
    // when the unwrapped line is much wider than the cell.
    let mut start = Pixels::ZERO;
    let mut width = Pixels::ZERO;
    for boundary in line.wrap_boundaries() {
        let end = line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].position.x;
        width = width.max(end - start);
        start = end;
    }
    width = width.max(line.unwrapped_layout.width - start);
    // Layout edges are snapped to device pixels, including at fractional zoom.
    let needed = size(width, line.size(line_height).height).to_device_pixels(scale);
    let available = text.intersect(&cell).size.to_device_pixels(scale);
    needed.width > available.width || needed.height > available.height
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use heronite_ext::hui::Tone;
    use heronite_ext::manifest::{parse, GameFieldTarget::*, Manifest};
    use heronite_ext::{DataBatch, ExtDataStore};
    use heronite_i18n::tr;
    use serde_json::json;

    use super::{field_text, GameFieldRow, GameFields};

    fn manifest(id: &str) -> String {
        format!(
            r#"
api = 1
id = "{id}"
name = "Provider"
author = "Tests"
version = "1.0.0"
main = "main.js"

[[data]]
key = "stats.count"
type = "number"
scope = "game"

[[data]]
key = "note"
type = "string"
scope = "game"

[[contributes.game_fields]]
id = "total"
label = "Count"
target = "game.quick_facts"
from = "stats.count"

[[contributes.game_fields]]
id = "aside"
label = "Note"
target = "game.quick_facts"
from = "note"

[[contributes.game_fields]]
id = "description"
label = "About"
target = "game.details"
from = "note"
"#
        )
    }

    fn provider(id: &str) -> Arc<Manifest> {
        Arc::new(parse(&manifest(id)).unwrap())
    }

    fn pairs(rows: &[GameFieldRow]) -> Vec<(&str, &str)> {
        rows.iter().map(|row| (row.label.as_ref(), row.text.as_ref())).collect()
    }

    #[test]
    fn game_fields_follow_the_game_snapshot_and_enabled_providers() {
        let (aa, zz) = (provider("aa"), provider("zz"));
        let store = ExtDataStore::new();
        store.register_manifest(&zz);
        store.register_manifest(&aa);
        let fields = GameFields::new(&[zz.clone(), aa.clone()]);
        let facts = |key| fields.rows(&store.snapshot(), key, QuickFacts, |_, _| false);
        assert!(facts("a").is_empty());
        store.set_game("zz", "a", "stats.count", json!(7)).unwrap();
        let values = [("note".into(), json!("  hello  ")), ("stats.count".into(), json!(0))];
        store.set_many("aa", DataBatch { games: [("a".into(), values.into())].into(), ..Default::default() }).unwrap();
        assert_eq!(pairs(&facts("a")), [("Count", "0"), ("Note", "hello"), ("Count", "7")]);
        assert_eq!(pairs(&fields.rows(&store.snapshot(), "a", Details, |_, _| false)), [("About", "hello")]);
        assert!(facts("b").is_empty());
        store.set_game("aa", "a", "stats.count", json!(42)).unwrap();
        assert!(facts("b").is_empty(), "a late answer for a");
        assert_eq!(facts("a")[0].text.as_ref(), "42");
        store.set_game("aa", "a", "note", json!(null)).unwrap();
        assert!(fields.rows(&store.snapshot(), "a", Details, |_, _| false).is_empty());
        let only_zz = [("Count", "7")];
        assert_eq!(pairs(&fields.rows(&store.snapshot(), "a", QuickFacts, |_, id| id == "ext:aa.total")), only_zz);
        assert_eq!(pairs(&GameFields::new(&[zz]).rows(&store.snapshot(), "a", QuickFacts, |_, _| false)), only_zz);
        store.unregister("aa");
        assert_eq!(pairs(&facts("a")), only_zz);
        store.register_manifest(&aa);
        assert_eq!(pairs(&facts("a")), only_zz);
    }

    #[test]
    fn game_fields_of_a_disabled_broken_or_stopped_extension_are_not_offered() {
        use crate::services::extensions::InstalledExtSummary;
        use crate::ui::hui::ui_manifests;
        use heronite_ext::{ExtStatus, InstallRecord, RiskLevel};

        let m = rich("alpha");
        let store = ExtDataStore::new();
        store.register_manifest(&m);
        store.set_game("alpha", "g", "state", json!({"text":"Ready"})).unwrap();
        let mut entry = InstalledExtSummary {
            id: m.id.clone(),
            source: Some(m.clone()),
            manifest: Some(m),
            store_icon: None,
            record: Some(InstallRecord { enabled: true, ..Default::default() }),
            error: None,
            status: ExtStatus::Running,
            stats: None,
            risk_level: RiskLevel::Low,
            permissions_summary: Vec::new(),
            grants_count: 0,
            has_settings: false,
        };
        let fields = |entry: &InstalledExtSummary| GameFields::new(&ui_manifests(std::slice::from_ref(entry)));
        let snapshot = store.snapshot();
        let shown = fields(&entry).rows(&snapshot, "g", Details, |_, _| false);
        let action = shown[0].action.as_ref().unwrap();
        let blocked = |e: &InstalledExtSummary| {
            let fields = fields(e);
            assert!(fields.rows(&snapshot, "g", Details, |_, _| false).is_empty());
            assert!(!fields.can_invoke(&snapshot, action, Some("g"), |_, _| false));
        };
        entry.record.as_mut().unwrap().enabled = false;
        blocked(&entry);
        entry.record.as_mut().unwrap().enabled = true;
        entry.error = Some("broken".into());
        blocked(&entry);
        entry.error = None;
        entry.status = ExtStatus::Stopped { reason: "stopped".into() };
        blocked(&entry);
    }

    fn rich(id: &str) -> Arc<Manifest> {
        let extra = r#"
[[data]]
key = "state"
type = "status"
scope = "game"

[[contributes.commands]]
id = "inspect"
label = "Inspect"

[[contributes.game_fields]]
id = "progress"
label = "Progress"
target = "game.quick_facts"
from = "stats.count"
format = "grouped"
icon = "clock"
tone = "info"
tooltip = "Updated"
tooltip_from = "note"
command = "inspect"

[[contributes.game_fields]]
id = "health"
label = "Health"
target = "game.details"
from = "state"
icon = "dot"
tone = "status"
tooltip_from = "note"
command = "inspect"

[[contributes.game_fields]]
id = "plain"
label = "Plain"
target = "game.details"
from = "state"
"#;
        Arc::new(parse(&format!("{}{extra}", manifest(id))).unwrap())
    }

    #[test]
    fn game_fields_clipped_quick_facts_identify_each_row_and_keep_the_command() {
        let mut m = (*rich("alpha")).clone();
        m.name = "Playtime Goal".into();
        m.contributes.commands.iter_mut().find(|c| c.id == "inspect").unwrap().label = "Inspect playtime goal".into();
        let progress = m.contributes.game_fields.iter().find(|f| f.id == "progress").unwrap();
        m.contributes.game_fields = (1..=2)
            .map(|n| {
                let mut field = progress.clone();
                field.id = format!("goal{n}");
                field.label = format!("这是一个在窄栏中会被截断的游戏时长目标{n}");
                field.tooltip = None;
                field
            })
            .collect();
        let store = ExtDataStore::new();
        store.register_manifest(&m);
        store.set_game("alpha", "g", "stats.count", json!(12345)).unwrap();
        let rows = GameFields::new(&[Arc::new(m)]).rows(&store.snapshot(), "g", QuickFacts, |_, _| false);
        assert_eq!(rows.len(), 2);
        for (i, row) in rows.iter().enumerate() {
            let full = format!("这是一个在窄栏中会被截断的游戏时长目标{}\n{}", i + 1, heronite_i18n::grouped(12345));
            let command = "Inspect playtime goal · Playtime Goal";
            assert_eq!(row.tooltip_content(true, false), Some((Some(command.into()), full.into())));
            assert_eq!(row.tooltip_content(false, false), Some((None, command.into())));
        }
    }

    #[test]
    fn game_fields_value_clipping_keeps_context_and_plain_rows_need_no_command() {
        let m = rich("alpha");
        let store = ExtDataStore::new();
        store.register_manifest(&m);
        store.set_game("alpha", "g", "stats.count", json!(12345)).unwrap();
        store.set_game("alpha", "g", "note", json!("Today")).unwrap();
        store.set_game("alpha", "g", "state", json!({"text":"已完成", "tone":"success"})).unwrap();
        let fields = GameFields::new(&[m]);
        let snapshot = store.snapshot();
        let facts = fields.rows(&snapshot, "g", QuickFacts, |_, _| false);
        let progress = facts.iter().find(|r| r.label == "Progress").unwrap();
        let full = format!("Progress\n{}\nUpdated\nToday", heronite_i18n::grouped(12345));
        let command = Some("Inspect · Provider".into());
        assert_eq!(progress.tooltip_content(false, true), Some((command.clone(), full.clone().into())));
        assert_eq!(progress.tooltip_content(true, true), Some((command.clone(), full.into())));
        assert_eq!(progress.tooltip_content(false, false), Some((command, "Updated\nToday".into())));

        let details = fields.rows(&snapshot, "g", Details, |slot, _| slot == "palette.commands");
        let health = details.iter().find(|r| r.label == "Health").unwrap();
        assert_eq!(health.tooltip_content(false, true), Some((None, "Health\n已完成\nToday".into())));
        assert_eq!(health.tooltip_content(false, false), Some((None, "Today".into())));
        let plain = details.into_iter().find(|r| r.label == "Plain").unwrap();
        let mut tip = super::FieldTooltip { field: std::rc::Rc::new(plain), label_clipped: false, value_clipped: false };
        for (label_clipped, value_clipped) in [(false, false), (true, false), (false, true), (false, false)] {
            tip.label_clipped = label_clipped;
            tip.value_clipped = value_clipped;
            let expected = (label_clipped || value_clipped).then(|| (None, "Plain\n已完成".into()));
            assert_eq!(tip.has_content(), expected.is_some());
            assert_eq!(tip.field.tooltip_content(label_clipped, value_clipped), expected);
        }
    }

    #[test]
    fn game_fields_measure_the_text_after_icons_and_allow_wrapped_details() {
        use gpui_kit::{point, px, size, Bounds, FontId, GlyphId, LineLayout, ShapedGlyph, ShapedRun, WrapBoundary, WrappedLineLayout};

        let glyph = |x, index| ShapedGlyph { id: GlyphId(1), position: point(px(x), px(0.)), index, is_emoji: false };
        let mut line = WrappedLineLayout {
            unwrapped_layout: Arc::new(LineLayout {
                width: px(90.),
                len: 2,
                runs: vec![ShapedRun { font_id: FontId(0), glyphs: vec![glyph(0., 0), glyph(48., 1)] }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let bounds = |x, width, height| Bounds::new(point(px(x), px(0.)), size(px(width), px(height)));
        let text = bounds(21., 90., 18.);
        let fits = |width| !super::line_clipped(&line, px(18.), text, bounds(0., width, 18.), 1.);
        assert!(fits(111.));
        assert!(!fits(110.), "the icon and gap leave only 89px");
        assert!(fits(140.), "widening restores the full value");
        let scaled = Bounds::new(point(px(0.), px(400.)), size(px(96.), px(18.4)));
        assert!(!super::line_clipped(&line, px(18.4), scaled, scaled, 1.25), "23 physical pixels at 125% zoom");

        line.wrap_width = Some(px(48.));
        line.wrap_boundaries.push(WrapBoundary { run_ix: 0, glyph_ix: 1 });
        let wrapped = bounds(21., 48., 36.);
        assert!(!super::line_clipped(&line, px(18.), wrapped, bounds(0., 69., 36.), 1.));
        assert!(super::line_clipped(&line, px(18.), wrapped, bounds(0., 68., 36.), 1.));
        assert!(super::line_clipped(&line, px(18.), wrapped, bounds(0., 69., 18.), 1.));
    }

    #[test]
    fn game_fields_rich_rows_use_only_their_game_and_publisher() {
        let (a, b) = (rich("alpha"), rich("bravo"));
        let store = ExtDataStore::new();
        let fields = GameFields::new(&[b.clone(), a.clone()]);
        for (m, n, note) in [(&a, 0, "Today"), (&b, 12345, "Yesterday")] {
            store.register_manifest(m);
            store.set_game(&m.id, "g", "stats.count", json!(n)).unwrap();
            store.set_game(&m.id, "g", "note", json!(note)).unwrap();
            store.set_game(&m.id, "g", "state", json!({"text":"Late", "tone":"warning"})).unwrap();
        }
        store.set_game("alpha", "other", "note", json!("Elsewhere")).unwrap();
        let snapshot = store.snapshot();
        let facts = fields.rows(&snapshot, "g", QuickFacts, |_, _| false);
        assert_eq!(facts.len(), 6);
        assert_eq!(facts[2].text.as_ref(), "0");
        assert_eq!(facts[2].icon.as_deref(), Some("clock"));
        assert_eq!(facts[2].tone, Some(Tone::Accent));
        assert_eq!(facts[2].tooltip.as_deref(), Some("Updated\nToday"));
        assert_eq!(facts[5].tooltip.as_deref(), Some("Updated\nYesterday"));
        assert_eq!(facts[3].text.as_ref(), "12345", "plain declaration");
        assert_eq!(facts[5].text.as_ref(), heronite_i18n::grouped(12345));
        assert_eq!(snapshot.get_game("g", "bravo", "stats.count"), Some(&json!(12345)));
        assert_ne!(facts[2].id, facts[5].id);
        let details = fields.rows(&snapshot, "g", Details, |_, _| false);
        assert_eq!(details[1].text.as_ref(), "Late");
        assert_eq!(details[1].icon.as_deref(), Some("dot"));
        assert_eq!(details[1].tone, Some(Tone::Warning));
        assert_eq!(details[1].tooltip.as_deref(), Some("Today"));
        assert_eq!(details[2].text.as_ref(), "Late");
        assert!(details[2].tone.is_none() && details[2].action.is_none() && details[2].tooltip.is_none());
        let other = fields.rows(&snapshot, "other", QuickFacts, |_, _| false);
        assert_eq!(pairs(&other), [("Note", "Elsewhere")], "a tooltip alone cannot publish the row");
        assert_ne!(facts[1].id, other[0].id);
        for (row, publisher) in [(&facts[2], "alpha"), (&facts[5], "bravo"), (&details[1], "alpha"), (&details[4], "bravo")] {
            let action = row.action.as_ref().unwrap();
            assert_eq!(action.ext_id, publisher);
            assert_eq!(action.command, "inspect");
            assert_eq!(action.args(), json!({"gameKey":"g"}));
            assert!(fields.can_invoke(&snapshot, action, Some("g"), |_, _| false));
            assert!(!fields.can_invoke(&snapshot, action, Some("other"), |_, _| false));
            assert!(!fields.can_invoke(&snapshot, action, None, |_, _| false));
        }
    }

    #[test]
    fn game_fields_recheck_switches_commands_and_data_before_dispatch() {
        let (a, b) = (rich("alpha"), rich("bravo"));
        let store = ExtDataStore::new();
        let fields = GameFields::new(&[a.clone(), b.clone()]);
        for m in [&a, &b] {
            store.register_manifest(m);
            store.set_game(&m.id, "g", "stats.count", json!(0)).unwrap();
        }
        let snapshot = store.snapshot();
        let command_off = |slot: &str, id: &str| slot == "palette.commands" && id == "ext:alpha.inspect";
        let row_off = |slot: &str, id: &str| slot == "game.fields" && id == "ext:alpha.progress";
        let shown = fields.rows(&snapshot, "g", QuickFacts, |_, _| false);
        let action = shown[1].action.as_ref().unwrap();
        let disabled = fields.rows(&snapshot, "g", QuickFacts, command_off);
        assert!(disabled[1].action.is_none() && disabled[3].action.is_some());
        assert_eq!(disabled[1].tooltip.as_deref(), Some("Updated"));
        assert_ne!(shown[1].id, disabled[1].id, "a read-only row cannot inherit a pending click");
        assert_eq!(fields.rows(&snapshot, "g", QuickFacts, row_off).len(), 3);
        assert!(!fields.can_invoke(&snapshot, action, Some("g"), command_off));
        assert!(!fields.can_invoke(&snapshot, action, Some("g"), row_off));
        let permits = |fields: &GameFields| fields.can_invoke(&store.snapshot(), action, Some("g"), |_, _| false);
        assert!(!permits(&GameFields::new(&[b])), "disabled provider");
        let mut changed = (*a).clone();
        changed.contributes.game_fields[3].command = None;
        assert!(!permits(&GameFields::new(&[Arc::new(changed)])), "manifest changed");
        let mut changed = (*a).clone();
        changed.contributes.commands.clear();
        assert!(!permits(&GameFields::new(&[Arc::new(changed)])), "command removed");
        store.set_game("alpha", "next", "stats.count", json!(0)).unwrap();
        let next = fields.rows(&store.snapshot(), "next", QuickFacts, |_, _| false);
        assert_ne!(shown[1].id, next[1].id);
        assert_eq!(next[1].action.as_ref().unwrap().args(), json!({"gameKey":"next"}));
        assert!(!fields.can_invoke(&store.snapshot(), action, Some("next"), |_, _| false));
        store.set_game("alpha", "g", "stats.count", json!(null)).unwrap();
        assert!(!permits(&fields), "value cleared");
    }

    #[test]
    fn game_fields_status_changes_only_the_opted_in_row() {
        let m = rich("alpha");
        let store = ExtDataStore::new();
        store.register_manifest(&m);
        let fields = GameFields::new(&[m]);
        for (tone, expected) in [
            (None, None),
            (Some("neutral"), None),
            (Some("info"), Some(Tone::Accent)),
            (Some("success"), Some(Tone::Success)),
            (Some("warning"), Some(Tone::Warning)),
            (Some("danger"), Some(Tone::Danger)),
            (Some("muted"), Some(Tone::Muted)),
        ] {
            let value = json!({"tone":tone,"text":"Local"});
            store.set_game("alpha", "g", "state", value.clone()).unwrap();
            let snapshot = store.snapshot();
            let rows = fields.rows(&snapshot, "g", Details, |_, _| false);
            assert_eq!(pairs(&rows), [("Health", "Local"), ("Plain", "Local")]);
            assert_eq!((rows[0].tone, rows[1].tone), (expected, None));
            assert_eq!(snapshot.get_game("g", "alpha", "state"), Some(&value));
        }
        assert!(store.set_game("alpha", "g", "state", json!({"tone":"#f00","text":"Local"})).is_err());
        store.set_game("alpha", "g", "state", json!({"text":" "})).unwrap();
        assert!(fields.rows(&store.snapshot(), "g", Details, |_, _| false).is_empty());
    }

    #[test]
    fn game_fields_ignore_bad_context_and_retain_safe_static_text() {
        let m = rich("alpha");
        let store = ExtDataStore::new();
        store.register_manifest(&m);
        let fields = GameFields::new(&[m]);
        store.set_game("alpha", "g", "stats.count", json!(u64::MAX)).unwrap();
        store.set_game("alpha", "g", "state", json!({"text":"OK", "tone":"neutral"})).unwrap();
        for note in [json!(null), json!(" "), json!("two\nlines"), json!("\u{202e}spoof"), json!("x".repeat(201))] {
            store.set_game("alpha", "g", "note", note).unwrap();
            let snapshot = store.snapshot();
            let facts = fields.rows(&snapshot, "g", QuickFacts, |_, _| false);
            assert_eq!(facts[1].tooltip.as_deref(), Some("Updated"));
            assert_eq!(facts[1].text.as_ref(), "18,446,744,073,709,551,615");
            let details = fields.rows(&snapshot, "g", Details, |_, _| false);
            assert!(details[0].tooltip.is_none());
            assert_eq!(details[0].text.as_ref(), "OK");
        }
        let line = "時".repeat(200);
        store.set_game("alpha", "g", "note", json!(format!("  {line}  "))).unwrap();
        let rows = fields.rows(&store.snapshot(), "g", Details, |_, _| false);
        assert_eq!(rows[1].tooltip.as_deref(), Some(line.as_str()));
    }

    #[test]
    fn game_fields_omit_empty_or_unsafe_text() {
        let m = provider("aa");
        let store = ExtDataStore::new();
        store.register_manifest(&m);
        let fields = GameFields::new(&[m]);
        for note in ["", "  ", "two\nlines", "\u{202e}text", &"x".repeat(201)] {
            store.set_game("aa", "a", "note", json!(note)).unwrap();
            assert!(fields.rows(&store.snapshot(), "a", Details, |_, _| false).is_empty(), "{note:?}");
        }
    }

    #[test]
    fn game_fields_display_both_boolean_values_and_only_the_text_of_a_status() {
        assert_eq!(field_text(&json!(true), None).as_deref(), Some(tr!("Yes")));
        assert_eq!(field_text(&json!(false), None).as_deref(), Some(tr!("No")));
        assert_eq!(field_text(&json!({"tone": "success", "text": "Ready"}), None).as_deref(), Some("Ready"));
        assert!(field_text(&json!({"text": " "}), None).is_none());
    }
}
