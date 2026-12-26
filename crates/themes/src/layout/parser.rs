use std::collections::BTreeSet;

use super::expr::number;
use super::*;

/// Reads `xml` as the layout of `target`. `options`: the ids of the
/// theme's options (`option.<id>` must name one). Returns the tree and
/// what was left out.
pub fn parse_layout(target: LayoutTarget, xml: &str, options: &[&str]) -> Result<(LayoutTree, Vec<String>), String> {
    if xml.len() > MAX_LAYOUT_BYTES {
        return Err(format!("larger than {MAX_LAYOUT_BYTES} bytes"));
    }
    let opts = roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: 16 * 1024, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(xml, opts).map_err(|e| e.to_string())?;
    let mut p = Reader { doc: &doc, target, options, warnings: Vec::new(), nodes: 0 };
    let root_el = doc.root_element();
    let root = p.element(root_el, 1)?;
    if !matches!(
        root,
        LayoutNode::Row { .. }
            | LayoutNode::Col { .. }
            | LayoutNode::Stack { .. }
            | LayoutNode::Scroll { .. }
            | LayoutNode::Split { .. }
            | LayoutNode::Glass { .. }
            | LayoutNode::Panel { .. }
    ) {
        return Err(format!("{}: a layout's root is a row, col, stack, scroll, split, glass or panel", p.at(root_el)));
    }
    let tree = LayoutTree { target, root };
    if target == LayoutTarget::Shell {
        check_shell(&tree.widgets())?;
    }
    if target == LayoutTarget::Card {
        let n = tree.ext_conditions().len();
        if n > MAX_CARD_EXT_CONDITIONS {
            p.warnings.push(format!(
                "{n} conditions read extension values: each cover reads its game's values in the first {MAX_CARD_EXT_CONDITIONS}, the others read only the values for every game"
            ));
        }
    }
    Ok((tree, p.warnings))
}

/// What every shell needs, in some branch: the header (whole, or its menu
/// button and search box) and the library with the Focus page (whole, or
/// both panels).
pub fn check_shell(widgets: &BTreeSet<&str>) -> Result<(), String> {
    let has = |w: &str| widgets.contains(w);
    if !(has("header.bar") || (has("nav.menu_button") && has("search.box"))) {
        return Err("a shell needs header.bar, or both nav.menu_button and search.box".into());
    }
    if !(has("library.body") || (has("library.panel") && has("focus.panel"))) {
        return Err("a shell needs library.body, or both library.panel and focus.panel".into());
    }
    Ok(())
}

const CONTAINERS: &[&str] = &["row", "col", "stack", "scroll", "split", "tabs", "tab", "glass", "panel", "when"];
const LEAVES: &[&str] = &["spacer", "divider", "widget", "image", "text"];

const STYLE: &[&str] = &[
    "flex",
    "gap",
    "padding",
    "px",
    "py",
    "pt",
    "pb",
    "pl",
    "pr",
    "width",
    "height",
    "min-w",
    "max-w",
    "min-h",
    "max-h",
    "align",
    "justify",
    "wrap",
    "top",
    "right",
    "bottom",
    "left",
    "inset",
    "bg",
    "border",
    "border-color",
    "border-top",
    "border-bottom",
    "border-left",
    "border-right",
    "radius",
    "opacity",
    "clip",
    "shadow",
];

fn own_attrs(tag: &str) -> &'static [&'static str] {
    match tag {
        "tabs" => &["default"],
        "tab" => &["id", "label"],
        "widget" => &["id", "size"],
        "image" => &["source", "fit"],
        "text" => &["value", "size", "weight", "color"],
        "when" => &["expr"],
        _ => &[],
    }
}

struct Reader<'d, 'i, 'o> {
    doc: &'d roxmltree::Document<'i>,
    target: LayoutTarget,
    options: &'o [&'o str],
    warnings: Vec<String>,
    nodes: usize,
}

