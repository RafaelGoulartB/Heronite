mod components;
pub mod controls;
pub use controls::{Button, ButtonAction, Meter, TextFont, Values};
pub mod expr;
pub mod ext_data;
pub mod parser;

use std::collections::BTreeSet;

pub use expr::{Align, CmpOp, ColorExpr, ColorVar, ColorVars, Dim, EvalCtx, Justify, Paint, RadiusExpr, ShadowLevel, WhenExpr, WhenVar};
pub use ext_data::{
    inject_ext_widgets, is_valid_ext_ident, is_valid_ext_widget_id, parse_ext_widget_id, resolve_ext_templates, resolve_template,
    ExtThemeData, ExtWidgetPlacement,
};
pub use parser::parse_layout;

/// The deepest a layout may nest.
pub const MAX_DEPTH: usize = 24;
/// The most elements a layout may have.
pub const MAX_NODES: usize = 256;
/// The largest layout file read.
pub const MAX_LAYOUT_BYTES: usize = 64 * 1024;

/// What a layout lays out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LayoutTarget {
    Shell,
    Focus,
    Card,
    Drawer,
    Page,
}

impl LayoutTarget {
    pub const ALL: [LayoutTarget; 5] = [Self::Shell, Self::Focus, Self::Card, Self::Drawer, Self::Page];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::Focus => "focus",
            Self::Card => "card",
            Self::Drawer => "drawer",
            Self::Page => "page",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == s)
    }

    /// `layouts/<target>.xml`.
    pub fn file_name(self) -> String {
        format!("layouts/{}.xml", self.as_str())
    }

    /// The target of the package path `rel`, when it is a layout's.
    pub fn of_path(rel: &str) -> Option<Self> {
        Self::parse(rel.strip_prefix("layouts/")?.strip_suffix(".xml")?)
    }

    /// The widgets a layout of this target may place.
    pub fn widgets(self) -> &'static [&'static str] {
        match self {
            Self::Shell => SHELL_WIDGETS,
            Self::Focus => FOCUS_WIDGETS,
            Self::Card => CARD_WIDGETS,
            Self::Drawer => DRAWER_WIDGETS,
            Self::Page => &["page.content"],
        }
    }

    pub fn allows_widget(self, id: &str) -> bool {
        self.widgets().contains(&id) || is_valid_ext_widget_id(id)
    }
}

pub const SHELL_WIDGETS: &[&str] = &[
    "header.bar",
    "nav.menu_button",
    "nav.tabs",
    "search.box",
    "view.filter_button",
    "view.quick_toolbar",
    "view.filter_chips",
    "view.mode_switch",
    "status.pills",
    "window.controls",
    "library.panel",
    "focus.panel",
    "library.body",
    "ext.header_actions",
    "ext.region.header_actions",
    "ext.region.toolbar",
    "ext.region.footer",
];

pub const FOCUS_WIDGETS: &[&str] = &[
    "game.hero_banner",
    "game.logo",
    "game.title",
    "game.meta_line",
    "game.cover",
    "game.play_button",
    "game.install_health",
    "game.play_stats",
    "game.action_buttons",
    "game.status_picker",
    "game.rating",
    "game.quick_facts",
    "game.left_column",
    "game.left_off",
    "game.copies",
    "game.screenshots",
    "game.overview",
    "game.details",
    "game.hltb",
    "game.dlc",
    "game.achievements",
    "game.timeline",
    "game.related",
    "game.media",
    "game.links",
    "ext.region.focus_panels",
    "ext.region.focus_tabs",
];

pub const CARD_WIDGETS: &[&str] = &[
    "card.cover",
    "card.title",
    "card.caption",
    "card.play_overlay",
    "card.store_badges",
    "card.category_badges",
    "card.favourite_star",
    "card.status_dot",
    "card.install_progress",
    "card.copies_badge",
    "card.ext_badges",
];

