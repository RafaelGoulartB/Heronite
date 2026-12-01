//! Plain extension data bridge for desktop themes (zero dependency on `heronite-ext`).
//!
//! Supplies extension state to `<when>` expressions, `$ext.<id>.<key>` colour
//! references, `{ext.<id>.<key>}` text templates, and 3-tier extension widget
//! placement into evaluated layouts.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value as Json;

use super::{LayoutNode, LayoutTarget, NodeStyle};
use crate::tokens::{parse_hex_rgba, Rgba8};

/// Extension data exposed to theme layout evaluation and rendering.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtThemeData {
    /// Installed and active extension ids.
    pub installed: BTreeSet<String>,
    /// Global extension values, keyed by `"<ext-id>.<key>"`.
    pub global: BTreeMap<String, Json>,
    /// Per-game extension values for the currently evaluated game, keyed by
    /// `"<ext-id>.<key>"`.
    pub game: BTreeMap<String, Json>,
    /// Extension-provided hex colours (`#rrggbb` or `#rrggbbaa`), keyed by
    /// `"<ext-id>.<key>"`.
    pub colors: BTreeMap<String, String>,
}

impl ExtThemeData {
    pub fn is_installed(&self, ext: &str) -> bool {
        self.installed.contains(ext)
    }

    /// Looks up `"<ext>.<key>"` in per-game data first, falling back to global data.
    pub fn get(&self, ext: &str, key: &str) -> Option<&Json> {
        let full = format!("{ext}.{key}");
        self.game.get(&full).or_else(|| self.global.get(&full))
    }

    pub fn get_global(&self, ext: &str, key: &str) -> Option<&Json> {
        self.global.get(&format!("{ext}.{key}"))
    }

    pub fn get_game(&self, ext: &str, key: &str) -> Option<&Json> {
        self.game.get(&format!("{ext}.{key}"))
    }

    /// Parses the extension-provided hex colour for `"<ext>.<key>"`.
    pub fn get_color(&self, ext: &str, key: &str) -> Option<Rgba8> {
        let raw = self.colors.get(&format!("{ext}.{key}"))?;
        parse_hex_rgba(raw.trim())
    }
}

/// Whether `s` is a valid extension identifier segment: 1..=64 ASCII bytes,
/// starting with `[a-z0-9]`, containing only `[a-z0-9_-]`.
pub fn is_valid_ext_ident(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && (s.as_bytes()[0].is_ascii_lowercase() || s.as_bytes()[0].is_ascii_digit())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Parses `"ext:<ext-id>.<name>"` into `(<ext-id>, <name>)`, validating both
/// segments strictly.
pub fn parse_ext_widget_id(id: &str) -> Option<(&str, &str)> {
    let rest = id.strip_prefix("ext:")?;
    let (ext, name) = rest.split_once('.')?;
    (is_valid_ext_ident(ext) && is_valid_ext_ident(name)).then_some((ext, name))
}

/// Whether `id` is a valid extension widget id (`"ext:<ext-id>.<name>"`).
pub fn is_valid_ext_widget_id(id: &str) -> bool {
    parse_ext_widget_id(id).is_some()
}

/// Parses `"ext.<id>.<key>"` (dotted keys allowed) into `(id, key)`.
pub(crate) fn parse_ext_path(s: &str) -> Option<(&str, &str)> {
    let rest = s.strip_prefix("ext.")?;
    let (ext, key) = rest.split_once('.')?;
    if !is_valid_ext_ident(ext) || key.is_empty() || !key.split('.').all(is_valid_ext_ident) {
        return None;
    }
    Some((ext, key))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TemplateFmt {
    Plain,
    Number,
    Hours,
    Percent,
    Date,
    Relative,
}

impl TemplateFmt {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "number" => Some(Self::Number),
            "hours" => Some(Self::Hours),
            "percent" => Some(Self::Percent),
            "date" => Some(Self::Date),
            "relative" => Some(Self::Relative),
            _ => None,
        }
    }
}

