use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::ui_state::ExtSlotPrefs;
use heronite_ext::manifest::WidgetTarget;
use heronite_themes::layout::{
    inject_ext_widgets, Align, ColorExpr, ColorVars, Dim, EvalCtx, ExtWidgetPlacement, ImageFit, ImageSourceSpec, Justify, LayoutNode,
    LayoutTarget, LayoutTree, NodeStyle, Paint, RadiusExpr, ShadowLevel, TabLabel, TabNode, WhenExpr, MAX_CARD_EXT_CONDITIONS,
};
use heronite_themes::{resolve_ext_templates, BaseScheme, ExtThemeData, ResolvedTheme};

use super::CollectionView;
use crate::theme;
use heronite_i18n::tr;

#[derive(Clone)]
pub(super) struct Drawn {
    pub theme: Arc<ResolvedTheme>,
    pub vars: ColorVars,
    pub scheme: BaseScheme,
    pub ext: Option<Arc<ExtThemeData>>,
}

impl Drawn {
    pub fn get() -> Option<Self> {
        let (theme, vars, scheme) = theme::pack::active_vars()?;
        Some(Self { vars, scheme, theme, ext: crate::services::extensions::theme_data(None) })
    }

    pub fn for_game(mut self, key: &str) -> Self {
        self.ext = crate::services::extensions::theme_data(Some(key));
        self
    }

    /// The theme's layout of `target`, if it has one.
    pub fn layout(&self, target: LayoutTarget) -> Option<Arc<LayoutTree>> {
        self.theme.layouts.get(target).cloned()
    }

    /// A layout's available width can change independently of the window.
    pub fn eval_ctx(&self, (window_width, window_height): (f32, f32), panel_width: f32) -> EvalCtx<'_> {
        EvalCtx { window_width, window_height, panel_width, ..self.theme.eval_ctx(self.scheme).with_ext(self.ext.as_deref()) }
    }
}

/// The theme's layout of `target` while one is drawn.
pub(super) fn layout_of(target: LayoutTarget) -> Option<(Drawn, Arc<LayoutTree>)> {
    let drawn = Drawn::get()?;
    let tree = drawn.layout(target)?;
    Some((drawn, tree))
}

pub(super) struct CardPlan {
    pub root: LayoutNode,
    pub contents: Contents,
    pub slots: HashMap<String, Slot>,
    pub radius: f32,
    pub cover_corners: (f32, bool),
    pub has_status_dot: bool,
    pub uses_values: bool,
}

/// The most plans kept at once: past it they are dropped and made again as
/// covers ask, so a layout with many conditions cannot grow the cache.
const MAX_CARD_PLANS: usize = 64;
/// The most games whose extension data and plan are kept at once: a grid
/// scrolled fast shows a few hundred covers.
const MAX_CARD_GAMES: usize = 1024;

/// What a card layout reads of the extensions, decided once per layout.
struct CardExt {
    /// The `<when>`s on extension values, evaluated with each cover's game's
    /// values ([`heronite_themes::layout::MAX_CARD_EXT_CONDITIONS`] at most).
    conds: Vec<WhenExpr>,
    /// The card flags those conditions read: only a change of these asks for
    /// a game's signature again.
    cond_flags: u8,
}

impl CardExt {
    fn of(tree: &LayoutTree) -> Self {
        let conds: Vec<WhenExpr> = tree.ext_conditions().into_iter().take(MAX_CARD_EXT_CONDITIONS).cloned().collect();
        let cond_flags = conds.iter().fold(0, |m, c| m | c.card_flags());
        Self { conds, cond_flags }
    }
}

/// A cover's game as a card layout that reads extension data sees it.
struct GameCard {
    /// Its extension data: the global part shared, its own values over it.
    data: Option<Arc<ExtThemeData>>,
    /// The card flags (masked) the signature and the plan are for.
    flags: u8,
    /// Which of the layout's extension conditions hold for it.
    sig: u16,
    plan: Arc<CardPlan>,
}

/// How often the cache did its work, for the tests.
#[cfg(test)]
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CardPlanCounts {
    /// Plans built.
    pub plans: usize,
    /// Games whose extension data was read.
    pub games: usize,
    /// Signatures evaluated.
    pub signatures: usize,
}

/// The card plans of the theme's `card.xml`: one per combination of the
/// card flags it reads and, when it reads extension data, of its conditions
/// on extension values that hold for the game.
#[derive(Default)]
pub(super) struct CardPlanCache {
    /// The theme's epoch, the extensions' global data epoch, the hidden
    /// parts' epoch, the scheme and the card geometry.
    key: Option<(u64, u64, u64, BaseScheme, u32, u32, u32, bool, u32)>,
    /// The extensions' game data epoch the games were read at.
    game_epoch: u64,
    drawn: Option<Drawn>,
    tree: Option<Arc<LayoutTree>>,
    flag_mask: u8,
    /// `Some` when the layout reads extension data: covers then read their game's.
    ext: Option<CardExt>,
    plans: HashMap<(u8, u16), Arc<CardPlan>>,
    games: HashMap<String, GameCard>,
    #[cfg(test)]
    counts: CardPlanCounts,
}

impl CardPlanCache {
    pub fn clear(&mut self) {
        self.key = None;
        self.drawn = None;
        self.tree = None;
        self.flag_mask = 0;
        self.ext = None;
        self.plans.clear();
        self.games.clear();
    }

    pub fn sync(&mut self, card_w: f32, viewport: (f32, f32), grid: bool, tile: f32) -> bool {
        let Some((drawn, tree)) = layout_of(LayoutTarget::Card) else {
            if self.key.is_some() {
                self.clear();
            }
            return false;
        };
        let (global_epoch, game_epoch) = crate::services::extensions::scope_epochs();
        let epochs = (theme::pack::epoch(), global_epoch, crate::ui::hidden_parts::epoch());
        self.sync_with(drawn, tree, epochs, game_epoch, card_w, viewport, grid, tile);
        true
    }

    /// [`Self::sync`] with what it reads given: `epochs` are the theme's, the
    /// extensions' global data's and the hidden parts'.
    #[allow(clippy::too_many_arguments, reason = "the layout, its epochs and the card geometry")]
    fn sync_with(
        &mut self,
        drawn: Drawn,
        tree: Arc<LayoutTree>,
        epochs: (u64, u64, u64),
        game_epoch: u64,
        card_w: f32,
        (vw, vh): (f32, f32),
        grid: bool,
        tile: f32,
    ) {
        let key = (epochs.0, epochs.1, epochs.2, drawn.scheme, card_w.to_bits(), vw.to_bits(), vh.to_bits(), grid, tile.to_bits());
        if self.key != Some(key) {
            self.key = Some(key);
            self.flag_mask = tree.card_flag_mask();
            // A layout that reads no extension data has one plan per flags, as
            // before, and no game is looked up.
            self.ext = tree.uses_ext_data().then(|| CardExt::of(&tree));
            self.drawn = Some(drawn);
            self.tree = Some(tree);
            self.plans.clear();
            self.games.clear();
            self.game_epoch = game_epoch;
        } else if self.game_epoch != game_epoch {
            // A game's values changed: its data and signature are read again;
            // the plans, made from signatures, stay.
            self.game_epoch = game_epoch;
            self.games.clear();
        }
    }

    /// The plan of the cover of `game_key`, with what its texts and colours read.
    #[allow(clippy::too_many_arguments, reason = "the game, the card geometry and the per-game layout flags")]
    pub fn plan(
        &mut self,
        game_key: &str,
        card_w: f32,
        viewport: (f32, f32),
        grid: bool,
        fallback_radius: f32,
        selected: bool,
        installed: bool,
        playing: bool,
        favourite: bool,
        has_cover: bool,
    ) -> Option<(Drawn, Arc<CardPlan>)> {
        let flags = u8::from(selected)
            | (u8::from(installed) << 1)
            | (u8::from(playing) << 2)
            | (u8::from(favourite) << 3)
            | (u8::from(has_cover) << 4);
        self.plan_with(game_key, card_w, viewport, grid, fallback_radius, flags, &crate::services::extensions::game_theme_data)
    }

    /// [`Self::plan`] with the card flags as bits and `game_data` giving a
    /// game's extension data from the global data.
    #[allow(clippy::too_many_arguments, reason = "the game, the card geometry and the per-game layout flags")]
    fn plan_with(
        &mut self,
        game_key: &str,
        card_w: f32,
        viewport: (f32, f32),
        grid: bool,
        fallback_radius: f32,
        raw_flags: u8,
        game_data: &dyn Fn(&Arc<ExtThemeData>, &str) -> Arc<ExtThemeData>,
    ) -> Option<(Drawn, Arc<CardPlan>)> {
        let drawn = self.drawn.as_ref()?;
        let flags = raw_flags & self.flag_mask;
        let Some(ext) = &self.ext else {
            let plan = self.build(flags, 0, card_w, viewport, grid, fallback_radius)?;
            return Some((self.drawn.as_ref()?.clone(), plan));
        };
        // A steady frame: one lookup.
        if let Some(g) = self.games.get(game_key).filter(|g| g.flags == flags) {
            return Some((Drawn { ext: g.data.clone(), ..drawn.clone() }, g.plan.clone()));
        }
        let (data, sig) = match self.games.get(game_key) {
            Some(g) if (g.flags ^ flags) & ext.cond_flags == 0 => (g.data.clone(), g.sig),
            known => {
                let data = match known {
                    Some(g) => g.data.clone(),
                    None => {
                        #[cfg(test)]
                        {
                            self.counts.games += 1;
                        }
                        drawn.ext.as_ref().map(|global| game_data(global, game_key))
                    }
                };
                let ctx = card_ctx(drawn, viewport, card_w, grid, flags).with_ext(data.as_deref());
                let sig = heronite_themes::layout::ext_signature(&ext.conds, &ctx);
                #[cfg(test)]
                {
                    self.counts.signatures += 1;
                }
                (data, sig)
            }
        };
        let plan = self.build(flags, sig, card_w, viewport, grid, fallback_radius)?;
        if self.games.len() >= MAX_CARD_GAMES && !self.games.contains_key(game_key) {
            self.games.clear();
        }
        self.games.insert(game_key.to_owned(), GameCard { data: data.clone(), flags, sig, plan: plan.clone() });
        Some((Drawn { ext: data, ..self.drawn.as_ref()?.clone() }, plan))
    }

    /// The plan for `flags` and the signature `sig`, built when there is none.
    fn build(&mut self, flags: u8, sig: u16, card_w: f32, viewport: (f32, f32), grid: bool, fallback_radius: f32) -> Option<Arc<CardPlan>> {
        if let Some(plan) = self.plans.get(&(flags, sig)) {
            return Some(plan.clone());
        }
        let drawn = self.drawn.as_ref()?;
        let tree = self.tree.as_ref()?;
        // The extensions' global values; the conditions on them that a cover
        // reads for its game are the signature's.
        let ctx = card_ctx(drawn, viewport, card_w, grid, flags);
        let root = match &self.ext {
            Some(ext) => tree.evaluate_with_signature(&ctx, &ext.conds, sig),
            None => tree.evaluate(&ctx),
        };
        let no_tabs = HashMap::new();
        let mut contents = collect(&root, LayoutTarget::Card, &no_tabs);
        // A hidden part is not built (and the status dot not looked up).
        contents.widgets.retain(|w| !crate::ui::hidden_parts::widget_hidden(w));
        let slots = measure(&root, card_w, LayoutTarget::Card, &no_tabs);
        // `$tile` in a card is the covers' corners of Settings → Appearance
        // (`fallback_radius`), so a theme's cards follow Square / Soft / Round.
        let radius = tree
            .root
            .style()
            .and_then(|st| st.radius)
            .map_or(fallback_radius, |rad| card_radius(&drawn.theme, rad, fallback_radius).min(64.));
        let cover_corners = cover_corners_of(&root, &drawn.theme, fallback_radius);
        let has_status_dot = contents.has("card.status_dot");
        let plan = Arc::new(CardPlan { root, contents, slots, radius, cover_corners, has_status_dot, uses_values: tree.uses_values() });
        if self.plans.len() >= MAX_CARD_PLANS {
            self.plans.clear();
        }
        self.plans.insert((flags, sig), plan.clone());
        #[cfg(test)]
        {
            self.counts.plans += 1;
        }
        Some(plan)
    }
}