pub const DRAWER_WIDGETS: &[&str] = &[
    "drawer.head",
    "game.play_button",
    "game.install_health",
    "game.play_stats",
    "game.action_buttons",
    "game.status_picker",
    "game.left_off",
    "game.copies",
    "game.quick_facts",
    "game.rating",
    "game.details",
    "game.hltb",
    "game.dlc",
    "game.open_page_button",
    "game.overview",
    "game.screenshots",
    "game.achievements",
    "game.timeline",
    "game.related",
    "game.media",
    "game.links",
    "ext.region.drawer_panels",
    "ext.region.drawer_tabs",
];

/// The app's own tab labels (`label="@overview"`).
pub const TAB_LABELS: &[&str] =
    &["overview", "screenshots", "achievements", "timeline", "related", "details", "media", "links", "hltb", "dlc"];

/// Where a picture comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ImageSourceSpec {
    GameHero,
    GameCover,
    GameLogo,
    Theme(String),
}

impl ImageSourceSpec {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim() {
            "game.hero" => Ok(Self::GameHero),
            "game.cover" => Ok(Self::GameCover),
            "game.logo" => Ok(Self::GameLogo),
            other => match other.strip_prefix("theme:") {
                Some(rel) if crate::manifest::asset_path(rel, "images/", crate::manifest::IMAGE_EXTENSIONS) => {
                    Ok(Self::Theme(rel.to_owned()))
                }
                _ => Err(format!("source \"{other}\" is not game.hero, game.cover, game.logo or theme:images/<file>")),
            },
        }
    }
}

/// How a picture fills its box.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum ImageFit {
    #[default]
    Cover,
    Contain,
}

/// A tab's label: one of the app's (translated) or the theme's own text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabLabel {
    Builtin(String),
    Text(String),
}

/// The style attributes every element takes. Sizes are logical px.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct NodeStyle {
    pub flex: Option<f32>,
    pub gap: Option<f32>,
    pub padding: Option<f32>,
    pub px: Option<f32>,
    pub py: Option<f32>,
    pub pt: Option<f32>,
    pub pb: Option<f32>,
    pub pl: Option<f32>,
    pub pr: Option<f32>,
    pub width: Option<Dim>,
    pub height: Option<Dim>,
    pub min_w: Option<Dim>,
    pub max_w: Option<Dim>,
    pub min_h: Option<Dim>,
    pub max_h: Option<Dim>,
    pub align: Option<Align>,
    pub justify: Option<Justify>,
    pub wrap: Option<bool>,
    pub top: Option<f32>,
    pub right: Option<f32>,
    pub bottom: Option<f32>,
    pub left: Option<f32>,
    /// `top`, `right`, `bottom` and `left` at once.
    pub inset: Option<f32>,
    pub bg: Option<ColorExpr>,
    pub border: Option<f32>,
    pub border_top: Option<f32>,
    pub border_bottom: Option<f32>,
    pub border_left: Option<f32>,
    pub border_right: Option<f32>,
    pub border_color: Option<ColorExpr>,
    pub radius: Option<RadiusExpr>,
    pub opacity: Option<f32>,
    pub clip: Option<bool>,
    pub shadow: Option<ShadowLevel>,
    /// Optional font size on the game title widget.
    pub title_size: Option<f32>,
}

/// Four sides: top, right, bottom, left.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Edges {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl NodeStyle {
    fn uses_percentages(&self) -> bool {
        [self.width, self.height, self.min_w, self.max_w, self.min_h, self.max_h].into_iter().any(|d| matches!(d, Some(Dim::Fraction(_))))
    }

    /// The padding of each side: `pt` over `py` over `padding`, and so on.
    pub fn padding_edges(&self) -> Edges {
        let all = self.padding.unwrap_or(0.);
        let (x, y) = (self.px.unwrap_or(all), self.py.unwrap_or(all));
        Edges { top: self.pt.unwrap_or(y), right: self.pr.unwrap_or(x), bottom: self.pb.unwrap_or(y), left: self.pl.unwrap_or(x) }
    }

    /// The border width of each side: `border-top` over `border`.
    pub fn border_edges(&self) -> Edges {
        let all = self.border.unwrap_or(0.);
        Edges {
            top: self.border_top.unwrap_or(all),
            right: self.border_right.unwrap_or(all),
            bottom: self.border_bottom.unwrap_or(all),
            left: self.border_left.unwrap_or(all),
        }
    }

    /// The offsets of an element placed absolutely (inside a `<stack>`):
    /// each side as set, `inset` for the sides not set.
    pub fn position(&self) -> [Option<f32>; 4] {
        [self.top.or(self.inset), self.right.or(self.inset), self.bottom.or(self.inset), self.left.or(self.inset)]
    }

    /// Whether it is placed absolutely: any of `top`, `right`, `bottom`,
    /// `left` or `inset` is set.
    pub fn is_positioned(&self) -> bool {
        self.position().iter().any(Option::is_some)
    }
}