/// Resolves `{ext.<id>.<key>}` and `{ext.<id>.<key>|number|hours|percent|date|relative}`
/// placeholders into plain text. Missing values become `""`. Arbitrary
/// expressions inside braces are never evaluated.
pub fn resolve_ext_templates(template: &str, ext: Option<&ExtThemeData>) -> String {
    resolve_ext_templates_at(template, ext, Utc::now())
}

fn resolve_ext_templates_at(template: &str, ext: Option<&ExtThemeData>, now: DateTime<Utc>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let inner = &after_open[..close];
        if let Some((ext_id, key, fmt)) = parse_placeholder(inner) {
            if let Some(val) = lookup_placeholder(ext, ext_id, key) {
                out.push_str(&format_value(&val, fmt, now));
            }
        } else {
            out.push('{');
            out.push_str(inner);
            out.push('}');
        }
        rest = &after_open[close + 1..];
    }
    out.push_str(rest);
    out
}

fn parse_placeholder(inner: &str) -> Option<(&str, &str, TemplateFmt)> {
    let (path, fmt) = match inner.split_once('|') {
        Some((p, f)) => (p, TemplateFmt::parse(f)?),
        None => (inner, TemplateFmt::Plain),
    };
    let (ext_id, key) = parse_ext_path(path)?;
    Some((ext_id, key, fmt))
}

fn lookup_placeholder(ext: Option<&ExtThemeData>, ext_id: &str, key: &str) -> Option<Json> {
    let data = ext?;
    if key == "installed" {
        return Some(Json::Bool(data.is_installed(ext_id)));
    }
    data.get(ext_id, key).cloned()
}

fn as_f64(v: &Json) -> Option<f64> {
    match v {
        Json::Number(n) => n.as_f64().filter(|f| f.is_finite()),
        Json::String(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
        _ => None,
    }
}

fn format_grouped_int(abs_int: u64) -> String {
    let s = abs_int.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        let rem = s.len() - i;
        if i > 0 && rem.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn format_trimmed_decimal(n: f64, decimals: usize) -> String {
    let formatted = format!("{n:.decimals$}");
    if formatted.contains('.') {
        formatted.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        formatted
    }
}

fn format_number(n: f64) -> String {
    let neg = n.is_sign_negative() && n != 0.0;
    let abs = n.abs();
    let rounded = (abs * 100.0).round() / 100.0;
    let int_part = rounded.trunc() as u64;
    let frac = rounded - rounded.trunc();
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    out.push_str(&format_grouped_int(int_part));
    if frac > 1e-9 {
        let dec = format_trimmed_decimal(frac, 2);
        if let Some(after_dot) = dec.strip_prefix("0.") {
            out.push('.');
            out.push_str(after_dot);
        }
    }
    out
}

fn parse_timestamp(v: &Json) -> Option<DateTime<Utc>> {
    match v {
        Json::Number(n) => {
            let secs = n.as_i64()?;
            DateTime::from_timestamp(secs, 0)
        }
        Json::String(s) => {
            let s = s.trim();
            if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
                return Some(dt.with_timezone(&Utc));
            }
            if let Ok(date) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
                return date.and_hms_opt(0, 0, 0).map(|ndt| ndt.and_utc());
            }
            None
        }
        _ => None,
    }
}

fn format_relative(dt: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let diff = now.signed_duration_since(dt).num_seconds();
    let future = diff < 0;
    let secs = diff.unsigned_abs();
    if secs < 60 {
        return "just now".into();
    }
    let unit = if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else if secs < 86_400 * 30 {
        format!("{}d", secs / 86_400)
    } else if secs < 86_400 * 365 {
        format!("{}mo", secs / (86_400 * 30))
    } else {
        format!("{}y", secs / (86_400 * 365))
    };
    if future {
        format!("in {unit}")
    } else {
        format!("{unit} ago")
    }
}