type Node<'a, 'i> = roxmltree::Node<'a, 'i>;

fn ranged(v: &str, attr: &str, low: f32, high: f32) -> Result<f32, String> {
    number(v).filter(|n| (low..=high).contains(n)).ok_or_else(|| format!("{attr}=\"{v}\" must be a number from {low} to {high}"))
}

fn flag(v: &str, attr: &str) -> Result<bool, String> {
    match v.trim() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("{attr}=\"{v}\" must be true or false")),
    }
}

fn keyword<T>(v: &str, attr: &str, parse: fn(&str) -> Option<T>, names: fn() -> String) -> Result<T, String> {
    parse(v).ok_or_else(|| format!("{attr}=\"{v}\": one of {}", names()))
}

fn set_style(style: &mut NodeStyle, attr: &str, v: &str) -> Result<(), String> {
    const BIG: f32 = 10000.;
    let size = |v: &str| ranged(v, attr, 0., BIG);
    let offset = |v: &str| ranged(v, attr, -BIG, BIG);
    let line = |v: &str| ranged(v, attr, 0., 64.);
    let dim = |v: &str| Dim::parse(v).map_err(|e| format!("{attr}: {e}"));
    match attr {
        "flex" => style.flex = Some(ranged(v, attr, 0., 100.)?),
        "gap" => style.gap = Some(size(v)?),
        "padding" => style.padding = Some(size(v)?),
        "px" => style.px = Some(size(v)?),
        "py" => style.py = Some(size(v)?),
        "pt" => style.pt = Some(size(v)?),
        "pb" => style.pb = Some(size(v)?),
        "pl" => style.pl = Some(size(v)?),
        "pr" => style.pr = Some(size(v)?),
        "width" => style.width = Some(dim(v)?),
        "height" => style.height = Some(dim(v)?),
        "min-w" => style.min_w = Some(dim(v)?),
        "max-w" => style.max_w = Some(dim(v)?),
        "min-h" => style.min_h = Some(dim(v)?),
        "max-h" => style.max_h = Some(dim(v)?),
        "align" => style.align = Some(keyword(v, attr, Align::parse, Align::names)?),
        "justify" => style.justify = Some(keyword(v, attr, Justify::parse, Justify::names)?),
        "shadow" => style.shadow = Some(keyword(v, attr, ShadowLevel::parse, ShadowLevel::names)?),
        "wrap" => style.wrap = Some(flag(v, attr)?),
        "clip" => style.clip = Some(flag(v, attr)?),
        "top" => style.top = Some(offset(v)?),
        "right" => style.right = Some(offset(v)?),
        "bottom" => style.bottom = Some(offset(v)?),
        "left" => style.left = Some(offset(v)?),
        "inset" => style.inset = Some(offset(v)?),
        "bg" => style.bg = Some(ColorExpr::parse(v).map_err(|e| format!("bg: {e}"))?),
        "border" => style.border = Some(line(v)?),
        "border-top" => style.border_top = Some(line(v)?),
        "border-bottom" => style.border_bottom = Some(line(v)?),
        "border-left" => style.border_left = Some(line(v)?),
        "border-right" => style.border_right = Some(line(v)?),
        "border-color" => style.border_color = Some(ColorExpr::parse_solid(v).map_err(|e| format!("border-color: {e}"))?),
        "radius" => style.radius = Some(RadiusExpr::parse(v)?),
        "opacity" => style.opacity = Some(ranged(v, attr, 0., 1.)?),
        _ => unreachable!("{attr} is in STYLE"),
    }
    Ok(())
}

impl<'i> Reader<'_, 'i, '_> {
    fn at(&self, node: Node<'_, 'i>) -> String {
        let pos = self.doc.text_pos_at(node.range().start);
        format!("<{}> at line {}", node.tag_name().name(), pos.row)
    }