/// One tab of a `<tabs>`.
#[derive(Clone, Debug, PartialEq)]
pub struct TabNode {
    /// `[a-z0-9_-]`, unique among its tabs.
    pub id: String,
    pub label: TabLabel,
    pub style: NodeStyle,
    pub children: Vec<LayoutNode>,
}

/// An element of a layout.
#[derive(Clone, Debug, PartialEq)]
pub enum LayoutNode {
    Row {
        style: NodeStyle,
        children: Vec<LayoutNode>,
    },
    Col {
        style: NodeStyle,
        children: Vec<LayoutNode>,
    },
    Stack {
        style: NodeStyle,
        children: Vec<LayoutNode>,
    },
    Scroll {
        style: NodeStyle,
        children: Vec<LayoutNode>,
    },
    Split {
        style: NodeStyle,
        first: Box<LayoutNode>,
        second: Box<LayoutNode>,
    },
    Tabs {
        style: NodeStyle,
        default_tab: String,
        tabs: Vec<TabNode>,
    },
    Glass {
        style: NodeStyle,
        children: Vec<LayoutNode>,
    },
    Panel {
        style: NodeStyle,
        children: Vec<LayoutNode>,
    },
    Spacer {
        flex: f32,
    },
    Divider {
        style: NodeStyle,
    },
    Widget {
        id: String,
        style: NodeStyle,
    },
    Image {
        source: ImageSourceSpec,
        fit: ImageFit,
        style: NodeStyle,
    },
    Button {
        button: Box<Button>,
        style: NodeStyle,
    },
    Meter {
        meter: Meter,
        style: NodeStyle,
    },
    Text {
        value: String,
        template: bool,
        font: TextFont,
        lines: Option<usize>,
        size: Option<f32>,
        bold: bool,
        color: Option<ColorExpr>,
        style: NodeStyle,
    },
    When {
        expr: WhenExpr,
        children: Vec<LayoutNode>,
    },
}