/// What a card's `<when>` reads for the (masked) card `flags`, with the
/// extensions' global values.
fn card_ctx(drawn: &Drawn, viewport: (f32, f32), card_w: f32, grid: bool, flags: u8) -> EvalCtx<'_> {
    let mut ctx = drawn.eval_ctx(viewport, card_w);
    ctx.is_grid = grid;
    ctx.game_selected = (flags & (1 << 0)) != 0;
    ctx.game_installed = (flags & (1 << 1)) != 0;
    ctx.game_playing = (flags & (1 << 2)) != 0;
    ctx.game_favourite = (flags & (1 << 3)) != 0;
    ctx.game_has_cover = (flags & (1 << 4)) != 0;
    ctx
}

fn card_radius(theme: &ResolvedTheme, rad: RadiusExpr, tile: f32) -> f32 {
    match rad {
        RadiusExpr::Tile => tile,
        RadiusExpr::Full => 9999.,
        other => theme.radius_px(other),
    }
}

pub(super) fn cover_corners_of(root: &LayoutNode, theme: &ResolvedTheme, tile: f32) -> (f32, bool) {
    fn walk<'a>(node: &'a LayoutNode, path: &mut Vec<&'a LayoutNode>) -> bool {
        path.push(node);
        if matches!(node, LayoutNode::Widget { id, .. } if id == "card.cover") {
            return true;
        }
        let mut found = false;
        node.for_each_child(&mut |c| {
            if !found && walk(c, path) {
                found = true;
            }
        });
        if !found {
            path.pop();
        }
        found
    }
    let mut path = Vec::new();
    if !walk(root, &mut path) {
        return (0., false);
    }
    let ancestors = &path[..path.len() - 1];
    let Some(r_idx) = ancestors.iter().rposition(|n| n.style().and_then(|s| s.radius).is_some()) else {
        return (0., false);
    };
    let mut border_inset = 0.0_f32;
    for n in &ancestors[r_idx..] {
        if let Some(st) = n.style() {
            let p = st.padding_edges();
            if p.left > 0. || p.right > 0. || p.top > 0. {
                return (0., false);
            }
            let b = st.border_edges();
            border_inset += b.left.max(b.right).max(b.top);
        }
    }
    let raw_r = ancestors[r_idx].style().and_then(|s| s.radius).map_or(0., |rad| match rad {
        RadiusExpr::Full => 9999.,
        other => card_radius(theme, other, tile).clamp(0., 64.),
    });
    let r = (raw_r - border_inset).max(0.);
    let top_only = if let LayoutNode::Col { children, .. } = ancestors[r_idx] {
        let next_in_path = path[r_idx + 1];
        children
            .iter()
            .position(|c| std::ptr::eq(c, next_in_path))
            .is_some_and(|idx| children[idx + 1..].iter().any(|sib| !sib.style().is_some_and(NodeStyle::is_positioned)))
    } else {
        false
    };
    (r, top_only)
}

pub(super) fn tabs_key(target: LayoutTarget, tabs: &[TabNode]) -> String {
    let ids: Vec<&str> = tabs.iter().map(|t| t.id.as_str()).collect();
    format!("{}:{}", target.as_str(), ids.join(","))
}

fn tab_has_content(tab: &TabNode, avail: Option<&HashSet<String>>) -> bool {
    let Some(avail) = avail else {
        return true;
    };
    let mut has_widget = false;
    let mut has_available = false;
    let mut has_non_widget = false;
    for c in &tab.children {
        c.visit(&mut |n| match n {
            LayoutNode::Widget { id, .. } => {
                has_widget = true;
                if avail.contains(id) && !crate::ui::hidden_parts::widget_hidden(id) {
                    has_available = true;
                }
            }
            LayoutNode::Text { .. } | LayoutNode::Button { .. } | LayoutNode::Meter { .. } | LayoutNode::Image { .. } => {
                has_non_widget = true
            }
            _ => {}
        });
    }
    !has_widget || has_available || has_non_widget
}

fn open_tab<'a>(
    target: LayoutTarget,
    default_tab: &str,
    tabs: &'a [TabNode],
    picked: &HashMap<String, String>,
    avail: Option<&HashSet<String>>,
) -> Option<&'a TabNode> {
    let pool: Vec<&TabNode> = tabs.iter().filter(|t| tab_has_content(t, avail)).collect();
    let wanted = picked.get(&tabs_key(target, tabs)).map(String::as_str).unwrap_or(default_tab);
    pool.iter()
        .copied()
        .find(|t| t.id == wanted)
        .or_else(|| pool.iter().copied().find(|t| t.id == default_tab))
        .or_else(|| pool.first().copied())
}

pub(super) fn find_tab_for_widget(node: &LayoutNode, target: LayoutTarget, widget_id: &str) -> Option<(String, String)> {
    let mut found = None;
    node.visit(&mut |n| {
        if found.is_some() {
            return;
        }
        if let LayoutNode::Tabs { tabs, .. } = n {
            for tab in tabs {
                if tab.children.iter().any(|c| places(c, widget_id)) {
                    found = Some((tabs_key(target, tabs), tab.id.clone()));
                    return;
                }
            }
        }
    });
    found
}

/// What an evaluated tree shows.
#[derive(Default, Debug)]
pub(super) struct Contents {
    /// Widget ids, each once, in the order met.
    pub widgets: Vec<String>,
    pub images: Vec<ImageSourceSpec>,
}

impl Contents {
    /// The package must provide both panels, though tabs and conditions
    /// can show just one at a time. Preserve access to navigation and search.
    pub fn usable_shell(&self) -> bool {
        (self.has("header.bar") || (self.has("nav.menu_button") && self.has("search.box")))
            && (self.has("library.body") || self.has("library.panel") || self.has("focus.panel"))
    }

    pub fn has(&self, id: &str) -> bool {
        self.widgets.iter().any(|w| w == id)
    }
}

pub(super) fn collect(node: &LayoutNode, target: LayoutTarget, tabs: &HashMap<String, String>) -> Contents {
    collect_with(node, target, tabs, None)
}

/// Like [`collect`], skipping `<tabs>` whose widgets are all absent in `avail`.
pub(super) fn collect_with(
    node: &LayoutNode,
    target: LayoutTarget,
    tabs: &HashMap<String, String>,
    avail: Option<&HashSet<String>>,
) -> Contents {
    let mut out = Contents::default();
    let mut seen = HashSet::new();
    collect_into(node, target, tabs, avail, &mut out, &mut seen);
    if seen.contains("game.hero_banner") && !out.images.contains(&ImageSourceSpec::GameHero) {
        out.images.push(ImageSourceSpec::GameHero);
    }
    out
}

fn collect_into(
    node: &LayoutNode,
    target: LayoutTarget,
    tabs: &HashMap<String, String>,
    avail: Option<&HashSet<String>>,
    out: &mut Contents,
    seen: &mut HashSet<String>,
) {
    match node {
        LayoutNode::Widget { id, .. } => {
            if seen.insert(id.clone()) {
                out.widgets.push(id.clone());
            }
        }
        LayoutNode::Image { source, .. } => {
            if !out.images.contains(source) {
                out.images.push(source.clone());
            }
        }
        LayoutNode::Tabs { default_tab, tabs: list, .. } => {
            if let Some(tab) = open_tab(target, default_tab, list, tabs, avail) {
                for c in &tab.children {
                    collect_into(c, target, tabs, avail, out, seen);
                }
            }
        }
        other => {
            other.for_each_child(&mut |c| collect_into(c, target, tabs, avail, out, seen));
        }
    }
}

/// Whether `node` places the widget `id`, in any branch.
fn places(node: &LayoutNode, id: &str) -> bool {
    let mut found = false;
    node.visit(&mut |n| {
        if let LayoutNode::Widget { id: w, .. } = n {
            found |= w == id;
        }
    });
    found
}