    fn err(&self, node: Node<'_, 'i>, msg: impl std::fmt::Display) -> String {
        format!("{}: {msg}", self.at(node))
    }

    fn elements<'a>(node: Node<'a, 'i>) -> Vec<Node<'a, 'i>> {
        node.children().filter(|c| c.is_element()).collect()
    }

    fn element(&mut self, node: Node<'_, 'i>, depth: usize) -> Result<LayoutNode, String> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(self.err(node, format!("a layout may have at most {MAX_NODES} elements")));
        }
        if depth > MAX_DEPTH {
            return Err(self.err(node, format!("a layout may nest at most {MAX_DEPTH} deep")));
        }
        let name = node.tag_name();
        let tag = name.name();
        if name.namespace().is_some() || !(CONTAINERS.contains(&tag) || LEAVES.contains(&tag)) {
            return Err(self.err(node, "is not a layout tag"));
        }
        if node.children().any(|c| c.is_text() && c.text().is_some_and(|t| !t.trim().is_empty())) {
            return Err(self.err(node, "can't hold text (use <text value=\"...\"/>)"));
        }
        let kids = Self::elements(node);
        if LEAVES.contains(&tag) && !kids.is_empty() {
            return Err(self.err(node, "can't have children"));
        }

        let mut style = NodeStyle::default();
        let own = own_attrs(tag);
        for a in node.attributes() {
            let attr = a.name();
            if a.namespace().is_some() || !(own.contains(&attr) || STYLE.contains(&attr)) {
                self.warnings.push(format!("{}: unknown attribute {attr} left out", self.at(node)));
                continue;
            }
            if STYLE.contains(&attr) {
                set_style(&mut style, attr, a.value()).map_err(|e| self.err(node, e))?;
            }
        }
        let get = |key: &str| node.attribute(key);
        let need = |key: &str| get(key).ok_or_else(|| self.err(node, format!("needs {key}=\"...\"")));

        let list = |me: &mut Self| -> Result<Vec<LayoutNode>, String> {
            let mut out = Vec::with_capacity(kids.len());
            for k in &kids {
                if k.tag_name().name() == "tab" {
                    return Err(me.err(*k, "must be inside <tabs>"));
                }
                out.push(me.element(*k, depth + 1)?);
            }
            Ok(out)
        };

        Ok(match tag {
            "row" => LayoutNode::Row { style, children: list(self)? },
            "col" => LayoutNode::Col { style, children: list(self)? },
            "stack" => LayoutNode::Stack { style, children: list(self)? },
            "scroll" => LayoutNode::Scroll { style, children: list(self)? },
            "glass" => LayoutNode::Glass { style, children: list(self)? },
            "panel" => LayoutNode::Panel { style, children: list(self)? },
            "when" => {
                let text = need("expr")?;
                let expr = WhenExpr::parse(text, self.options).map_err(|e| self.err(node, format!("expr=\"{text}\" {e}")))?;
                LayoutNode::When { expr, children: list(self)? }
            }
            "split" => {
                if kids.len() != 2 || kids.iter().any(|k| matches!(k.tag_name().name(), "when" | "tab")) {
                    return Err(self.err(node, "holds exactly two panes (no <when> directly in it)"));
                }
                let first = self.element(kids[0], depth + 1)?;
                let second = self.element(kids[1], depth + 1)?;
                LayoutNode::Split { style, first: Box::new(first), second: Box::new(second) }
            }
            "tabs" => {
                if kids.is_empty() || kids.len() > 12 || kids.iter().any(|k| k.tag_name().name() != "tab") {
                    return Err(self.err(node, "holds 1 to 12 <tab> elements and nothing else"));
                }
                let mut tabs: Vec<TabNode> = Vec::new();
                for k in &kids {
                    let tab = self.tab(*k, depth + 1)?;
                    if tabs.iter().any(|t| t.id == tab.id) {
                        return Err(self.err(*k, format!("two tabs are \"{}\"", tab.id)));
                    }
                    tabs.push(tab);
                }
                let default_tab = match get("default") {
                    Some(d) if tabs.iter().any(|t| t.id == d) => d.to_owned(),
                    Some(d) => return Err(self.err(node, format!("default=\"{d}\" names no tab"))),
                    None => tabs[0].id.clone(),
                };
                LayoutNode::Tabs { style, default_tab, tabs }
            }
            "tab" => return Err(self.err(node, "must be inside <tabs>")),
            "spacer" => LayoutNode::Spacer { flex: style.flex.unwrap_or(1.) },
            "divider" => LayoutNode::Divider { style },
            "widget" => {
                let id = need("id")?;
                if !self.target.allows_widget(id) {
                    return Err(self.err(node, format!("\"{id}\" is not a {} widget", self.target.as_str())));
                }
                if let Some(size) = get("size") {
                    if id != "game.title" {
                        return Err(self.err(node, "only game.title accepts a size"));
                    }
                    style.title_size = Some(ranged(size, "size", 16., 72.).map_err(|e| self.err(node, e))?);
                }
                LayoutNode::Widget { id: id.to_owned(), style }
            }
            "image" => {
                let source = ImageSourceSpec::parse(need("source")?).map_err(|e| self.err(node, e))?;
                let fit = match get("fit").map(str::trim) {
                    None | Some("cover") => ImageFit::Cover,
                    Some("contain") => ImageFit::Contain,
                    Some(other) => return Err(self.err(node, format!("fit=\"{other}\" is cover or contain"))),
                };
                LayoutNode::Image { source, fit, style }
            }
            "text" => {
                let value = need("value")?;
                heronite_package::id::check_text("value", value, 120, false).map_err(|e| self.err(node, e))?;
                let size = get("size").map(|s| ranged(s, "size", 6., 96.)).transpose().map_err(|e| self.err(node, e))?;
                let bold = match get("weight").map(str::trim) {
                    None | Some("normal") => false,
                    Some("bold") => true,
                    Some(other) => return Err(self.err(node, format!("weight=\"{other}\" is bold or normal"))),
                };
                let color = get("color").map(ColorExpr::parse_solid).transpose().map_err(|e| self.err(node, format!("color: {e}")))?;
                LayoutNode::Text { value: value.to_owned(), size, bold, color, style }
            }
            _ => unreachable!("{tag} is a known tag"),
        })
    }

    fn tab(&mut self, node: Node<'_, 'i>, depth: usize) -> Result<TabNode, String> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(self.err(node, format!("a layout may have at most {MAX_NODES} elements")));
        }
        if node.children().any(|c| c.is_text() && c.text().is_some_and(|t| !t.trim().is_empty())) {
            return Err(self.err(node, "can't hold text (use <text value=\"...\"/>)"));
        }
        let mut style = NodeStyle::default();
        for a in node.attributes() {
            let attr = a.name();
            if a.namespace().is_none() && STYLE.contains(&attr) {
                set_style(&mut style, attr, a.value()).map_err(|e| self.err(node, e))?;
            } else if a.namespace().is_some() || !own_attrs("tab").contains(&attr) {
                self.warnings.push(format!("{}: unknown attribute {attr} left out", self.at(node)));
            }
        }
        let id = node.attribute("id").ok_or_else(|| self.err(node, "needs id=\"...\""))?;
        let id_ok =
            (1..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
        if !id_ok {
            return Err(self.err(node, format!("id=\"{id}\" must be [a-z0-9_-], up to 40 characters")));
        }
        let raw = node.attribute("label").ok_or_else(|| self.err(node, "needs label=\"...\""))?;
        let label = match raw.strip_prefix('@') {
            Some(key) if TAB_LABELS.contains(&key) => TabLabel::Builtin(key.to_owned()),
            Some(_) => return Err(self.err(node, format!("label=\"{raw}\": the app's labels are @{}", TAB_LABELS.join(", @")))),
            None => {
                heronite_package::id::check_text("label", raw, 40, false).map_err(|e| self.err(node, e))?;
                TabLabel::Text(raw.to_owned())
            }
        };
        let mut children = Vec::new();
        for k in Self::elements(node) {
            if k.tag_name().name() == "tab" {
                return Err(self.err(k, "must be inside <tabs>"));
            }
            children.push(self.element(k, depth + 1)?);
        }
        Ok(TabNode { id: id.to_owned(), label, style, children })
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn only_the_game_title_supports_a_type_size() {
        for size in ["16", "32.5", "72"] {
            let xml = format!(r#"<col><widget id="game.title" size="{size}"/></col>"#);
            assert!(parse(LayoutTarget::Focus, &xml).unwrap().needs_api_2());
        }
        for size in ["0", "73", "nan", "large"] {
            let xml = format!(r#"<col><widget id="game.title" size="{size}"/></col>"#);
            assert!(parse(LayoutTarget::Focus, &xml).is_err());
        }
        assert!(parse(LayoutTarget::Focus, r#"<col><widget id="game.play_button" size="24"/></col>"#).is_err());
    }

    fn parse(target: LayoutTarget, xml: &str) -> Result<LayoutTree, String> {
        parse_layout(target, xml, &["compact", "corner"]).map(|(t, _)| t)
    }

    fn card(inner: &str) -> Result<LayoutTree, String> {
        parse(LayoutTarget::Card, &format!("<col>{inner}</col>"))
    }

    #[test]
    fn bad_layouts_are_refused() {
        for bad in [
            r#"<script>alert(1)</script>"#,
            r#"<col><button/></col>"#,
            r#"<col>hello</col>"#,
            r#"<col><widget id="card.title">x</widget></col>"#,
            r#"<col><spacer><col/></spacer></col>"#,
            r#"<col gap="-1"/>"#,
            r#"<col gap="1e9"/>"#,
            r#"<col flex="abc"/>"#,
            r#"<col align="middle"/>"#,
            r#"<col justify="around"/>"#,
            r#"<col wrap="yes"/>"#,
            r#"<col shadow="xl"/>"#,
            r#"<col opacity="2"/>"#,
            r#"<col radius="$huge"/>"#,
            r#"<col bg="$nope"/>"#,
            r#"<col border-color="gradient(90deg, $accent, $page)"/>"#,
            r#"<col><image source="file:///etc/passwd"/></col>"#,
            r#"<col><image source="theme:../x.webp"/></col>"#,
            r#"<col><image source="game.cover" fit="fill"/></col>"#,
            r#"<col><text/></col>"#,
            r#"<col><text value="x" weight="900"/></col>"#,
            r#"<col><text value="x" size="200"/></col>"#,
            r#"<col><text value="x" color="gradient(90deg, $accent, $page)"/></col>"#,
            r#"<col><when><col/></when></col>"#,
            r#"<col><when expr="option.missing"><col/></when></col>"#,
            r#"<col><when expr="game.has_hero &&"><col/></when></col>"#,
            r#"<when expr="true"><col/></when>"#,
            r#"<widget id="card.title"/>"#,
            r#"<!DOCTYPE col [<!ENTITY a "aaaa">]><col/>"#,
            r#"<col xmlns:x="urn:x"><x:col/></col>"#,
            r#"<col"#,
        ] {
            assert!(parse(LayoutTarget::Card, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_cover_condition_can_reclaim_space_and_only_affects_cards_that_read_it() {
        let focus = parse(
            LayoutTarget::Focus,
            r#"<row>
            <when expr="game.has_cover"><widget id="game.cover"/></when>
            <when expr="!game.has_cover"><widget id="game.title"/></when>
        </row>"#,
        )
        .unwrap();
        assert!(focus.reads_var(&WhenVar::GameHasCover));
        let options = Default::default();
        let mut ctx = EvalCtx::new(&options);
        for (has_cover, visible) in [(false, "game.title"), (true, "game.cover")] {
            ctx.game_has_cover = has_cover;
            let page = LayoutTree { target: LayoutTarget::Focus, root: focus.evaluate(&ctx) };
            assert_eq!(page.widgets(), BTreeSet::from([visible]));
        }
        let plain = card(r#"<widget id="card.cover"/>"#).unwrap();
        assert!(!plain.reads_var(&WhenVar::GameHasCover));
        assert_eq!(plain.card_flag_mask(), 0);
        let guarded = card(r#"<when expr="game.installed &amp;&amp; !game.has_cover"><widget id="card.title"/></when>"#).unwrap();
        assert!(guarded.reads_var(&WhenVar::GameHasCover));
        assert_eq!(guarded.card_flag_mask(), (1 << 1) | (1 << 4));
    }

    #[test]
    fn depth_and_size_limits() {
        let deep = format!("{}{}", "<col>".repeat(MAX_DEPTH + 1), "</col>".repeat(MAX_DEPTH + 1));
        assert!(parse(LayoutTarget::Card, &deep).unwrap_err().contains("deep"));
        let ok = format!("{}{}", "<col>".repeat(MAX_DEPTH), "</col>".repeat(MAX_DEPTH));
        assert!(parse(LayoutTarget::Card, &ok).is_ok());
        let wide = format!("<col>{}</col>", "<spacer/>".repeat(MAX_NODES));
        assert!(parse(LayoutTarget::Card, &wide).unwrap_err().contains("elements"));
        let fits = format!("<col>{}</col>", "<spacer/>".repeat(MAX_NODES - 1));
        assert!(parse(LayoutTarget::Card, &fits).is_ok());
        let huge = format!("<col>{}</col>", " ".repeat(MAX_LAYOUT_BYTES));
        assert!(parse(LayoutTarget::Card, &huge).is_err());
    }

    #[test]
    fn ext_widgets_and_named_regions_are_checked_per_target() {
        assert!(parse(
            LayoutTarget::Shell,
            r#"<col><widget id="header.bar"/><widget id="ext.header_actions"/><widget id="ext.region.header_actions"/><widget id="ext:aniki.toolbar"/><widget id="library.body"/></col>"#
        )
        .is_ok());
        assert!(parse(
            LayoutTarget::Focus,
            r#"<scroll><widget id="ext.region.focus_panels"/><widget id="ext.region.focus_tabs"/><widget id="ext:aniki-pro.stats_card"/></scroll>"#
        )
        .is_ok());
        assert!(parse(
            LayoutTarget::Drawer,
            r#"<scroll><widget id="ext.region.drawer_panels"/><widget id="ext.region.drawer_tabs"/><widget id="ext:aniki.drawer_card"/></scroll>"#
        )
        .is_ok());
        assert!(card(r#"<widget id="card.ext_badges"/><widget id="ext:aniki.badge"/>"#).is_ok());

        assert!(card(r#"<widget id="ext.region.focus_panels"/>"#).is_err());
        assert!(parse(LayoutTarget::Focus, r#"<col><widget id="ext.region.drawer_panels"/></col>"#).is_err());
        assert!(card(r#"<widget id="ext:BadUpper.badge"/>"#).is_err());
        assert!(card(r#"<widget id="ext:aniki.a.b"/>"#).is_err());
        assert!(card(r#"<widget id="ext:aniki"/>"#).is_err());

        let xml = r#"<col bg="$ext.aniki.bg/40"><when expr="ext.aniki.installed &amp;&amp; ext.aniki.score >= 80"><text value="{ext.aniki.score|number}" color="$ext.aniki.accent"/></when></col>"#;
        assert!(parse(LayoutTarget::Focus, xml).is_ok());
    }
}