impl LayoutNode {
    /// The XML tag it is written as.
    pub fn tag(&self) -> &'static str {
        match self {
            Self::Row { .. } => "row",
            Self::Col { .. } => "col",
            Self::Stack { .. } => "stack",
            Self::Scroll { .. } => "scroll",
            Self::Split { .. } => "split",
            Self::Tabs { .. } => "tabs",
            Self::Glass { .. } => "glass",
            Self::Panel { .. } => "panel",
            Self::Spacer { .. } => "spacer",
            Self::Divider { .. } => "divider",
            Self::Widget { .. } => "widget",
            Self::Image { .. } => "image",
            Self::Text { .. } => "text",
            Self::Button { .. } => "button",
            Self::Meter { .. } => "meter",
            Self::When { .. } => "when",
        }
    }

    pub fn style(&self) -> Option<&NodeStyle> {
        match self {
            Self::Row { style, .. }
            | Self::Col { style, .. }
            | Self::Stack { style, .. }
            | Self::Scroll { style, .. }
            | Self::Split { style, .. }
            | Self::Tabs { style, .. }
            | Self::Glass { style, .. }
            | Self::Panel { style, .. }
            | Self::Divider { style }
            | Self::Widget { style, .. }
            | Self::Image { style, .. }
            | Self::Meter { style, .. }
            | Self::Button { style, .. }
            | Self::Text { style, .. } => Some(style),
            Self::Spacer { .. } | Self::When { .. } => None,
        }
    }

    /// Calls `f` on every direct child without allocating (a split's two, every tab's).
    pub fn for_each_child<'a>(&'a self, f: &mut impl FnMut(&'a LayoutNode)) {
        match self {
            Self::Row { children, .. }
            | Self::Col { children, .. }
            | Self::Stack { children, .. }
            | Self::Scroll { children, .. }
            | Self::Glass { children, .. }
            | Self::Panel { children, .. }
            | Self::When { children, .. } => {
                for c in children {
                    f(c);
                }
            }
            Self::Split { first, second, .. } => {
                f(first);
                f(second);
            }
            Self::Tabs { tabs, .. } => {
                for t in tabs {
                    for c in &t.children {
                        f(c);
                    }
                }
            }
            Self::Spacer { .. }
            | Self::Divider { .. }
            | Self::Widget { .. }
            | Self::Image { .. }
            | Self::Button { .. }
            | Self::Meter { .. }
            | Self::Text { .. } => {}
        }
    }

    /// Its children, every branch included (a split's two, every tab's).
    pub fn children(&self) -> Vec<&LayoutNode> {
        let mut out = Vec::new();
        self.for_each_child(&mut |c| out.push(c));
        out
    }

    /// Calls `f` on it and everything under it, every branch included.
    pub fn visit<'a>(&'a self, f: &mut impl FnMut(&'a LayoutNode)) {
        f(self);
        self.for_each_child(&mut |c| c.visit(f));
    }

    /// It with each `<when>` replaced by its children when it holds in
    /// `ctx` and left out when not: what is drawn now.
    pub fn evaluate(&self, ctx: &EvalCtx) -> LayoutNode {
        self.evaluate_by(&|expr| expr.eval(ctx))
    }

    /// Like [`Self::evaluate`], with `holds` saying whether each `<when>` holds.
    pub fn evaluate_by(&self, holds: &dyn Fn(&WhenExpr) -> bool) -> LayoutNode {
        let list = |children: &[LayoutNode]| evaluate_list(children, holds);
        match self {
            Self::Row { style, children } => Self::Row { style: style.clone(), children: list(children) },
            Self::Col { style, children } => Self::Col { style: style.clone(), children: list(children) },
            Self::Stack { style, children } => Self::Stack { style: style.clone(), children: list(children) },
            Self::Scroll { style, children } => Self::Scroll { style: style.clone(), children: list(children) },
            Self::Glass { style, children } => Self::Glass { style: style.clone(), children: list(children) },
            Self::Panel { style, children } => Self::Panel { style: style.clone(), children: list(children) },
            Self::Split { style, first, second } => {
                Self::Split { style: style.clone(), first: Box::new(first.evaluate_by(holds)), second: Box::new(second.evaluate_by(holds)) }
            }
            Self::Tabs { style, default_tab, tabs } => Self::Tabs {
                style: style.clone(),
                default_tab: default_tab.clone(),
                tabs: tabs.iter().map(|t| TabNode { children: list(&t.children), ..t.clone() }).collect(),
            },
            Self::When { expr, children } => {
                // Only a parent's list holds a `<when>` (the parser lets no
                // other through); on its own it is a column of what holds.
                let children = if holds(expr) { list(children) } else { Vec::new() };
                Self::Col { style: NodeStyle::default(), children }
            }
            leaf => leaf.clone(),
        }
    }

    /// Whether it, or a colour it is painted with, reads extension data: a
    /// `<when>` on `ext.*`, a `{ext.*}` text or a `$ext.*` colour.
    fn reads_ext(&self) -> bool {
        let style_reads =
            |st: &NodeStyle| st.bg.as_ref().is_some_and(ColorExpr::reads_ext) || st.border_color.as_ref().is_some_and(ColorExpr::reads_ext);
        match self {
            Self::When { expr, .. } => expr.reads_ext(),
            Self::Meter { meter, style } => {
                meter.field.starts_with("ext.") || meter.color.as_ref().is_some_and(ColorExpr::reads_ext) || style_reads(style)
            }
            Self::Button { button, style } => {
                button.color.as_ref().is_some_and(ColorExpr::reads_ext)
                    || button.hover.as_ref().is_some_and(ColorExpr::reads_ext)
                    || style_reads(style)
            }
            Self::Text { value, color, style, .. } => {
                value.contains("{ext.") || color.as_ref().is_some_and(ColorExpr::reads_ext) || style_reads(style)
            }
            Self::Tabs { style, tabs, .. } => style_reads(style) || tabs.iter().any(|t| style_reads(&t.style)),
            other => other.style().is_some_and(style_reads),
        }
    }
}