fn children_mut(node: &mut LayoutNode) -> Vec<&mut LayoutNode> {
    match node {
        LayoutNode::Row { children, .. }
        | LayoutNode::Col { children, .. }
        | LayoutNode::Stack { children, .. }
        | LayoutNode::Scroll { children, .. }
        | LayoutNode::Glass { children, .. }
        | LayoutNode::Panel { children, .. }
        | LayoutNode::When { children, .. } => children.iter_mut().collect(),
        LayoutNode::Split { first, second, .. } => vec![first.as_mut(), second.as_mut()],
        LayoutNode::Tabs { tabs, .. } => tabs.iter_mut().flat_map(|t| t.children.iter_mut()).collect(),
        LayoutNode::Spacer { .. }
        | LayoutNode::Divider { .. }
        | LayoutNode::Widget { .. }
        | LayoutNode::Image { .. }
        | LayoutNode::Button { .. }
        | LayoutNode::Meter { .. }
        | LayoutNode::Text { .. } => Vec::new(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LibraryColumn {
    /// The theme's width: the default.
    pub base: f32,
    /// The narrowest it goes: the theme's `min-w`, at most `base`.
    pub min: f32,
    /// The width drawn: the user's (dragged), else `base`.
    pub w: f32,
    /// The library comes first, so its right edge is the one dragged.
    pub right: bool,
}

fn style_mut(node: &mut LayoutNode) -> Option<&mut NodeStyle> {
    match node {
        LayoutNode::Row { style, .. }
        | LayoutNode::Col { style, .. }
        | LayoutNode::Stack { style, .. }
        | LayoutNode::Scroll { style, .. }
        | LayoutNode::Split { style, .. }
        | LayoutNode::Tabs { style, .. }
        | LayoutNode::Glass { style, .. }
        | LayoutNode::Panel { style, .. }
        | LayoutNode::Widget { style, .. } => Some(style),
        _ => None,
    }
}

pub(super) fn size_library_column(root: &mut LayoutNode, wanted: Option<f32>, max: f32) -> Option<LibraryColumn> {
    fn find(node: &mut LayoutNode) -> Option<(&mut LayoutNode, bool)> {
        if !(places(node, "library.panel") && places(node, "focus.panel")) {
            return None;
        }
        if let LayoutNode::Split { first, second, .. } = node {
            return Some(if places(first, "library.panel") { (first.as_mut(), true) } else { (second.as_mut(), false) });
        }
        children_mut(node).into_iter().find_map(find)
    }
    let (column, right) = find(root)?;
    let style = style_mut(column)?;
    let Some(Dim::Px(base)) = style.width else { return None };
    let min = match style.min_w {
        Some(Dim::Px(m)) => m.min(base),
        _ => base,
    };
    let w = wanted.map_or(base, |w| w.min(max.max(base)).max(min));
    style.width = Some(Dim::Px(w));
    // The user's width wins over the theme's bounds.
    style.min_w = None;
    style.max_w = None;
    Some(LibraryColumn { base, min, w, right })
}

pub(super) fn grid_body(root: &mut LayoutNode) {
    fn body_style(style: Option<&NodeStyle>) -> NodeStyle {
        let s = style.cloned().unwrap_or_default();
        NodeStyle { flex: s.flex.or(Some(1.)), width: s.width, height: s.height, min_h: s.min_h, max_h: s.max_h, ..NodeStyle::default() }
    }
    fn walk(node: &mut LayoutNode) -> bool {
        if !(places(node, "library.panel") && places(node, "focus.panel")) {
            return false;
        }
        for c in children_mut(node) {
            if walk(c) {
                return true;
            }
        }
        let style = body_style(node.style());
        *node = LayoutNode::Widget { id: "library.body".into(), style };
        true
    }
    if walk(root) {
        return;
    }
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if let LayoutNode::Widget { id, .. } = node {
            if id == "library.panel" {
                *id = "library.body".into();
            }
            continue;
        }
        stack.extend(children_mut(node));
    }
}

/// The room a widget gets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Slot {
    /// Its width, logical px (a guess: the layout is the engine's).
    pub w: f32,
    pub title_size: Option<f32>,
    pub inline: bool,
    pub placed: bool,
    pub styled_box: bool,
    /// It sits inside a `<glass>` ancestor (e.g. Frosted Glass's glass library rail).
    pub in_glass: bool,
}

impl Slot {
    pub fn width_or(&self, max: f32) -> f32 {
        if self.inline {
            self.w.min(max)
        } else {
            self.w
        }
    }
}

/// The width each widget of `node` (evaluated) gets in `width` px.
pub(super) fn measure(node: &LayoutNode, width: f32, target: LayoutTarget, tabs: &HashMap<String, String>) -> HashMap<String, Slot> {
    measure_with(node, width, target, tabs, None)
}

/// Like [`measure`], resolving `<tabs>` against `avail`.
pub(super) fn measure_with(
    node: &LayoutNode,
    width: f32,
    target: LayoutTarget,
    tabs: &HashMap<String, String>,
    avail: Option<&HashSet<String>>,
) -> HashMap<String, Slot> {
    let mut out = HashMap::new();
    measure_into(node, width.max(0.), Flow::default(), target, tabs, avail, &mut out);
    out
}

/// What [`measure_into`] knows of a node's place.
#[derive(Clone, Copy, Default)]
struct Flow {
    /// A row may offer less than the parent's width. Percentages still refer to the parent.
    parent_width: Option<f32>,
    inline: bool,
    placed: bool,
    in_glass: bool,
}

/// The native page or library inside a tab needs a bounded viewport for
/// scrolling. Let its body share the space below the tab bar. A tab with
/// its own sizing or a content-sized group keeps the author's layout.
fn fill_tab_body(target: LayoutTarget, group: &NodeStyle, tab: &NodeStyle) -> bool {
    matches!(target, LayoutTarget::Page | LayoutTarget::Shell)
        && (group.flex.is_some_and(|flex| flex > 0.) || group.height.is_some() || height_from_layout(group))
        && tab.flex.is_none()
        && tab.height.is_none()
        && !tab.is_positioned()
}

fn height_from_layout(style: &NodeStyle) -> bool {
    let [top, _, bottom, _] = style.position();
    // A percentage against an auto-height parent resolves to auto.
    matches!(style.height, Some(Dim::Px(_))) || (top.is_some() && bottom.is_some())
}

/// The banner uses the same frame and crop as a hero picture. Keep the
/// height of the old pre-cropped banner even when the source is a poster.
fn hero_banner_style(style: &NodeStyle, has_hero: bool) -> NodeStyle {
    let mut style = style.clone();
    if style.height.is_none() && !height_from_layout(&style) {
        style.height = Some(Dim::Px(if has_hero { BANNER_H } else { 120. }));
    }
    if style.width.is_none() && !style.is_positioned() {
        style.width = Some(Dim::Full);
    }
    style
}

fn has_box_chrome(style: &NodeStyle) -> bool {
    let p = style.padding_edges();
    let b = style.border_edges();
    style.bg.is_some()
        || p.top > 0.
        || p.right > 0.
        || p.bottom > 0.
        || p.left > 0.
        || b.top > 0.
        || b.right > 0.
        || b.bottom > 0.
        || b.left > 0.
}

/// The width `style` gives a box offered `avail` px.
fn own_width(style: &NodeStyle, avail: f32, parent: f32) -> f32 {
    let resolve = |dim: Dim| match dim {
        Dim::Px(n) => Some(n),
        Dim::Fraction(f) => Some(f * parent),
        Dim::Full => None,
    };
    let mut w = avail;
    let [_, right, _, left] = style.position();
    if style.is_positioned() {
        w = (avail - left.unwrap_or(0.) - right.unwrap_or(0.)).max(0.);
    }
    if let Some(v) = style.width.and_then(resolve) {
        w = v;
    }
    if let Some(v) = style.max_w.and_then(resolve) {
        w = w.min(v);
    }
    if let Some(v) = style.min_w.and_then(resolve) {
        w = w.max(v);
    }
    w.max(0.)
}

/// The width inside `style`'s padding and borders.
fn inner_width(style: &NodeStyle, w: f32) -> f32 {
    let (p, b) = (style.padding_edges(), style.border_edges());
    (w - p.left - p.right - b.left - b.right).max(0.)
}

fn measure_into(
    node: &LayoutNode,
    avail: f32,
    flow: Flow,
    target: LayoutTarget,
    tabs: &HashMap<String, String>,
    avail_widgets: Option<&HashSet<String>>,
    out: &mut HashMap<String, Slot>,
) {
    let Some(style) = node.style() else {
        // `<spacer>` (nothing in it) and `<when>` (gone once evaluated).
        node.for_each_child(&mut |c| measure_into(c, avail, flow, target, tabs, avail_widgets, out));
        return;
    };
    let w = own_width(style, avail, flow.parent_width.unwrap_or(avail));
    let positioned = style.is_positioned();
    let glass = matches!(node, LayoutNode::Glass { .. });
    let flow =
        Flow { parent_width: None, inline: flow.inline || positioned, placed: flow.placed || positioned, in_glass: flow.in_glass || glass };
    let inner = inner_width(style, w);
    // Explicit borders override the glass surface's default on every edge.
    let inner = if glass && style.border_edges() == Default::default() { crate::ui::glass::panel_inner_width(inner) } else { inner };
    match node {
        LayoutNode::Widget { id, .. } => {
            out.entry(id.clone()).or_insert(Slot {
                w: inner,
                title_size: style.title_size,
                inline: flow.inline,
                placed: flow.placed,
                styled_box: has_box_chrome(style),
                in_glass: flow.in_glass,
            });
        }
        LayoutNode::Row { children, .. } => measure_row(children.iter().collect(), style, inner, flow, target, tabs, avail_widgets, out),
        LayoutNode::Split { first, second, .. } => measure_row(vec![first, second], style, inner, flow, target, tabs, avail_widgets, out),
        LayoutNode::Tabs { default_tab, tabs: list, .. } => {
            if let Some(tab) = open_tab(target, default_tab, list, tabs, avail_widgets) {
                let inner = inner_width(&tab.style, inner);
                for c in &tab.children {
                    measure_into(c, inner, Flow { inline: false, ..flow }, target, tabs, avail_widgets, out);
                }
            }
        }
        // Columns and scrolls give their children their whole inner width;
        // stacks, glass and panels too, sized by them when in a row.
        other => {
            let column = matches!(other, LayoutNode::Col { .. } | LayoutNode::Scroll { .. });
            let child_flow = Flow { inline: flow.inline && !column, ..flow };
            other.for_each_child(&mut |c| measure_into(c, inner, child_flow, target, tabs, avail_widgets, out));
        }
    }
}

#[allow(clippy::too_many_arguments, reason = "layout pass context carried down measure_into")]
fn measure_row(
    children: Vec<&LayoutNode>,
    style: &NodeStyle,
    inner: f32,
    flow: Flow,
    target: LayoutTarget,
    tabs: &HashMap<String, String>,
    avail_widgets: Option<&HashSet<String>>,
    out: &mut HashMap<String, Slot>,
) {
    let in_flow: Vec<&LayoutNode> = children.iter().copied().filter(|c| !c.style().is_some_and(NodeStyle::is_positioned)).collect();
    let gaps = style.gap.unwrap_or(0.) * in_flow.len().saturating_sub(1) as f32;
    let fixed: f32 = in_flow.iter().filter_map(|c| fixed_width(c, inner)).sum();
    let grow: f32 = in_flow.iter().filter(|c| fixed_width(c, inner).is_none()).filter_map(|c| flex_of(c)).sum();
    let rest = (inner - fixed - gaps).max(0.);
    for c in children {
        let positioned = c.style().is_some_and(NodeStyle::is_positioned);
        let w = match (positioned, fixed_width(c, inner), flex_of(c)) {
            (true, _, _) => inner,
            (false, Some(w), _) => w,
            (false, None, Some(f)) if grow > 0. => rest * f / grow,
            _ => rest,
        };
        // A child sized by its content in a row picks its own width.
        let inline = positioned || (fixed_width(c, inner).is_none() && flex_of(c).is_none());
        measure_into(c, w, Flow { inline, parent_width: Some(inner), ..flow }, target, tabs, avail_widgets, out);
    }
}

fn fixed_width(node: &LayoutNode, parent: f32) -> Option<f32> {
    let s = node.style()?;
    match s.width? {
        Dim::Px(_) | Dim::Fraction(_) => Some(own_width(s, parent, parent)),
        Dim::Full => None,
    }
}

fn flex_of(node: &LayoutNode) -> Option<f32> {
    match node {
        LayoutNode::Spacer { flex } => Some(*flex),
        other => other.style()?.flex.filter(|f| *f > 0.),
    }
}

/// The colour of `c` with the theme's colours (and the extensions' for `$ext.*`).
pub(super) fn solid(c: &ColorExpr, vars: &ColorVars, ext: Option<&ExtThemeData>) -> Hsla {
    theme::rgba8_to_hsla(c.solid_with_ext(vars, ext))
}

fn is_ext_widget(id: &str) -> bool {
    id.starts_with("ext:") || id.starts_with("ext.")
}

/// Whether the view of `target` builds the extensions' widgets it shows
/// (`build_ext_widgets`), so that a placed one it did not build stays out.
fn builds_ext_widgets(target: LayoutTarget) -> bool {
    matches!(target, LayoutTarget::Focus | LayoutTarget::Drawer)
}

pub(super) fn inject_ext_widgets_for(
    root: &mut LayoutNode,
    target: LayoutTarget,
    theme: &ResolvedTheme,
    ext_slots: Option<&BTreeMap<String, ExtSlotPrefs>>,
) -> Vec<String> {
    let want = match target {
        LayoutTarget::Focus => WidgetTarget::Focus,
        LayoutTarget::Drawer => WidgetTarget::Drawer,
        LayoutTarget::Shell => WidgetTarget::Shell,
        LayoutTarget::Card | LayoutTarget::Page => return Vec::new(),
    };
    let region = match target {
        LayoutTarget::Focus => "focus_panels",
        LayoutTarget::Drawer => "drawer_panels",
        LayoutTarget::Shell => "header_actions",
        LayoutTarget::Card | LayoutTarget::Page => return Vec::new(),
    };
    let mut slot_key = "";
    let mut placements: Vec<ExtWidgetPlacement> = Vec::new();
    for m in crate::ui::hui::cached_manifests() {
        for w in &m.contributes.widgets {
            // A replacement occupies a native panel or an explicit widget.
            // Never append a second copy in a region or at the end.
            if w.replaces.is_some() || !w.targets.contains(&want) {
                continue;
            }
            let (slot, full_id) = crate::ui::hui::contribution_slot(crate::ui::hui::Contribution::Widget(want), &m.id, &w.id);
            slot_key = slot;
            if ext_slots.and_then(|m| m.get(slot)).is_some_and(|p| p.hidden.iter().any(|h| h == &full_id)) {
                continue;
            }
            placements.push(ExtWidgetPlacement { id: full_id, region: region.to_owned(), default_anchor: w.default_anchor.clone() });
        }
    }
    let prefs = ext_slots.and_then(|m| m.get(slot_key));
    if let Some(p) = prefs.filter(|p| !p.order.is_empty()) {
        placements.sort_by_key(|w| p.order.iter().position(|o| o == &w.id).unwrap_or(usize::MAX));
    }
    if placements.is_empty() {
        return Vec::new();
    }
    let ids: Vec<String> = placements.iter().map(|p| p.id.clone()).collect();
    let mut list = vec![std::mem::replace(root, LayoutNode::Spacer { flex: 0. })];
    inject_ext_widgets(&mut list, target, &placements, theme.extensions.auto_place);
    *root = if list.len() == 1 { list.pop().unwrap() } else { LayoutNode::Col { style: NodeStyle::default(), children: list } };
    ids
}

pub(super) fn render_card_ext_badges(game_key: &str) -> Option<AnyElement> {
    let badges: Vec<_> = crate::ui::hui::cached_snapshot()
        .card_badges(game_key)
        .into_iter()
        .filter(|b| {
            let (slot, item) = crate::ui::hui::contribution_slot(crate::ui::hui::Contribution::CardBadge, &b.ext_id, &b.key);
            !crate::ui::hui::slots::is_hidden(slot, &item)
        })
        .collect();
    if badges.is_empty() {
        return None;
    }
    let row = div().flex().flex_wrap().items_center().gap(px(4.)).min_w_0().children(
        badges.into_iter().take(heronite_ext::data_store::MAX_CARD_BADGES_PER_GAME).map(|b| {
            let tone = crate::ui::hui::badge_tone(b.tone);
            let (fg, bg, border) = crate::ui::hui::tone_colors(tone);
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(3.))
                .px(px(6.))
                .py(px(2.))
                .rounded(px(4.))
                .bg(bg)
                .border_1()
                .border_color(border)
                .text_size(px(10.5))
                .font_weight(theme::W_BOLD)
                .text_color(fg)
                .children(b.icon.as_deref().map(|ic| crate::ui::icon(crate::ui::hui::ext_icon(ic), px(11.), fg)))
                .child(div().max_w(px(96.)).truncate().child(b.text))
        }),
    );
    Some(row.into_any_element())
}