fn format_value(val: &Json, fmt: TemplateFmt, now: DateTime<Utc>) -> String {
    match fmt {
        TemplateFmt::Plain => match val {
            Json::String(s) => s.clone(),
            Json::Bool(b) => b.to_string(),
            Json::Number(n) => {
                if let Some(i) = n.as_i64() {
                    i.to_string()
                } else if let Some(u) = n.as_u64() {
                    u.to_string()
                } else if let Some(f) = n.as_f64().filter(|f| f.is_finite()) {
                    format_trimmed_decimal(f, 2)
                } else {
                    String::new()
                }
            }
            _ => String::new(),
        },
        TemplateFmt::Number => as_f64(val).map(format_number).unwrap_or_default(),
        TemplateFmt::Hours => as_f64(val).filter(|n| *n >= 0.0).map(|n| format!("{}h", format_trimmed_decimal(n, 1))).unwrap_or_default(),
        TemplateFmt::Percent => as_f64(val).map(|n| format!("{}%", format_trimmed_decimal(n, 1))).unwrap_or_default(),
        TemplateFmt::Date => parse_timestamp(val).map(|dt| dt.format("%Y-%m-%d").to_string()).unwrap_or_default(),
        TemplateFmt::Relative => parse_timestamp(val).map(|dt| format_relative(dt, now)).unwrap_or_default(),
    }
}

/// Placement metadata for an extension-provided widget when injecting into a
/// layout tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtWidgetPlacement {
    /// Full widget id, e.g. `"ext:aniki.stats_card"`.
    pub id: String,
    /// Named region this widget targets, e.g. `"focus_panels"`,
    /// `"drawer_panels"`, `"header_actions"` (with or without `"ext.region."`).
    pub region: String,
    /// Optional fallback anchor for auto-placement, e.g. `"after:game.hltb"` or
    /// `"before:game.details"`. `None` appends to the root scroll/container.
    pub default_anchor: Option<String>,
}

/// Applies the 3-tier extension widget placement rule to `nodes`:
///
/// 1. If `<widget id="ext:<id>.<w>"/>` is already explicitly placed anywhere in
///    `nodes`, keep it there and do not duplicate it.
/// 2. If the theme placed a matching `<widget id="ext.region.<region>"/>`
///    marker (or `ext.header_actions` for `header_actions`), expand matching
///    widgets inside that region.
/// 3. Otherwise, when `auto_place` is `true` and `target` is `Focus` or
///    `Drawer` (never `Card` or `Shell`), auto-inject remaining widgets at
///    `default_anchor` (e.g. `after:game.hltb`) or at the end of the root
///    scroll / root node list.
pub fn inject_ext_widgets(nodes: &mut Vec<LayoutNode>, target: LayoutTarget, widgets: &[ExtWidgetPlacement], auto_place: bool) {
    let mut existing = BTreeSet::new();
    for node in nodes.iter() {
        collect_widget_ids(node, &mut existing);
    }

    let mut pending: Vec<&ExtWidgetPlacement> = Vec::new();
    let mut seen_pending = BTreeSet::new();
    for w in widgets {
        if !is_valid_ext_widget_id(&w.id) || existing.contains(&w.id) || !seen_pending.insert(w.id.as_str()) {
            continue;
        }
        pending.push(w);
    }
    if pending.is_empty() {
        return;
    }

    // Tier 2: expand matching region markers.
    let mut placed_ids = BTreeSet::new();
    expand_regions_in_list(nodes, &pending, &mut placed_ids);

    // Tier 3: auto-place remaining widgets on Focus/Drawer only.
    if !auto_place || !matches!(target, LayoutTarget::Focus | LayoutTarget::Drawer) {
        return;
    }
    let remaining: Vec<&ExtWidgetPlacement> = pending.into_iter().filter(|w| !placed_ids.contains(&w.id)).collect();
    if remaining.is_empty() {
        return;
    }

    // Group anchored widgets while preserving relative order so multiple
    // widgets targeting the same anchor stay in declaration order.
    let mut unanchored: Vec<&ExtWidgetPlacement> = Vec::new();
    let mut anchor_groups: Vec<(&str, bool, Vec<&ExtWidgetPlacement>)> = Vec::new();
    for w in remaining {
        if let Some((before, anchor_id)) = w.default_anchor.as_deref().and_then(parse_anchor) {
            if let Some(group) = anchor_groups.iter_mut().find(|(id, b, _)| *id == anchor_id && *b == before) {
                group.2.push(w);
            } else {
                anchor_groups.push((anchor_id, before, vec![w]));
            }
        } else {
            unanchored.push(w);
        }
    }

    for (anchor_id, before, group) in anchor_groups {
        let to_insert: Vec<LayoutNode> =
            group.iter().map(|w| LayoutNode::Widget { id: w.id.clone(), style: NodeStyle::default() }).collect();
        if !insert_at_anchor(nodes, anchor_id, before, &to_insert) {
            unanchored.extend(group);
        }
    }

    if !unanchored.is_empty() {
        let extra: Vec<LayoutNode> =
            unanchored.into_iter().map(|w| LayoutNode::Widget { id: w.id.clone(), style: NodeStyle::default() }).collect();
        if let Some(scroll_children) = find_root_scroll_mut(nodes) {
            scroll_children.extend(extra);
        } else {
            nodes.extend(extra);
        }
    }
}