fn evaluate_list(children: &[LayoutNode], holds: &dyn Fn(&WhenExpr) -> bool) -> Vec<LayoutNode> {
    let mut out = Vec::with_capacity(children.len());
    for c in children {
        match c {
            LayoutNode::When { expr, children } => {
                if holds(expr) {
                    out.extend(evaluate_list(children, holds));
                }
            }
            other => out.push(other.evaluate_by(holds)),
        }
    }
    out
}

/// The most conditions on extension values a `card.xml` evaluates for each
/// cover's game; the ones after them read only the values for every game.
pub const MAX_CARD_EXT_CONDITIONS: usize = 16;

/// Which of `conds` hold in `ctx`: bit `i` for `conds[i]` (at most
/// [`MAX_CARD_EXT_CONDITIONS`] are read).
pub fn ext_signature(conds: &[WhenExpr], ctx: &EvalCtx) -> u16 {
    conds.iter().take(MAX_CARD_EXT_CONDITIONS).enumerate().fold(0u16, |sig, (i, c)| if c.eval(ctx) { sig | (1 << i) } else { sig })
}

/// A layout, read and checked.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutTree {
    pub target: LayoutTarget,
    pub root: LayoutNode,
}

impl LayoutTree {
    /// Features that an API 1 reader cannot parse. Check every branch, even
    /// if the current game or window would never take it.
    pub(crate) fn needs_api_2(&self) -> bool {
        let mut needs = self.target == LayoutTarget::Page;
        self.root.visit(&mut |node| {
            needs |= node.style().is_some_and(NodeStyle::uses_percentages);
            match node {
                LayoutNode::Tabs { tabs, .. } => needs |= tabs.iter().any(|t| t.style.uses_percentages()),
                LayoutNode::Button { .. } | LayoutNode::Meter { .. } => needs = true,
                LayoutNode::Text { template, font, lines, .. } => needs |= *template || *font != TextFont::Ui || lines.is_some(),
                LayoutNode::When { expr, .. } => {
                    expr.visit_vars(&mut |v| {
                        needs |= matches!(v, WhenVar::WindowHeight | WhenVar::PanelWidth | WhenVar::GameHasCover | WhenVar::Field(_))
                    });
                }
                LayoutNode::Widget { id, style } => {
                    needs |= style.title_size.is_some()
                        || matches!(id.as_str(), "game.play_stats" | "game.install_health" | "ext.region.toolbar" | "ext.region.footer")
                        || self.target == LayoutTarget::Drawer && matches!(id.as_str(), "game.media" | "game.links");
                }
                _ => {}
            }
        });
        needs
    }

    /// Keep themes that only place native widgets off the binding path.
    pub fn uses_values(&self) -> bool {
        let mut uses = false;
        self.root.visit(&mut |node| match node {
            LayoutNode::When { expr, .. } => expr.visit_vars(&mut |var| uses |= matches!(var, WhenVar::Field(_))),
            LayoutNode::Text { template: true, .. } | LayoutNode::Meter { .. } => uses = true,
            _ => {}
        });
        uses
    }

    /// Every widget it places, in any branch.
    pub fn widgets(&self) -> BTreeSet<&str> {
        let mut out = BTreeSet::new();
        self.root.visit(&mut |n| {
            if let LayoutNode::Widget { id, .. } = n {
                out.insert(id.as_str());
            }
        });
        out
    }