pub(super) fn card_ext_badges_overlay(game_key: &str) -> Option<AnyElement> {
    let row = render_card_ext_badges(game_key)?;
    Some(div().absolute().top(px(6.)).right(px(6.)).max_w_full().flex().justify_end().child(row).into_any_element())
}

/// A legacy static placement can show published rows only while the
/// extension still has a visible desktop placement. Live bars and panel
/// replacements keep their own scopes and must never leak into this path.
fn cached_placement(ext_id: &str, spec: &heronite_ext::manifest::Widget, hidden: impl Fn(&str, &str) -> bool) -> bool {
    use crate::ui::hui::{contribution_slot, Contribution};
    use heronite_ext::manifest::WidgetTarget;
    spec.replaces.is_none()
        && spec.targets.iter().any(|&target| {
            if target.is_desktop_bar() || target == WidgetTarget::Console {
                return false;
            }
            let (slot, id) = contribution_slot(Contribution::Widget(target), ext_id, &spec.id);
            !hidden(slot, &id)
        })
}

fn render_cached_ext_widget(widget_id: &str, ext: Option<&ExtThemeData>) -> Option<super::grid::ExtWidgetPart> {
    let (ext_id, widget_name) = heronite_themes::layout::parse_ext_widget_id(widget_id)?;
    let manifest = crate::ui::hui::cached_manifests().into_iter().find(|m| m.id == ext_id)?;
    let spec = manifest.contributes.widgets.iter().find(|w| w.id == widget_name)?;
    if !cached_placement(ext_id, spec, crate::ui::hui::slots::is_hidden) {
        return None;
    }
    let title = spec.label.clone().unwrap_or_else(|| manifest.name.clone()).into();
    let body = super::grid::ext_data_rows(ext_id, ext)?;
    Some(super::grid::ExtWidgetPart { title, source: None, body, actions: Vec::new() })
}

/// Turns `when`-free layout nodes into elements.
pub(super) struct Renderer<'a> {
    pub theme: &'a ResolvedTheme,
    pub vars: ColorVars,
    pub target: LayoutTarget,
    /// The open tab of each `<tabs>` (see [`tabs_key`]).
    pub tabs: &'a HashMap<String, String>,
    /// A tab was clicked: its `<tabs>` key and the tab's id.
    pub on_tab: Option<Rc<dyn Fn(String, String, &mut Window, &mut App)>>,
    pub on_action: Option<super::theme_controls::OnAction>,
    pub values: Option<&'a heronite_themes::layout::Values>,
    pub scroll: Option<(ScrollHandle, Rc<dyn Fn(&mut Window, &mut App)>)>,
    /// What the view drew for each widget; each is placed once.
    pub widgets: HashMap<&'a str, AnyElement>,
    pub images: HashMap<ImageSourceSpec, ImageSource>,
    pub cover_aspect: f32,
    /// The shape that a hero picture supplied to auto-height layouts
    /// before themes could crop the same texture into different frames.
    hero_aspect: Option<f32>,
    pub id_prefix: SharedString,
    pub available_widgets: Option<HashSet<String>>,
    next_id: usize,
    scroll_bound: bool,
    clip_radius: Option<f32>,
    /// What `$tile` is instead of the theme's (a card: the Appearance corners).
    pub tile_radius: Option<f32>,
    pub library_edge: Option<(AnyElement, LibraryColumn)>,
    /// What `$ext.*` colours and `{ext.*}` texts read.
    pub ext: Option<Arc<ExtThemeData>>,
    pub ext_widgets: HashMap<String, super::grid::ExtWidgetPart>,
}

impl<'a> Renderer<'a> {
    pub fn new(drawn: &'a Drawn, target: LayoutTarget, tabs: &'a HashMap<String, String>) -> Self {
        Self {
            theme: &drawn.theme,
            vars: drawn.vars,
            target,
            tabs,
            on_tab: None,
            on_action: None,
            values: None,
            scroll: None,
            widgets: HashMap::new(),
            images: HashMap::new(),
            cover_aspect: 1.5,
            hero_aspect: None,
            id_prefix: SharedString::default(),
            available_widgets: None,
            next_id: 0,
            scroll_bound: false,
            clip_radius: None,
            tile_radius: None,
            library_edge: None,
            ext: drawn.ext.clone(),
            ext_widgets: HashMap::new(),
        }
    }

    pub fn game_art(&mut self, cover_aspect: f32, panel_width: f32, has_hero: bool) {
        self.cover_aspect = cover_aspect;
        self.hero_aspect = has_hero.then(|| super::render_focus::stepped(panel_width) / BANNER_H);
    }

    fn id(&mut self, kind: &str) -> ElementId {
        self.next_id += 1;
        ElementId::Name(format!("tl-{}-{}-{kind}{}", self.target.as_str(), self.id_prefix, self.next_id).into())
    }

    /// `node` (evaluated, see [`LayoutTree::evaluate`]) as an element.
    pub fn render(&mut self, node: &LayoutNode) -> AnyElement {
        self.render_opt(node).unwrap_or_else(|| div().into_any_element())
    }

    fn render_opt(&mut self, node: &LayoutNode) -> Option<AnyElement> {
        let prev_clip = self.clip_radius;
        let next_clip = node.style().and_then(|s| {
            let p = s.padding_edges();
            if p.top > 0. || p.right > 0. || p.bottom > 0. || p.left > 0. {
                None
            } else if s.clip == Some(true) {
                s.radius.map(|r| self.radius_px(r))
            } else {
                None
            }
        });
        // Clip radius only applies to direct full-bleed / inset-0 children of
        // the clipped rounded container; it never leaks across nested boxes.
        self.clip_radius = next_clip;
        let result = self.render_node(node, prev_clip);
        self.clip_radius = prev_clip;
        result
    }

    fn is_inset_fill(style: &NodeStyle) -> bool {
        let [t, r, b, l] = style.position();
        matches!((t, r, b, l), (Some(0.), Some(0.), Some(0.), Some(0.)))
    }