fn collect_widget_ids(node: &LayoutNode, out: &mut BTreeSet<String>) {
    node.visit(&mut |n| {
        if let LayoutNode::Widget { id, .. } = n {
            out.insert(id.clone());
        }
    });
}

fn widget_matches_region_marker(marker_id: &str, widget_region: &str) -> bool {
    let region = widget_region.strip_prefix("ext.region.").unwrap_or(widget_region);
    if marker_id == format!("ext.region.{region}") {
        return true;
    }
    region == "header_actions" && marker_id == "ext.header_actions"
}

fn expand_regions_in_list(nodes: &mut Vec<LayoutNode>, pending: &[&ExtWidgetPlacement], placed: &mut BTreeSet<String>) {
    let mut i = 0;
    while i < nodes.len() {
        let replacement = match &nodes[i] {
            LayoutNode::Widget { id, style } => {
                let matching: Vec<&ExtWidgetPlacement> =
                    pending.iter().copied().filter(|w| !placed.contains(&w.id) && widget_matches_region_marker(id, &w.region)).collect();
                if matching.is_empty() {
                    None
                } else {
                    let style = style.clone();
                    let inserted: Vec<LayoutNode> = matching
                        .into_iter()
                        .map(|w| {
                            placed.insert(w.id.clone());
                            LayoutNode::Widget { id: w.id.clone(), style: style.clone() }
                        })
                        .collect();
                    Some(inserted)
                }
            }
            _ => None,
        };

        if let Some(inserted) = replacement {
            let count = inserted.len();
            nodes.splice(i..=i, inserted);
            i += count;
            continue;
        }

        expand_regions_in_node(&mut nodes[i], pending, placed);
        i += 1;
    }
}

fn expand_regions_in_node(node: &mut LayoutNode, pending: &[&ExtWidgetPlacement], placed: &mut BTreeSet<String>) {
    match node {
        LayoutNode::Row { children, .. }
        | LayoutNode::Col { children, .. }
        | LayoutNode::Stack { children, .. }
        | LayoutNode::Scroll { children, .. }
        | LayoutNode::Glass { children, .. }
        | LayoutNode::Panel { children, .. }
        | LayoutNode::When { children, .. } => expand_regions_in_list(children, pending, placed),
        LayoutNode::Split { first, second, .. } => {
            expand_region_in_slot(first, pending, placed);
            expand_region_in_slot(second, pending, placed);
        }
        LayoutNode::Tabs { tabs, .. } => {
            for tab in tabs {
                expand_regions_in_list(&mut tab.children, pending, placed);
            }
        }
        LayoutNode::Spacer { .. }
        | LayoutNode::Divider { .. }
        | LayoutNode::Widget { .. }
        | LayoutNode::Image { .. }
        | LayoutNode::Text { .. } => {}
    }
}