    /// The theme's pictures it shows (`theme:images/...`), each once.
    pub fn theme_images(&self) -> BTreeSet<&str> {
        let mut out = BTreeSet::new();
        self.root.visit(&mut |n| {
            if let LayoutNode::Image { source: ImageSourceSpec::Theme(rel), .. } = n {
                out.insert(rel.as_str());
            }
        });
        out
    }

    /// How many elements it has (tabs and conditions included).
    pub fn node_count(&self) -> usize {
        let mut n = 0;
        self.root.visit(&mut |node| {
            n += 1;
            if let LayoutNode::Tabs { tabs, .. } = node {
                n += tabs.len();
            }
        });
        n
    }

    /// What is drawn in `ctx` ([`LayoutNode::evaluate`]).
    pub fn evaluate(&self, ctx: &EvalCtx) -> LayoutNode {
        self.root.evaluate(ctx)
    }

    /// Bitmask of per-game boolean flags (`game.selected`, `game.installed`,
    /// `game.playing`, `game.favourite`, `game.has_cover`) read by any
    /// `<when>` in this layout.
    pub fn card_flag_mask(&self) -> u8 {
        let mut mask = 0u8;
        self.root.visit(&mut |node| {
            if let LayoutNode::When { expr, .. } = node {
                mask |= expr.card_flags();
            }
        });
        mask
    }

    /// Whether anything in it reads extension data (a `<when>` on `ext.*`, a
    /// `{ext.*}` text or a `$ext.*` colour).
    pub fn uses_ext_data(&self) -> bool {
        let mut used = false;
        self.root.visit(&mut |node| used |= node.reads_ext());
        used
    }

    /// The `<when>` expressions on extension values, each once, in the order
    /// written (every one: a card reads the first [`MAX_CARD_EXT_CONDITIONS`]).
    pub fn ext_conditions(&self) -> Vec<&WhenExpr> {
        let mut out: Vec<&WhenExpr> = Vec::new();
        self.root.visit(&mut |node| {
            if let LayoutNode::When { expr, .. } = node {
                if expr.reads_ext() && !out.contains(&expr) {
                    out.push(expr);
                }
            }
        });
        out
    }

    /// What is drawn in `ctx`, with each of `conds` holding as its bit of
    /// `sig` says ([`ext_signature`]) and every other `<when>` read in `ctx`.
    pub fn evaluate_with_signature(&self, ctx: &EvalCtx, conds: &[WhenExpr], sig: u16) -> LayoutNode {
        let conds = &conds[..conds.len().min(MAX_CARD_EXT_CONDITIONS)];
        self.root.evaluate_by(&|expr| match conds.iter().position(|c| c == expr) {
            Some(i) => sig & (1 << i) != 0,
            None => expr.eval(ctx),
        })
    }

    /// Whether this layout places the widget `id` somewhere.
    pub fn has_widget(&self, id: &str) -> bool {
        let mut found = false;
        self.root.visit(&mut |node| found |= matches!(node, LayoutNode::Widget { id: placed, .. } if placed == id));
        found
    }

    /// Whether any condition in this layout reads `var`.
    pub fn reads_var(&self, var: &WhenVar) -> bool {
        let mut found = false;
        self.root.visit(&mut |node| {
            if let LayoutNode::When { expr, .. } = node {
                expr.visit_vars(&mut |v| found |= v == var);
            }
        });
        found
    }

    /// Whether this layout references `game.logo` or `game.has_logo`.
    pub fn uses_logo(&self) -> bool {
        let mut used = false;
        self.root.visit(&mut |node| match node {
            LayoutNode::Widget { id, .. } if id == "game.logo" => used = true,
            LayoutNode::Image { source: ImageSourceSpec::GameLogo, .. } => used = true,
            LayoutNode::When { expr, .. } => expr.visit_vars(&mut |v| {
                if matches!(v, WhenVar::GameHasLogo) {
                    used = true;
                }
            }),
            _ => {}
        });
        used
    }
}