    fn render_node(&mut self, node: &LayoutNode, parent_clip: Option<f32>) -> Option<AnyElement> {
        match node {
            LayoutNode::Row { style, children } => {
                let kids = self.render_children(children);
                if kids.is_empty() && !has_box_chrome(style) && !children.is_empty() {
                    return None;
                }
                Some(self.styled(div().flex().flex_row().min_w_0(), style).children(kids).into_any_element())
            }
            LayoutNode::Col { style, children } => {
                let kids = self.render_children(children);
                if kids.is_empty() && !has_box_chrome(style) && !children.is_empty() {
                    return None;
                }
                Some(self.styled(div().flex().flex_col().min_w_0(), style).children(kids).into_any_element())
            }
            LayoutNode::Stack { style, children } => {
                let kids = self.render_children(children);
                if kids.is_empty() && !has_box_chrome(style) && !children.is_empty() {
                    return None;
                }
                Some(self.styled(div().relative().flex().flex_col().min_w_0(), style).children(kids).into_any_element())
            }
            LayoutNode::Panel { style, children } => {
                let kids = self.render_children(children);
                let inherited = (Self::is_inset_fill(style) && style.radius.is_none()).then_some(parent_clip).flatten();
                let d = self.styled_with_radius(div().flex().flex_col().min_w_0(), style, inherited);
                Some(d.children(kids).into_any_element())
            }
            LayoutNode::Glass { style, children } => {
                let kids = self.render_children(children);
                // A glass pane around a set of unavailable tabs would leave
                // its border and padding floating over an otherwise empty area.
                if kids.is_empty() && !children.is_empty() && style.height.is_none() && style.min_h.is_none() {
                    return None;
                }
                let r = style.radius.map_or(theme::r_card(), |r| self.radius_px(r));
                let glass = crate::ui::glass::glass_panel_px(r, self.theme.glass.layout_opacity).flex().flex_col().min_w_0();
                // Its own border unless the layout gives one.
                Some(self.styled(glass, style).children(kids).into_any_element())
            }
            LayoutNode::Scroll { style, children } => Some(self.render_scroll(style, children)),
            LayoutNode::Split { style, first, second } => {
                let a = self.render_opt(first);
                let b = self.render_opt(second);
                let edge = if places(node, "library.panel") && places(node, "focus.panel") { self.library_edge.take() } else { None };
                let edge = edge.map(|(handle, col)| {
                    // Over the column's inner edge, a little into it: the
                    // split's padding, then the column's width.
                    let p = style.padding_edges();
                    let at = col.w - EDGE_IN;
                    let d = div().absolute().top_0().bottom_0().w(px(EDGE_W));
                    if col.right { d.left(px(p.left + at)) } else { d.right(px(p.right + at)) }.child(handle)
                });
                Some(
                    self.styled(div().relative().flex().flex_row().size_full().min_h_0().min_w_0(), style)
                        .children(a)
                        .children(b)
                        .children(edge)
                        .into_any_element(),
                )
            }
            LayoutNode::Tabs { style, default_tab, tabs } => self.render_tabs(style, default_tab, tabs),
            LayoutNode::Spacer { flex } => Some(grow(div(), flex.max(0.)).into_any_element()),
            LayoutNode::Divider { style } => {
                Some(self.styled(div().flex_none().w_full().h(px(1.)).bg(theme::row_separator()), style).into_any_element())
            }
            LayoutNode::Widget { id, style } => {
                // Hidden (`[interface] hide`, `[[contributes.hide]]`): no
                // room, as a widget with nothing to show. A card draws only
                // what its plan built, with the hidden parts left out
                // (`CardPlanCache::build`), and the extensions' badges and
                // widgets, which are never parts.
                if self.target != LayoutTarget::Card && crate::ui::hidden_parts::widget_hidden(id) {
                    return None;
                }
                if id == "game.hero_banner" {
                    let source = ImageSourceSpec::GameHero;
                    let style = hero_banner_style(style, self.hero_aspect.is_some());
                    if !self.images.contains_key(&source) {
                        return Some(self.styled(div().bg(theme::ink_a(0.04)), &style).into_any_element());
                    }
                    return self.render_node(&LayoutNode::Image { source, fit: ImageFit::Cover, style }, parent_clip);
                }
                let el = match self.widgets.remove(id.as_str()) {
                    Some(el) => el,
                    None if id == "card.ext_badges" && self.target == LayoutTarget::Card => {
                        render_card_ext_badges(self.id_prefix.as_ref())?
                    }
                    None if is_ext_widget(id) => {
                        let part = match self.ext_widgets.remove(id.as_str()) {
                            Some(part) => part,
                            // The game page and the drawer built every widget they show: one
                            // missing is switched off, empty for this game or not for this
                            // place, and takes no room.
                            None if builds_ext_widgets(self.target) => return None,
                            None => render_cached_ext_widget(id, self.ext.as_deref())?,
                        };
                        // Framed as the page's own sections, bare in a box of the theme's.
                        super::focus::with_bare_panels(has_box_chrome(style), || super::focus::ext_section(part))
                    }
                    None => return None,
                };
                if *style == NodeStyle::default() {
                    Some(el)
                } else {
                    Some(self.styled(div().flex().flex_col().min_w_0(), style).child(el).into_any_element())
                }
            }
            LayoutNode::Image { source, fit, style } => {
                let Some(src) = self.images.get(source).cloned() else {
                    return Some(self.styled(div(), style).into_any_element());
                };
                let fit = match fit {
                    ImageFit::Cover => ObjectFit::Cover,
                    ImageFit::Contain => ObjectFit::Contain,
                };
                let mut frame = div().overflow_hidden();
                // A picture with no height of its own keeps its shape.
                let default_shape = style.height.is_none() && !style.is_positioned() && style.flex.is_none();
                if default_shape {
                    frame = match source {
                        ImageSourceSpec::GameCover => frame.w_full().aspect_ratio(1. / self.cover_aspect.max(0.1)),
                        ImageSourceSpec::GameHero => frame.w_full().aspect_ratio(HERO_ASPECT),
                        ImageSourceSpec::GameLogo => frame.w_full().h(px(80.)),
                        ImageSourceSpec::Theme(_) => frame.w_full().aspect_ratio(16. / 9.),
                    };
                }
                let r = style.radius.map(|r| self.radius_px(r)).or(parent_clip);
                // A bounded frame controls its crop and corners. A flex image
                // or one anchored on only one edge can instead supply its
                // parent's height through its intrinsic aspect ratio.
                let image = img(src).size_full().object_fit(fit);
                let image = if default_shape || height_from_layout(style) {
                    image.absolute().inset_0().min_w_0().min_h_0()
                } else if *source == ImageSourceSpec::GameHero {
                    // A cover can stand in for missing scenery. Do not let
                    // that portrait turn a flexible banner into a tall poster.
                    image.aspect_ratio(self.hero_aspect.unwrap_or(HERO_ASPECT))
                } else {
                    image
                };
                // GPUI does not clip a picture to its parent's round corners.
                let image = match (style.radius, r) {
                    (Some(RadiusExpr::Full), _) => image.rounded_full(),
                    (_, Some(r)) => image.rounded(px(r)),
                    _ => image,
                };
                let mut frame = self.styled(frame, style);
                if style.radius.is_none() {
                    if let Some(r) = parent_clip {
                        frame = frame.rounded(px(r));
                    }
                }
                Some(frame.child(image).into_any_element())
            }
            LayoutNode::Meter { meter, style } => {
                let fraction = meter.fraction(self.values, self.ext.as_deref())?;
                let fg = meter.color.as_ref().map_or_else(|| theme::accent().into(), |c| solid(c, &self.vars, self.ext.as_deref()));
                let bar = div()
                    .overflow_hidden()
                    .when(style.bg.is_none(), |d| d.bg(theme::ink_a(0.12)))
                    .when(style.radius.is_none(), |d| d.rounded_full())
                    .when(style.height.is_none(), |d| d.h(px(5.)))
                    .child(div().h_full().w(relative(fraction)).bg(fg));
                Some(self.styled(bar, style).into_any_element())
            }
            LayoutNode::Button { button, style } => {
                let (label, icon) = super::theme_controls::presentation(button, self.theme)?;
                let click = self.on_action.clone()?;
                let action = button.action.clone();
                let fg = button.color.as_ref().map_or_else(theme::text_bright, |c| solid(c, &self.vars, self.ext.as_deref()));
                let hover = button.hover.as_ref().map_or_else(theme::button_fill_hover, |c| solid(c, &self.vars, self.ext.as_deref()));
                let id = self.id("action");
                let mut style = style.clone();
                if style.padding.is_none() {
                    style.px.get_or_insert(10.);
                    style.py.get_or_insert(6.);
                }
                let base = div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .min_w_0()
                    .when(style.bg.is_none(), |d| d.bg(theme::button_fill()))
                    .when(style.radius.is_none(), |d| d.rounded(px(6.)))
                    .text_size(px(button.size))
                    .line_height(px(button.size * 1.3))
                    .text_color(fg)
                    .children(icon.map(|i| crate::ui::icon(i, px(button.size + 2.), fg)))
                    .child(div().min_w_0().truncate().child(SharedString::from(label)));
                Some(
                    self.styled(base, &style)
                        .id(id)
                        .cursor_pointer()
                        .hover(move |d| d.bg(hover))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            click(&action, window, cx);
                        })
                        .into_any_element(),
                )
            }
            LayoutNode::Text { value, template, font, lines, size, bold, color, style } => {
                use heronite_themes::layout::{resolve_template, TextFont};
                let size = size.unwrap_or(13.).clamp(6., 96.);
                let colour = color.as_ref().map_or(theme::text_bright(), |c| solid(c, &self.vars, self.ext.as_deref()));
                let value = if *template {
                    resolve_template(value, self.values, self.ext.as_deref())
                } else if value.contains("{ext.") {
                    resolve_ext_templates(value, self.ext.as_deref())
                } else {
                    self.theme.translate(heronite_i18n::current().code(), value).to_owned()
                };
                let text = div()
                    .when(*font == TextFont::Display, |d| d.font_family(theme::font_heading()))
                    .when(*font == TextFont::Mono, |d| d.font_family(theme::font_mono()))
                    .when_some(*lines, |d, lines| d.line_clamp(lines))
                    .text_size(px(size))
                    .line_height(px(size * 1.3))
                    .text_color(colour)
                    .when(*bold, |d| d.font_weight(theme::W_BOLD))
                    .child(SharedString::from(value));
                Some(self.styled(text, style).into_any_element())
            }
            // Gone once evaluated; drawn as the column it stands for.
            LayoutNode::When { children, .. } => {
                let kids = self.render_children(children);
                if kids.is_empty() {
                    return None;
                }
                Some(div().flex().flex_col().min_w_0().children(kids).into_any_element())
            }
        }
    }

    fn render_children(&mut self, nodes: &[LayoutNode]) -> Vec<AnyElement> {
        let mut out: Vec<(bool, AnyElement)> = Vec::with_capacity(nodes.len());
        for n in nodes {
            let is_div = matches!(n, LayoutNode::Divider { .. });
            if let Some(el) = self.render_opt(n) {
                if is_div && (out.is_empty() || out.last().is_some_and(|(d, _)| *d)) {
                    continue;
                }
                out.push((is_div, el));
            }
        }
        while out.last().is_some_and(|(d, _)| *d) {
            out.pop();
        }
        out.into_iter().map(|(_, el)| el).collect()
    }

    fn render_scroll(&mut self, style: &NodeStyle, children: &[LayoutNode]) -> AnyElement {
        let kids = self.render_children(children);
        let id = self.id("scroll");
        let inner = div().flex().flex_col().w_full().min_w_0().when_some(style.gap, |d, g| d.gap(px(g))).children(kids);
        let mut el = div().id(id).min_h_0().min_w_0().overflow_y_scroll();
        // The first scroll is the page's: the view keeps its offset (wheel,
        // scrollbar, back to the top with each game).
        let bound = if self.scroll_bound { None } else { self.scroll.clone() };
        let scrollbar = if let Some((handle, on_scroll)) = bound {
            self.scroll_bound = true;
            let on_wheel = on_scroll.clone();
            el = el.track_scroll(&handle).on_scroll_wheel(move |_, w, cx| on_wheel(w, cx));
            let sb_id = match self.target {
                LayoutTarget::Drawer => "grid-drawer-scrollbar",
                _ => "theme-focus-scrollbar",
            };
            super::render_focus::page_scrollbar(sb_id, &handle, on_scroll)
        } else {
            None
        };
        if let Some(sb) = scrollbar {
            // Outer wrapper owns sizing/positioning/chrome; scrolling viewport
            // keeps padding and fills the wrapper cleanly.
            let mut outer_style = style.clone();
            outer_style.padding = None;
            outer_style.px = None;
            outer_style.py = None;
            outer_style.pt = None;
            outer_style.pr = None;
            outer_style.pb = None;
            outer_style.pl = None;
            let mut wrap = self.styled(div().relative().min_h_0().min_w_0(), &outer_style);
            if style.flex.is_none() && style.height.is_none() {
                wrap = wrap.flex_1();
            }
            let p = style.padding_edges();
            if p.top != 0. || p.right != 0. || p.bottom != 0. || p.left != 0. {
                el = el.pt(px(p.top)).pr(px(p.right)).pb(px(p.bottom)).pl(px(p.left));
            }
            wrap.child(el.size_full().child(inner)).child(sb).into_any_element()
        } else {
            let scroll_el = self.styled(el, style);
            let scroll_el = if style.flex.is_none() && style.height.is_none() { scroll_el.flex_1() } else { scroll_el };
            scroll_el.child(inner).into_any_element()
        }
    }

    fn render_tabs(&mut self, style: &NodeStyle, default_tab: &str, tabs: &[TabNode]) -> Option<AnyElement> {
        let key = tabs_key(self.target, tabs);
        let avail = self.available_widgets.as_ref();
        let shown: Vec<&TabNode> = tabs.iter().filter(|t| tab_has_content(t, avail)).collect();
        let active = open_tab(self.target, default_tab, tabs, self.tabs, avail)?;
        let open = Some(active.id.as_str());
        let mut bar = div()
            .flex()
            .flex_wrap()
            .max_w_full()
            .items_center()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(self.theme.control_radius.unwrap_or(14.)))
            .bg(theme::seg_track());
        for tab in &shown {
            let on = open == Some(tab.id.as_str());
            let id = self.id("tab");
            let pick = self.on_tab.clone();
            let (group, tab_id) = (key.clone(), tab.id.clone());
            bar = bar.child(
                div()
                    .id(id)
                    .px(px(14.))
                    .py(px(5.))
                    .rounded(px(self.theme.control_radius.map_or(11., |r| (r - 3.).max(0.))))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .font_weight(if on { theme::W_BOLD } else { theme::W_500 })
                    .text_color(if on { theme::text_bright() } else { Hsla::from(theme::seg_text()) })
                    .when(on, |d| d.bg(theme::seg_active()))
                    .when(!on, |d| d.hover(|s| s.text_color(theme::text_bright())))
                    .on_click(move |_, w, cx| {
                        if let Some(pick) = &pick {
                            pick(group.clone(), tab_id.clone(), w, cx);
                        }
                    })
                    .child(tab_label(&tab.label, self.theme)),
            );
        }
        let kids = self.render_children(&active.children);
        // Grow first so the theme's min-w and min-h take precedence.
        let body = div().flex().flex_col().min_w_0().when(fill_tab_body(self.target, style, &active.style), |d| grow(d, 1.));
        let body = self.styled(body, &active.style).children(kids);
        Some(
            self.styled(div().flex().flex_col().min_w_0(), style)
                .when(shown.len() > 1, |d| d.child(div().flex().min_w_0().child(bar)))
                .child(body)
                .into_any_element(),
        )
    }

    /// The radius `r` stands for, px.
    fn radius_px(&self, r: RadiusExpr) -> f32 {
        match r {
            RadiusExpr::Full => 9999.,
            RadiusExpr::Tile if self.tile_radius.is_some() => self.tile_radius.unwrap_or(0.),
            other => self.theme.radius_px(other).clamp(0., 9999.),
        }
    }

    /// `el` with `style` laid on it.
    fn styled<E: Styled + ParentElement>(&self, el: E, style: &NodeStyle) -> E {
        self.styled_with_radius(el, style, None)
    }

    fn styled_with_radius<E: Styled + ParentElement>(&self, el: E, style: &NodeStyle, inherited_radius: Option<f32>) -> E {
        let mut el = el;
        if let Some(f) = style.flex.filter(|f| *f > 0.) {
            el = grow(el, f);
        }
        if let Some(g) = style.gap {
            el = el.gap(px(g.max(0.)));
        }
        let p = style.padding_edges();
        if p.top != 0. || p.right != 0. || p.bottom != 0. || p.left != 0. {
            el = el.pt(px(p.top)).pr(px(p.right)).pb(px(p.bottom)).pl(px(p.left));
        }
        // A fixed size holds unless the element grows.
        let fixed = style.flex.is_none();
        if let Some(d) = style.width {
            el = match d {
                Dim::Px(v) if fixed => el.w(px(v)).flex_none(),
                Dim::Px(v) => el.w(px(v)),
                Dim::Fraction(f) if fixed => el.w(relative(f)).flex_none(),
                Dim::Fraction(f) => el.w(relative(f)),
                Dim::Full => el.w_full(),
            };
        }
        if let Some(d) = style.height {
            el = match d {
                Dim::Px(v) if fixed => el.h(px(v)).flex_none(),
                Dim::Px(v) => el.h(px(v)),
                Dim::Fraction(f) if fixed => el.h(relative(f)).flex_none(),
                Dim::Fraction(f) => el.h(relative(f)),
                Dim::Full => el.h_full(),
            };
        }
        if let Some(d) = style.min_w {
            el = el.min_w(dim(d));
        }
        if let Some(d) = style.max_w {
            el = el.max_w(dim(d));
        }
        if let Some(d) = style.min_h {
            el = el.min_h(dim(d));
        }
        if let Some(d) = style.max_h {
            el = el.max_h(dim(d));
        }
        el = match style.align {
            Some(Align::Start) => el.items_start(),
            Some(Align::Center) => el.items_center(),
            Some(Align::End) => el.items_end(),
            Some(Align::Stretch) => el.items_stretch(),
            None => el,
        };
        el = match style.justify {
            Some(Justify::Start) => el.justify_start(),
            Some(Justify::Center) => el.justify_center(),
            Some(Justify::End) => el.justify_end(),
            Some(Justify::Between) => el.justify_between(),
            None => el,
        };
        if style.wrap == Some(true) {
            el = el.flex_wrap();
        }
        if style.is_positioned() {
            let [top, right, bottom, left] = style.position();
            el = el.absolute();
            if let Some(v) = top {
                el = el.top(px(v));
            }
            if let Some(v) = right {
                el = el.right(px(v));
            }
            if let Some(v) = bottom {
                el = el.bottom(px(v));
            }
            if let Some(v) = left {
                el = el.left(px(v));
            }
        }
        let r = style.radius.map(|r| self.radius_px(r)).or(inherited_radius);
        if let Some(r) = r {
            el = if style.radius == Some(RadiusExpr::Full) { el.rounded_full() } else { el.rounded(px(r)) };
        }
        let b = style.border_edges();
        if b.top > 0. || b.right > 0. || b.bottom > 0. || b.left > 0. {
            el = el.border_t(px(b.top)).border_r(px(b.right)).border_b(px(b.bottom)).border_l(px(b.left));
            el = el.border_color(style.border_color.as_ref().map_or(theme::card_border(), |c| solid(c, &self.vars, self.ext.as_deref())));
        } else if let Some(c) = &style.border_color {
            // A colour for the border an element already has (glass).
            el = el.border_color(solid(c, &self.vars, self.ext.as_deref()));
        }
        if let Some(bg) = &style.bg {
            el = self.paint(el, bg, r.unwrap_or(0.));
        }
        if let Some(o) = style.opacity {
            el = el.opacity(o.clamp(0., 1.));
        }
        if style.clip == Some(true) {
            el = el.overflow_hidden();
        }
        if let Some(s) = style.shadow {
            el = el.shadow(shadow(s));
        }
        el
    }

    fn paint<E: Styled + ParentElement>(&self, el: E, bg: &ColorExpr, radius: f32) -> E {
        match bg.resolve_with_ext(&self.vars, self.ext.as_deref()) {
            Paint::Solid(c) => el.bg(theme::rgba8_to_hsla(c)),
            Paint::Gradient { angle_deg, stops } => match stops.as_slice() {
                [] => el,
                [c] => el.bg(theme::rgba8_to_hsla(*c)),
                [a, b] => el.bg(two_stop(angle_deg, theme::rgba8_to_hsla(*a), theme::rgba8_to_hsla(*b))),
                many => {
                    let colours: Vec<Hsla> = many.iter().map(|c| theme::rgba8_to_hsla(*c)).collect();
                    el.child(bands(angle_deg, &colours, radius))
                }
            },
        }
    }
}