fn expand_region_in_slot(slot: &mut LayoutNode, pending: &[&ExtWidgetPlacement], placed: &mut BTreeSet<String>) {
    if let LayoutNode::Widget { id, style } = slot {
        let matching: Vec<&ExtWidgetPlacement> =
            pending.iter().copied().filter(|w| !placed.contains(&w.id) && widget_matches_region_marker(id, &w.region)).collect();
        if !matching.is_empty() {
            let style = style.clone();
            let mut children: Vec<LayoutNode> = matching
                .into_iter()
                .map(|w| {
                    placed.insert(w.id.clone());
                    LayoutNode::Widget { id: w.id.clone(), style: style.clone() }
                })
                .collect();
            *slot = if children.len() == 1 { children.pop().unwrap() } else { LayoutNode::Col { style, children } };
            return;
        }
    }
    expand_regions_in_node(slot, pending, placed);
}

fn parse_anchor(anchor: &str) -> Option<(bool, &str)> {
    if let Some(id) = anchor.strip_prefix("before:").filter(|s| !s.is_empty()) {
        return Some((true, id));
    }
    if let Some(id) = anchor.strip_prefix("after:").filter(|s| !s.is_empty()) {
        return Some((false, id));
    }
    None
}

fn insert_at_anchor(nodes: &mut Vec<LayoutNode>, anchor_id: &str, before: bool, to_insert: &[LayoutNode]) -> bool {
    if let Some(pos) = nodes.iter().position(|n| matches!(n, LayoutNode::Widget { id, .. } if id == anchor_id)) {
        let idx = if before { pos } else { pos + 1 };
        nodes.splice(idx..idx, to_insert.iter().cloned());
        return true;
    }
    for node in nodes.iter_mut() {
        let inserted = match node {
            LayoutNode::Row { children, .. }
            | LayoutNode::Col { children, .. }
            | LayoutNode::Stack { children, .. }
            | LayoutNode::Scroll { children, .. }
            | LayoutNode::Glass { children, .. }
            | LayoutNode::Panel { children, .. }
            | LayoutNode::When { children, .. } => insert_at_anchor(children, anchor_id, before, to_insert),
            LayoutNode::Tabs { tabs, .. } => tabs.iter_mut().any(|t| insert_at_anchor(&mut t.children, anchor_id, before, to_insert)),
            LayoutNode::Split { first, second, .. } => {
                insert_at_anchor_in_node(first, anchor_id, before, to_insert)
                    || insert_at_anchor_in_node(second, anchor_id, before, to_insert)
            }
            _ => false,
        };
        if inserted {
            return true;
        }
    }
    false
}

fn insert_at_anchor_in_node(node: &mut LayoutNode, anchor_id: &str, before: bool, to_insert: &[LayoutNode]) -> bool {
    match node {
        LayoutNode::Row { children, .. }
        | LayoutNode::Col { children, .. }
        | LayoutNode::Stack { children, .. }
        | LayoutNode::Scroll { children, .. }
        | LayoutNode::Glass { children, .. }
        | LayoutNode::Panel { children, .. }
        | LayoutNode::When { children, .. } => insert_at_anchor(children, anchor_id, before, to_insert),
        LayoutNode::Tabs { tabs, .. } => tabs.iter_mut().any(|t| insert_at_anchor(&mut t.children, anchor_id, before, to_insert)),
        LayoutNode::Split { first, second, .. } => {
            insert_at_anchor_in_node(first, anchor_id, before, to_insert) || insert_at_anchor_in_node(second, anchor_id, before, to_insert)
        }
        _ => false,
    }
}