pub(super) const EDGE_W: f32 = 8.;
const EDGE_IN: f32 = 2.;

/// Width / height of a hero picture with no height of its own.
const HERO_ASPECT: f32 = 3.1;
const BANNER_H: f32 = 340.;

/// `el` taking a share `f` of the room left.
fn grow<E: Styled>(el: E, f: f32) -> E {
    let mut el = el;
    if (f - 1.).abs() < f32::EPSILON {
        el = el.flex_1();
    } else {
        el = el.flex_grow(f).flex_shrink(1.).flex_basis(relative(0.));
    }
    el.min_w_0().min_h_0()
}

fn dim(d: Dim) -> Length {
    match d {
        Dim::Px(v) => px(v).into(),
        Dim::Fraction(f) => relative(f).into(),
        Dim::Full => relative(1.).into(),
    }
}

fn two_stop(angle: f32, a: Hsla, b: Hsla) -> Background {
    linear_gradient(angle, linear_color_stop(a, 0.), linear_color_stop(b, 1.))
}

fn band_axis(angle: f32) -> (bool, bool) {
    let a = angle.rem_euclid(360.);
    let horizontal = (45. ..135.).contains(&a) || (225. ..315.).contains(&a);
    let reversed = if horizontal { (225. ..315.).contains(&a) } else { !(135. ..225.).contains(&a) };
    (horizontal, reversed)
}

pub(super) fn bands(angle: f32, colours: &[Hsla], radius: f32) -> Div {
    let (horizontal, reversed) = band_axis(angle);
    let mut colours = colours.to_vec();
    if reversed {
        colours.reverse();
    }
    let along = if horizontal { 90. } else { 180. };
    let frac = 1. / (colours.len().saturating_sub(1).max(1)) as f32;
    let mut layer = div().absolute().inset_0().flex().overflow_hidden().rounded(px(radius));
    layer = if horizontal { layer.flex_row() } else { layer.flex_col() };
    let count = colours.len().saturating_sub(1);
    for (i, w) in colours.windows(2).enumerate() {
        let mut band = div().flex_none().bg(two_stop(along, w[0], w[1]));
        if radius > 0. {
            if horizontal {
                if i == 0 {
                    band = band.rounded_l(px(radius));
                }
                if i + 1 == count {
                    band = band.rounded_r(px(radius));
                }
            } else {
                if i == 0 {
                    band = band.rounded_t(px(radius));
                }
                if i + 1 == count {
                    band = band.rounded_b(px(radius));
                }
            }
        }
        layer = layer.child(if horizontal { band.h_full().w(relative(frac)) } else { band.w_full().h(relative(frac)) });
    }
    layer
}

fn shadow(level: ShadowLevel) -> Vec<BoxShadow> {
    let (a, y, blur) = match level {
        ShadowLevel::None => return Vec::new(),
        ShadowLevel::Sm => (0.24, 2., 8.),
        ShadowLevel::Md => (0.36, 8., 22.),
        ShadowLevel::Lg => (0.5, 16., 40.),
    };
    vec![BoxShadow { color: theme::shadow_a(a), offset: point(px(0.), px(y)), blur_radius: px(blur), spread_radius: px(0.), inset: false }]
}

/// The outer page container is a block so a native view can use its
/// full height. Give a themed root that same height unless explicitly sized.
pub(super) fn page_frame(root: &mut LayoutNode) {
    if let Some(style) = style_mut(root) {
        style.height.get_or_insert(Dim::Full);
    }
}

/// A tab's label: the app's own, translated, or the theme's text.
fn tab_label(label: &TabLabel, theme: &ResolvedTheme) -> SharedString {
    match label {
        TabLabel::Builtin(k) => match k.as_str() {
            "overview" => tr!("Overview").into(),
            "screenshots" => tr!("Screenshots").into(),
            "achievements" => tr!("Achievements").into(),
            "timeline" => tr!("Timeline").into(),
            "related" => tr!("Related games").into(),
            "details" => tr!("Details").into(),
            "media" => tr!("Store media").into(),
            "links" => tr!("Links").into(),
            "hltb" => tr!("How Long To Beat").into(),
            "dlc" => tr!("DLC").into(),
            other => other.to_owned().into(),
        },
        TabLabel::Text(s) => theme.translate(heronite_i18n::current().code(), s).to_owned().into(),
    }
}

pub(super) struct LogoChain {
    key: SharedString,
    game: Arc<heronite_data::CollectionGame>,
    chain: Vec<heronite_images::ImageRef>,
}

/// Request priority of the theme's pictures: above the covers, below the stage.
const PICTURE_PRIORITY: i32 = 220;

impl CollectionView {
    pub(super) fn theme_logo(&mut self, drawn: &Drawn, key: &SharedString, w: f32, h: f32, scale: f32) -> Option<(ImageSource, f32, f32)> {
        let game = self.lib.as_ref()?.get(key)?.clone();
        let fresh = self.theme_logo.as_ref().is_some_and(|l| &l.key == key && Arc::ptr_eq(&l.game, &game));
        if !fresh {
            let shots = self
                .lib
                .as_ref()
                .and_then(|l| Some(&l.settings.screenshots.folder).filter(|f| !f.is_empty()))
                .map(std::path::PathBuf::from);
            let home = dirs::home_dir();
            let sources = heronite_data::console_art::logo_sources(&self.data_paths, shots.as_deref(), home.as_deref(), &game);
            let chain = crate::images::logo_chain(&sources);
            self.theme_logo = Some(LogoChain { key: key.clone(), game, chain });
        }
        let chain = self.theme_logo.as_ref().map(|l| l.chain.clone()).unwrap_or_default();
        if chain.is_empty() {
            return None;
        }
        let (pw, ph) = ((w * scale).round().max(1.) as u32, (h * scale).round().max(1.) as u32);
        let [r, g, b] = [drawn.vars.text.r, drawn.vars.text.g, drawn.vars.text.b];
        let id: SharedString = format!("l:{key}:{pw}x{ph}:ink{r:02x}{g:02x}{b:02x}").into();
        let variant = heronite_images::Variant::Logo { ink: [r, g, b] };
        let img = self.images.get_or_request(&id, || chain, pw, ph, variant, PICTURE_PRIORITY)?;
        // The texture keeps the logo's shape inside the box.
        let size = img.size(0);
        let (iw, ih) = ((size.width.0 as f32 / scale).max(1.), (size.height.0 as f32 / scale).max(1.));
        let k = (w / iw).min(h / ih).min(1.);
        Some((ImageSource::Render(img), iw * k, ih * k))
    }

    pub(super) fn theme_picture(&mut self, drawn: &Drawn, rel: &str, w: f32, h: f32, scale: f32) -> Option<ImageSource> {
        let path = drawn.theme.root_dir.as_ref()?.join(rel);
        let (pw, ph) = ((w.clamp(16., 4096.) * scale).round() as u32, (h.clamp(16., 4096.) * scale).round() as u32);
        let id: SharedString = format!("t:{}:{rel}:{pw}x{ph}", drawn.theme.sha256).into();
        self.images
            .get_or_request(
                &id,
                || vec![heronite_images::ImageRef::File(path)],
                pw,
                ph,
                heronite_images::Variant::Fit { ink: None },
                PICTURE_PRIORITY,
            )
            .map(ImageSource::Render)
    }