fn find_root_scroll_mut(nodes: &mut [LayoutNode]) -> Option<&mut Vec<LayoutNode>> {
    for node in nodes {
        if let LayoutNode::Scroll { children, .. } = node {
            return Some(children);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sample_ext_data() -> ExtThemeData {
        ExtThemeData {
            installed: BTreeSet::from(["aniki".into(), "hltb-pro".into()]),
            global: BTreeMap::from([("aniki.count".into(), json!(12345)), ("aniki.label".into(), json!("Global"))]),
            game: BTreeMap::from([
                ("aniki.label".into(), json!("Per-Game")),
                ("hltb-pro.main".into(), json!(12.5)),
                ("hltb-pro.whole".into(), json!(8)),
                ("aniki.completion".into(), json!(87.5)),
                ("aniki.updated".into(), json!("2026-11-28T12:00:00Z")),
                ("aniki.epoch".into(), json!(1_795_953_600i64)),
            ]),
            colors: BTreeMap::from([("aniki.accent".into(), "#ff2e97".into())]),
        }
    }

    #[test]
    fn ext_widget_id_validation() {
        assert_eq!(parse_ext_widget_id("ext:aniki.stats_card"), Some(("aniki", "stats_card")));
        assert_eq!(parse_ext_widget_id("ext:hltb-pro.bar-1"), Some(("hltb-pro", "bar-1")));
        for bad in [
            "aniki.stats",
            "ext:",
            "ext:aniki",
            "ext:aniki.",
            "ext:.stats",
            "ext:aniki.a.b",
            "ext:Aniki.stats",
            "ext:aniki.Stats",
            "ext:-aniki.stats",
            "ext:aniki._stats",
            "ext:aniki/../x",
            "ext:aniki.a b",
        ] {
            assert!(!is_valid_ext_widget_id(bad), "{bad}");
        }
    }

    #[test]
    fn template_formatters_and_safety() {
        let data = sample_ext_data();
        let now = DateTime::parse_from_rfc3339("2026-11-30T12:00:00Z").unwrap().with_timezone(&Utc);

        assert_eq!(resolve_ext_templates_at("{ext.aniki.label}", Some(&data), now), "Per-Game");
        assert_eq!(resolve_ext_templates_at("{ext.aniki.installed}", Some(&data), now), "true");
        assert_eq!(resolve_ext_templates_at("{ext.missing.installed}", Some(&data), now), "false");
        assert_eq!(resolve_ext_templates_at("Total: {ext.aniki.count|number}", Some(&data), now), "Total: 12,345");
        assert_eq!(resolve_ext_templates_at("{ext.hltb-pro.main|hours} / {ext.hltb-pro.whole|hours}", Some(&data), now), "12.5h / 8h");
        assert_eq!(resolve_ext_templates_at("{ext.aniki.completion|percent}", Some(&data), now), "87.5%");
        assert_eq!(resolve_ext_templates_at("{ext.aniki.updated|date}", Some(&data), now), "2026-11-28");
        assert_eq!(resolve_ext_templates_at("{ext.aniki.updated|relative}", Some(&data), now), "2d ago");
        assert_eq!(resolve_ext_templates_at("{ext.aniki.epoch|date}", Some(&data), now), "2026-11-29");

        // Missing values become "".
        assert_eq!(resolve_ext_templates_at("x{ext.aniki.missing}y", Some(&data), now), "xy");
        assert_eq!(resolve_ext_templates_at("{ext.aniki.count|number}", None, now), "");

        // Arbitrary expressions or unknown formatters inside braces are not evaluated.
        assert_eq!(resolve_ext_templates_at("{ext.aniki.count + 1}", Some(&data), now), "{ext.aniki.count + 1}");
        assert_eq!(resolve_ext_templates_at("{ext.aniki.count|eval}", Some(&data), now), "{ext.aniki.count|eval}");
        assert_eq!(resolve_ext_templates_at("plain {not_ext}", Some(&data), now), "plain {not_ext}");
    }

    fn widget(id: &str) -> LayoutNode {
        LayoutNode::Widget { id: id.into(), style: NodeStyle::default() }
    }

    fn widget_ids(nodes: &[LayoutNode]) -> Vec<String> {
        let mut out = Vec::new();
        for n in nodes {
            n.visit(&mut |node| {
                if let LayoutNode::Widget { id, .. } = node {
                    out.push(id.clone());
                }
            });
        }
        out
    }

    #[test]
    fn inject_ext_widgets_three_tier_resolution() {
        let placements = vec![
            ExtWidgetPlacement {
                id: "ext:a.explicit".into(),
                region: "focus_panels".into(),
                default_anchor: Some("after:game.hltb".into()),
            },
            ExtWidgetPlacement { id: "ext:b.region_one".into(), region: "focus_panels".into(), default_anchor: None },
            ExtWidgetPlacement {
                id: "ext:c.anchored_1".into(),
                region: "other_region".into(),
                default_anchor: Some("after:game.hltb".into()),
            },
            ExtWidgetPlacement {
                id: "ext:c.anchored_2".into(),
                region: "other_region".into(),
                default_anchor: Some("after:game.hltb".into()),
            },
            ExtWidgetPlacement {
                id: "ext:d.fallback".into(),
                region: "other_region".into(),
                default_anchor: Some("after:game.missing".into()),
            },
        ];

        // Tier 1 (explicit), Tier 2 (region marker), Tier 3 (anchor + scroll end).
        let mut nodes = vec![LayoutNode::Scroll {
            style: NodeStyle::default(),
            children: vec![widget("ext:a.explicit"), widget("game.hltb"), widget("ext.region.focus_panels"), widget("game.related")],
        }];
        inject_ext_widgets(&mut nodes, LayoutTarget::Focus, &placements, true);
        assert_eq!(
            widget_ids(&nodes),
            ["ext:a.explicit", "game.hltb", "ext:c.anchored_1", "ext:c.anchored_2", "ext:b.region_one", "game.related", "ext:d.fallback",]
        );

        // With auto_place = false: only Tier 1 and Tier 2 run; Tier 3 widgets stay out.
        let mut no_auto = vec![LayoutNode::Scroll {
            style: NodeStyle::default(),
            children: vec![widget("ext:a.explicit"), widget("game.hltb"), widget("ext.region.focus_panels")],
        }];
        inject_ext_widgets(&mut no_auto, LayoutTarget::Focus, &placements, false);
        assert_eq!(widget_ids(&no_auto), ["ext:a.explicit", "game.hltb", "ext:b.region_one"]);

        // Card and Shell NEVER auto-inject (Tier 3 skipped even when auto_place = true),
        // though Tier 2 region markers still expand.
        let mut card_nodes = vec![widget("card.cover")];
        inject_ext_widgets(&mut card_nodes, LayoutTarget::Card, &placements, true);
        assert_eq!(widget_ids(&card_nodes), ["card.cover"]);

        let shell_placements = vec![
            ExtWidgetPlacement { id: "ext:a.hdr".into(), region: "header_actions".into(), default_anchor: None },
            ExtWidgetPlacement { id: "ext:b.unplaced".into(), region: "focus_panels".into(), default_anchor: None },
        ];
        let mut shell_nodes = vec![widget("header.bar"), widget("ext.header_actions"), widget("library.body")];
        inject_ext_widgets(&mut shell_nodes, LayoutTarget::Shell, &shell_placements, true);
        assert_eq!(widget_ids(&shell_nodes), ["header.bar", "ext:a.hdr", "library.body"]);
    }
}