    /// What a click on a tab of the theme's layouts does: opens it.
    pub(super) fn theme_tab_picker(&self, cx: &mut Context<Self>) -> Rc<dyn Fn(String, String, &mut Window, &mut App)> {
        let weak = cx.entity().downgrade();
        Rc::new(move |group, tab, _, cx| {
            weak.update(cx, |this, cx| {
                this.theme_tabs.insert(group, tab);
                cx.notify();
            })
            .ok();
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    use std::sync::Arc;

    use heronite_themes::layout::{parse_layout, EvalCtx, LayoutNode, LayoutTarget, LayoutTree};
    use heronite_themes::{BaseScheme, ExtThemeData};
    use serde_json::json;

    use super::{
        builds_ext_widgets, collect, measure, tabs_key, CardPlan, CardPlanCache, CardPlanCounts, Drawn, MAX_CARD_GAMES, MAX_CARD_PLANS,
    };

    #[test]
    fn a_page_or_shell_in_a_flexible_tab_gets_the_remaining_height() {
        use super::{fill_tab_body, Dim, NodeStyle};
        let auto = NodeStyle::default();
        let sized = NodeStyle { height: Some(Dim::Px(240.)), ..NodeStyle::default() };
        let flexible = NodeStyle { flex: Some(1.), ..NodeStyle::default() };
        for target in [LayoutTarget::Page, LayoutTarget::Shell] {
            assert!(fill_tab_body(target, &flexible, &auto));
            assert!(fill_tab_body(target, &sized, &auto));
            assert!(!fill_tab_body(target, &flexible, &sized));
            assert!(!fill_tab_body(target, &flexible, &flexible));
            assert!(!fill_tab_body(target, &auto, &auto));
        }
        assert!(!fill_tab_body(LayoutTarget::Focus, &flexible, &auto));
    }

    #[test]
    fn a_shell_can_show_the_library_and_the_game_one_at_a_time() {
        let usable = |xml: &str, selected: bool| {
            let layout = tree(LayoutTarget::Shell, xml, &[]);
            let options = BTreeMap::new();
            let mut ctx = EvalCtx::new(&options);
            ctx.game_selected = selected;
            collect(&layout.evaluate(&ctx), LayoutTarget::Shell, &HashMap::new()).usable_shell()
        };
        let conditional = r#"<col><widget id="header.bar"/><widget id="library.panel"/>
            <when expr="game.selected"><widget id="focus.panel"/></when></col>"#;
        assert!(usable(conditional, false));
        assert!(usable(conditional, true));
        for active in ["list", "game"] {
            let xml = format!(
                r#"<col><widget id="header.bar"/><tabs default="{active}">
                <tab id="list" label="Library"><widget id="library.panel"/></tab>
                <tab id="game" label="Game"><widget id="focus.panel"/></tab>
            </tabs></col>"#
            );
            assert!(usable(&xml, false));
        }
        assert!(usable(
            r#"<col><widget id="nav.menu_button"/><widget id="search.box"/>
            <button action="toggle.list" label="Library"/>
            <when expr="state.list"><widget id="library.panel"/></when><widget id="focus.panel"/></col>"#,
            true
        ));
        assert!(!usable(
            r#"<col><when expr="game.selected"><widget id="header.bar"/></when>
            <widget id="library.body"/></col>"#,
            false
        ));
        assert!(!usable(
            r#"<col><widget id="header.bar"/><when expr="game.selected">
            <widget id="library.body"/></when></col>"#,
            false
        ));
    }

    #[test]
    fn a_flex_picture_and_an_anchored_logo_can_supply_their_own_height() {
        use super::{height_from_layout, Dim, NodeStyle};

        let logo = NodeStyle { left: Some(24.), bottom: Some(24.), width: Some(Dim::Px(320.)), ..Default::default() };
        let cover = NodeStyle { flex: Some(1.), ..Default::default() };
        assert!(!height_from_layout(&logo));
        assert!(!height_from_layout(&cover));
        assert!(!height_from_layout(&NodeStyle { height: Some(Dim::Full), ..Default::default() }));
        assert!(height_from_layout(&NodeStyle { top: Some(0.), ..logo }));
        assert!(height_from_layout(&NodeStyle { height: Some(Dim::Px(180.)), ..cover }));
        assert!(height_from_layout(&NodeStyle { inset: Some(0.), ..Default::default() }));
    }

    #[test]
    fn hero_widget_requests_art_and_defaults_to_a_bounded_banner() {
        use super::{hero_banner_style, Dim, ImageSourceSpec, NodeStyle};

        let tree = tree(
            LayoutTarget::Focus,
            r#"<scroll flex="1"><col>
                <widget id="game.hero_banner"/>
                <row><image source="game.hero" flex="1"/></row>
                <image source="game.cover" height="full"/>
            </col></scroll>"#,
            &[],
        );
        let contents = collect(&tree.root, LayoutTarget::Focus, &HashMap::new());
        assert_eq!(contents.images, [ImageSourceSpec::GameHero, ImageSourceSpec::GameCover]);
        let banner = LayoutNode::Widget { id: "game.hero_banner".into(), style: NodeStyle::default() };
        assert_eq!(collect(&banner, LayoutTarget::Focus, &HashMap::new()).images, [ImageSourceSpec::GameHero]);
        assert_eq!(hero_banner_style(&NodeStyle::default(), true).height, Some(Dim::Px(340.)));
        assert_eq!(hero_banner_style(&NodeStyle::default(), false).height, Some(Dim::Px(120.)));
        for style in [
            NodeStyle { height: Some(Dim::Px(170.)), ..Default::default() },
            NodeStyle { height: Some(Dim::Full), ..Default::default() },
            NodeStyle { inset: Some(0.), ..Default::default() },
        ] {
            assert_eq!(hero_banner_style(&style, true).height, style.height);
        }
    }

    #[test]
    fn cached_rows_respect_desktop_visibility_and_never_stand_in_for_live_bars_or_replacements() {
        use heronite_ext::manifest::{Widget, WidgetTarget::*};
        let mut spec = Widget {
            id: "stats".into(),
            label: None,
            targets: vec![Toolbar, Footer, Console],
            default_anchor: None,
            surface: Some("summary".into()),
            replaces: None,
        };
        assert!(!super::cached_placement("example", &spec, |_, _| false));
        spec.targets.push(Focus);
        assert!(super::cached_placement("example", &spec, |_, _| false));
        assert!(!super::cached_placement("example", &spec, |slot, id| slot == "focus.panels" && id == "ext:example.stats"));
        spec.replaces = Some("game.overview".into());
        assert!(!super::cached_placement("example", &spec, |_, _| false));
    }

    #[test]
    fn only_the_game_page_and_the_drawer_leave_out_a_widget_they_did_not_build() {
        assert!(builds_ext_widgets(LayoutTarget::Focus));
        assert!(builds_ext_widgets(LayoutTarget::Drawer));
        assert!(!builds_ext_widgets(LayoutTarget::Shell));
        assert!(!builds_ext_widgets(LayoutTarget::Card));
    }

    #[test]
    fn what_a_card_draws_beside_its_plan_is_never_a_part_to_hide() {
        // A card's renderer leaves the hidden check to its plan on this.
        use heronite_package::ui_parts::UiPart;
        assert!(UiPart::of_widget("card.ext_badges").is_none());
        assert!(UiPart::of_widget("ext:x.panel").is_none() && UiPart::of_widget("ext.x.panel").is_none());
    }

    fn tree(target: LayoutTarget, xml: &str, options: &[&str]) -> heronite_themes::LayoutTree {
        parse_layout(target, xml, options).expect("the test layout reads").0
    }

    #[test]
    fn only_the_open_tab_and_the_branches_that_hold_are_built() {
        let xml = r#"<col>
            <when expr="game.has_logo"><widget id="game.logo"/></when>
            <when expr="!game.has_logo"><widget id="game.title"/></when>
            <tabs default="overview">
              <tab id="overview" label="@overview"><widget id="game.overview"/></tab>
              <tab id="related" label="Others"><widget id="game.related"/></tab>
            </tabs>
          </col>"#;
        let t = tree(LayoutTarget::Focus, xml, &[]);
        let options = BTreeMap::new();
        let mut ctx = EvalCtx::new(&options);
        ctx.game_has_logo = true;
        let root = t.evaluate(&ctx);
        let mut tabs = HashMap::new();
        let c = collect(&root, LayoutTarget::Focus, &tabs);
        assert_eq!(c.widgets, vec!["game.logo", "game.overview"]);
        let LayoutNodeTabs(key) = find_tabs(&root);
        tabs.insert(key, "related".to_owned());
        let c = collect(&root, LayoutTarget::Focus, &tabs);
        assert_eq!(c.widgets, vec!["game.logo", "game.related"]);
        let mut available = std::collections::HashSet::from(["game.overview".to_owned()]);
        let c = super::collect_with(&root, LayoutTarget::Focus, &tabs, Some(&available));
        assert_eq!(c.widgets, vec!["game.logo", "game.overview"]);
        available.clear();
        let c = super::collect_with(&root, LayoutTarget::Focus, &tabs, Some(&available));
        assert_eq!(c.widgets, vec!["game.logo"]);
        assert!(!super::measure_with(&root, 700., LayoutTarget::Focus, &tabs, Some(&available)).contains_key("game.overview"));
    }

    struct LayoutNodeTabs(String);

    fn find_tabs(node: &heronite_themes::LayoutNode) -> LayoutNodeTabs {
        let mut key = None;
        node.visit(&mut |n| {
            if let heronite_themes::LayoutNode::Tabs { tabs, .. } = n {
                key.get_or_insert_with(|| tabs_key(LayoutTarget::Focus, tabs));
            }
        });
        LayoutNodeTabs(key.expect("a tabs"))
    }

    #[test]
    fn percentages_use_the_parent_once_and_share_the_remainder_with_flex() {
        let xml = r#"<col padding="10">
            <widget id="header.bar"/>
            <split gap="10">
              <panel width="25%" min-w="160" max-w="300"><widget id="library.panel" width="50%"/></panel>
              <col flex="1"><widget id="focus.panel"/></col>
            </split>
          </col>"#;
        let t = tree(LayoutTarget::Shell, xml, &[]);
        for (width, library) in [(520., 160.), (1020., 250.), (1820., 300.)] {
            let m = measure(&t.root, width, LayoutTarget::Shell, &HashMap::new());
            assert_eq!(m["library.panel"].w, library * 0.5);
            assert_eq!(m["focus.panel"].w, width - 20. - library - 10.);
        }
        for bad in ["0%", "-1%", "101%", "inf%", "NaN%", "1.2.3%"] {
            assert!(super::Dim::parse(bad).is_err());
        }
        assert_eq!(super::Dim::parse("12.5%").unwrap(), super::Dim::Fraction(0.125));
    }

    #[test]
    fn native_pages_fill_the_client_area_unless_sized() {
        for (attr, expected) in [("", super::Dim::Full), ("height=\"460\"", super::Dim::Px(460.))] {
            let xml = format!("<col flex=\"1\" {attr}><widget id=\"page.content\" flex=\"1\"/></col>");
            let mut t = tree(LayoutTarget::Page, &xml, &[]);
            super::page_frame(&mut t.root);
            assert_eq!(t.root.style().unwrap().height, Some(expected));
        }
    }

    #[test]
    fn widths_follow_fixed_panels_gaps_and_padding() {
        let xml = r#"<col padding="10" gap="10">
            <widget id="header.bar"/>
            <split flex="1" gap="10">
              <panel width="360" border="1"><widget id="library.panel"/></panel>
              <glass flex="1"><widget id="focus.panel"/></glass>
            </split>
          </col>"#;
        let t = tree(LayoutTarget::Shell, xml, &[]);
        let options = BTreeMap::new();
        let root = t.evaluate(&EvalCtx::new(&options));
        let m = measure(&root, 1280., LayoutTarget::Shell, &HashMap::new());
        assert_eq!(m["header.bar"].w, 1260.);
        assert_eq!(m["library.panel"].w, 358.);
        assert_eq!(m["focus.panel"].w, 1260. - 360. - 10. - 2.);
        assert!(!m["focus.panel"].inline);
    }

    #[test]
    fn dragging_the_library_changes_the_page_width_after_shell_spacing_and_borders() {
        let shell = tree(
            LayoutTarget::Shell,
            r#"<col padding="10">
                <widget id="header.bar"/>
                <split flex="1" gap="10">
                  <panel width="320"><widget id="library.panel"/></panel>
                  <glass flex="1" border="3" px="12"><widget id="focus.panel"/></glass>
                </split>
            </col>"#,
            &[],
        );
        let focus = tree(
            LayoutTarget::Focus,
            r#"<col>
                <when expr="panel.width >= 900"><widget id="game.cover"/></when>
                <when expr="window.width >= 1280"><widget id="game.title"/></when>
            </col>"#,
            &[],
        );
        let (drawn, _) = drawn_with(EXT_CARD, None);
        let tabs = HashMap::new();
        let vw = 1280.;
        for (drag, expected) in [(None, 900.), (Some(440.), 780.), (Some(900.), 500.)] {
            let mut root = shell.evaluate(&drawn.eval_ctx((vw, 720.), vw));
            super::size_library_column(&mut root, drag, super::super::resize::list_max_width(vw)).unwrap();
            let w = measure(&root, vw, LayoutTarget::Shell, &tabs)["focus.panel"].w;
            assert_eq!(w, expected);
            let page = focus.evaluate(&drawn.eval_ctx((vw, 720.), w));
            let contents = collect(&page, LayoutTarget::Focus, &tabs);
            assert_eq!(contents.has("game.cover"), expected >= 900.);
            assert!(contents.has("game.title"));
        }
    }

    const CARD_THEME: &str = r##"
id = "cards"
name = "Cards"
version = "1.0.0"
api = 2
kind = "desktop"
author = "Tests"
description = "For the tests."
base = "dark"
schemes = ["dark"]

[palette.dark]
page = "#101010"
panel = "#202020"
lift = "#303030"
text = "#f0e0d0"
muted = "#b0a090"
accent = "#f2c464"
"##;

    /// A tier ribbon on extension `x`'s value, a flag on the installed one
    /// and the game's hours in a text.
    const EXT_CARD: &str = r#"<stack>
        <widget id="card.cover"/>
        <when expr="ext.x.tier == 'gold'"><panel bg="$ext.x.tint"><text value="GOLD"/></panel></when>
        <when expr="game.installed"><text value="{ext.x.hours|hours}"/></when>
      </stack>"#;

    fn drawn_with(card_xml: &str, global: Option<ExtThemeData>) -> (Drawn, Arc<LayoutTree>) {
        let files = vec![
            (heronite_themes::package::MANIFEST.to_owned(), CARD_THEME.as_bytes().to_vec()),
            ("layouts/card.xml".to_owned(), card_xml.as_bytes().to_vec()),
        ];
        let pkg = heronite_themes::package::assemble(files, "cardsha".into()).expect("the test theme reads");
        let theme = Arc::new(heronite_themes::resolve(&pkg, &heronite_data::appearance::ThemeOptionsState::default(), None));
        let vars = theme.scheme(BaseScheme::Dark).expect("a dark scheme").vars();
        let tree = theme.layouts.get(LayoutTarget::Card).expect("a card layout").clone();
        (Drawn { theme, vars, scheme: BaseScheme::Dark, ext: global.map(Arc::new) }, tree)
    }

    fn global_x(tier: Option<&str>) -> ExtThemeData {
        ExtThemeData {
            installed: Arc::new(BTreeSet::from(["x".to_owned()])),
            global: Arc::new(tier.map(|t| BTreeMap::from([("x.tier".to_owned(), json!(t))])).unwrap_or_default()),
            colors: Arc::new(BTreeMap::from([("x.tint".to_owned(), "#111111".to_owned())])),
            ..ExtThemeData::default()
        }
    }

    /// The games' own values, as the snapshot would give them.
    type Values = HashMap<String, BTreeMap<String, serde_json::Value>>;

    fn ask(cache: &mut CardPlanCache, values: &Values, key: &str, flags: u8) -> (Drawn, Arc<CardPlan>) {
        let game_data = |global: &Arc<ExtThemeData>, key: &str| match values.get(key) {
            Some(v) => Arc::new(global.with_game(v.clone(), BTreeMap::new())),
            None => global.clone(),
        };
        cache.plan_with(key, 160., (1280., 720.), true, 8., flags, &game_data).expect("a plan")
    }

    fn synced(xml: &str, global: Option<ExtThemeData>, epochs: (u64, u64, u64), game_epoch: u64) -> CardPlanCache {
        let mut cache = CardPlanCache::default();
        let (drawn, tree) = drawn_with(xml, global);
        cache.sync_with(drawn, tree, epochs, game_epoch, 160., (1280., 720.), true, 8.);
        cache
    }

    fn texts(node: &LayoutNode) -> Vec<String> {
        let mut out = Vec::new();
        node.visit(&mut |n| {
            if let LayoutNode::Text { value, .. } = n {
                out.push(value.clone());
            }
        });
        out
    }

    #[test]
    fn changing_the_card_width_updates_both_plain_and_extension_conditions() {
        let xml = r#"<stack>
            <widget id="card.cover"/>
            <when expr="panel.width &lt; 160"><text value="small"/></when>
            <when expr="panel.width >= 160 &amp;&amp; ext.x.tier == 'gold'"><text value="gold"/></when>
            <when expr="window.width >= 1280"><text value="wide"/></when>
        </stack>"#;
        let (drawn, tree) = drawn_with(xml, Some(global_x(Some("gold"))));
        let mut cache = CardPlanCache::default();
        for (width, expected) in [(159., "small"), (160., "gold"), (159., "small")] {
            cache.sync_with(drawn.clone(), tree.clone(), (1, 1, 1), 1, width, (1280., 720.), true, 8.);
            let (_, plan) = cache.plan_with("g", width, (1280., 720.), true, 8., 0, &|global, _| global.clone()).unwrap();
            assert_eq!(texts(&plan.root), [expected, "wide"]);
        }
    }

    #[test]
    fn changing_only_window_height_refreshes_card_plans_and_game_signatures() {
        let xml = r#"<stack>
            <widget id="card.cover"/>
            <when expr="window.height &lt; 780"><text value="short"/></when>
            <when expr="window.height >= 780 &amp;&amp; ext.x.tier == 'gold'"><text value="gold"/></when>
        </stack>"#;
        let (drawn, tree) = drawn_with(xml, Some(global_x(Some("gold"))));
        let mut cache = CardPlanCache::default();
        for (height, expected) in [(779.5, "short"), (780., "gold"), (780., "gold"), (779.5, "short")] {
            let viewport = (1280., height);
            cache.sync_with(drawn.clone(), tree.clone(), (1, 1, 1), 1, 160., viewport, true, 8.);
            let (_, plan) = cache.plan_with("g", 160., viewport, true, 8., 0, &|global, _| global.clone()).unwrap();
            assert_eq!(texts(&plan.root), [expected]);
        }
        assert_eq!(cache.counts, CardPlanCounts { plans: 3, games: 3, signatures: 3 });
    }

    #[test]
    fn card_plans_follow_cover_failure_and_recovery_in_extension_conditions_too() {
        let xml = r#"<stack>
            <widget id="card.cover"/>
            <when expr="!game.has_cover"><text value="fallback"/></when>
            <when expr="game.has_cover &amp;&amp; ext.x.tier == 'gold'"><text value="gold"/></when>
        </stack>"#;
        let mut cache = synced(xml, Some(global_x(Some("gold"))), (1, 1, 1), 1);
        let values = Values::new();
        for (flags, expected) in [(1 << 4, "gold"), (0, "fallback"), (1 << 4, "gold")] {
            let (_, plan) = ask(&mut cache, &values, "g", flags);
            assert_eq!(texts(&plan.root), [expected]);
        }
        assert_eq!(cache.counts, CardPlanCounts { plans: 2, games: 1, signatures: 3 });
    }

    #[test]
    fn a_card_without_extension_data_keeps_one_plan_per_flags_and_reads_no_game() {
        let xml = r#"<stack><widget id="card.cover"/><when expr="game.installed"><text value="IN"/></when></stack>"#;
        let mut cache = synced(xml, Some(global_x(Some("gold"))), (1, 1, 1), 1);
        assert!(cache.ext.is_none());
        let none = |_: &Arc<ExtThemeData>, _: &str| -> Arc<ExtThemeData> { panic!("a game's data is not read") };
        for i in 0..100 {
            let (drawn, _) = cache.plan_with(&format!("g{i}"), 160., (1280., 720.), true, 8., (i % 2) << 1, &none).unwrap();
            assert!(drawn.ext.as_ref().is_some_and(|d| d.game.is_empty()), "the global data, as before");
        }
        assert_eq!(cache.counts, CardPlanCounts { plans: 2, games: 0, signatures: 0 });
        assert!(cache.games.is_empty());
    }

    #[test]
    fn covers_share_plans_by_flags_and_signature_and_a_steady_frame_recomputes_nothing() {
        // 300 games in 2 signatures (gold or not) and 2 flag combinations.
        let mut values = Values::new();
        for i in 0..300 {
            let mut v = BTreeMap::from([("x.hours".to_owned(), json!(i))]);
            match i % 3 {
                0 => v.insert("x.tier".to_owned(), json!("gold")),
                1 => v.insert("x.tier".to_owned(), json!("silver")),
                _ => None,
            };
            values.insert(format!("g{i}"), v);
        }
        let mut cache = synced(EXT_CARD, Some(global_x(None)), (1, 1, 1), 1);
        let flags = |i: usize| u8::from(i.is_multiple_of(2)) << 1;
        for i in 0..300 {
            let (drawn, plan) = ask(&mut cache, &values, &format!("g{i}"), flags(i));
            assert_eq!(texts(&plan.root).contains(&"GOLD".to_owned()), i % 3 == 0, "g{i}");
            assert_eq!(drawn.ext.as_ref().and_then(|d| d.get("x", "hours")), Some(&json!(i)), "its own text value");
        }
        assert_eq!(cache.counts, CardPlanCounts { plans: 4, games: 300, signatures: 300 }, "at most M x flag combinations");
        for _ in 0..3 {
            for i in 0..300 {
                ask(&mut cache, &values, &format!("g{i}"), flags(i));
            }
        }
        assert_eq!(cache.counts, CardPlanCounts { plans: 4, games: 300, signatures: 300 }, "again: nothing built or read");
        let (a, b) = (ask(&mut cache, &values, "g0", 2).1, ask(&mut cache, &values, "g6", 2).1);
        assert!(Arc::ptr_eq(&a, &b), "one plan for the same flags and signature");

        // A flag the extension conditions do not read picks another plan but
        // asks for no signature.
        ask(&mut cache, &values, "g0", 0);
        assert_eq!(cache.counts.signatures, 300);
    }

    #[test]
    fn a_games_value_wins_over_a_global_one_on_its_cover() {
        let values = Values::from([("g".to_owned(), BTreeMap::from([("x.tier".to_owned(), json!("silver"))]))]);
        let mut cache = synced(EXT_CARD, Some(global_x(Some("gold"))), (1, 1, 1), 1);
        let (drawn, plan) = ask(&mut cache, &values, "g", 0);
        assert!(!texts(&plan.root).contains(&"GOLD".to_owned()), "its silver over the global gold");
        assert_eq!(drawn.ext.as_ref().and_then(|d| d.get("x", "tier")), Some(&json!("silver")));
        let (drawn, plan) = ask(&mut cache, &values, "other", 0);
        assert!(texts(&plan.root).contains(&"GOLD".to_owned()), "a game with none reads the global one");
        assert_eq!(drawn.ext.as_ref().and_then(|d| d.get("x", "tier")), Some(&json!("gold")));

        let mut cache = synced(EXT_CARD, Some(global_x(Some("gold"))), (1, 1, 1), 1);
        let game_data = |global: &Arc<ExtThemeData>, _: &str| {
            Arc::new(global.with_game(BTreeMap::new(), BTreeMap::from([("x.tint".to_owned(), "#222222".to_owned())])))
        };
        let (drawn, _) = cache.plan_with("g", 160., (1280., 720.), true, 8., 0, &game_data).unwrap();
        let tint = drawn.ext.as_ref().and_then(|d| d.get_color("x", "tint")).unwrap();
        assert_eq!((tint.r, tint.g, tint.b), (0x22, 0x22, 0x22), "its own colour over the global one");
    }

    #[test]
    fn a_change_of_the_games_values_drops_the_games_and_keeps_the_plans() {
        let values = Values::from([("g".to_owned(), BTreeMap::from([("x.tier".to_owned(), json!("gold"))]))]);
        let mut cache = synced(EXT_CARD, Some(global_x(None)), (1, 1, 1), 1);
        ask(&mut cache, &values, "g", 0);
        assert_eq!(cache.counts, CardPlanCounts { plans: 1, games: 1, signatures: 1 });
        let (drawn, tree) = drawn_with(EXT_CARD, Some(global_x(None)));
        cache.sync_with(drawn.clone(), tree.clone(), (1, 1, 1), 1, 160., (1280., 720.), true, 8.);
        ask(&mut cache, &values, "g", 0);
        assert_eq!(cache.counts.games, 1, "the same epochs: kept");
        cache.sync_with(drawn.clone(), tree.clone(), (1, 1, 1), 2, 160., (1280., 720.), true, 8.);
        ask(&mut cache, &values, "g", 0);
        assert_eq!(cache.counts, CardPlanCounts { plans: 1, games: 2, signatures: 2 }, "read again; its plan kept");
        cache.sync_with(drawn, tree, (1, 2, 1), 2, 160., (1280., 720.), true, 8.);
        ask(&mut cache, &values, "g", 0);
        assert_eq!(cache.counts, CardPlanCounts { plans: 2, games: 3, signatures: 3 }, "a global change: everything again");
    }

    #[test]
    fn the_plans_and_the_games_kept_are_bounded() {
        // 8 conditions: up to 256 signatures.
        let whens: String = (0..8).map(|b| format!(r#"<when expr="ext.x.b{b}"><text value="{b}"/></when>"#)).collect();
        let xml = format!(r#"<stack><widget id="card.cover"/>{whens}</stack>"#);
        let mut values = Values::new();
        for i in 0..(MAX_CARD_GAMES + 200) {
            values.insert(format!("g{i}"), (0..8).map(|b| (format!("x.b{b}"), json!(i & (1 << b) != 0))).collect());
        }
        let mut cache = synced(&xml, Some(global_x(None)), (1, 1, 1), 1);
        for i in 0..(MAX_CARD_GAMES + 200) {
            ask(&mut cache, &values, &format!("g{i}"), 0);
            assert!(cache.plans.len() <= MAX_CARD_PLANS);
            assert!(cache.games.len() <= MAX_CARD_GAMES);
        }
        let (_, plan) = ask(&mut cache, &values, "g5", 0);
        assert_eq!(texts(&plan.root), ["0", "2"], "a plan made again after a drop is the same");
    }
}
