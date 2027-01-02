use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::ui_state::{DrawerMode, FocusCoverSize, GridPolicy, GRID_COVER_W};

use super::grid_policy;
use super::vm::ListItem;
use super::{CollectionMode, CollectionView};
use crate::theme;

const GRID_PAD: f32 = 22.;
const GRID_GAP_X: f32 = 16.;
const GRID_GAP_Y: f32 = 20.;
/// Default drawer width; narrow windows get less (see [`drawer_width`]).
const DRAWER_W: f32 = 480.;
/// Space around the drawer (and between it and the grid).
pub(super) const DRAWER_INSET: f32 = 10.;

/// Bringing the list to the selected game, coming from another page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Opening {
    #[default]
    Done,
    /// Its row goes to the top.
    Row,
    /// Then down a little, once it was drawn: the group's name over the list
    /// covers its top. How many frames it may still wait (the rows are laid
    /// out again while their height settles).
    Room(u8),
}

#[derive(Default)]
pub(super) struct GridUi {
    pub opening: Opening,
    pub drawer_closed: bool,
    /// Last loaded game and texture, to paint while a resized banner loads.
    pub last_hero: Option<(SharedString, SharedString)>,
    /// Transient: closing the bar or leaving its layout returns it to compact mode.
    pub bar_expanded: bool,
    pub bar_size: std::rc::Rc<super::grid_bar::BarSize>,
    pub menu_press: bool,
    /// Scroll the selected card into view once the new columns are laid out.
    pub reveal: bool,
}

/// Paddings and gaps of the list rows.
#[derive(Clone, Copy)]
pub(super) struct ListMetrics {
    pub pad_l: f32,
    pub pad_r: f32,
    pub gap_x: f32,
    pub gap_y: f32,
}

pub(super) fn grid_columns(width: f32, min_card: f32, gap: f32) -> (usize, f32) {
    let avail = (width - 2. * GRID_PAD).max(min_card);
    let cols = (((avail + gap) / (min_card + gap)).floor() as usize).max(1);
    let card = ((avail - gap * (cols - 1) as f32) / cols as f32).floor();
    (cols, card)
}

/// Default width of the drawer.
pub(super) fn drawer_width(viewport_w: f32) -> f32 {
    DRAWER_W.min((viewport_w * 0.47).max(360.))
}

pub(super) fn drawer_min_width(viewport_w: f32) -> f32 {
    (drawer_width(viewport_w) * 0.095).round() * 10.
}

impl CollectionView {
    pub(super) fn list_metrics(&self) -> ListMetrics {
        let k = if theme::appearance().density == heronite_data::appearance::Density::Compact { 0.5 } else { 1. };
        if self.ui.mode == CollectionMode::List {
            ListMetrics { pad_l: 12., pad_r: 12., gap_x: 0., gap_y: 0. }
        } else if self.ui.mode.uses_drawer() {
            let k = k * grid_policy::gap_factor(self.grid_policy().gap);
            ListMetrics { pad_l: GRID_PAD, pad_r: GRID_PAD, gap_x: GRID_GAP_X * k, gap_y: GRID_GAP_Y * k }
        } else {
            ListMetrics { pad_l: 13.6, pad_r: 16., gap_x: theme::CARD_GAP_X * k, gap_y: theme::CARD_GAP_Y * k }
        }
    }

    pub(super) fn grid_policy(&self) -> GridPolicy {
        let theme = theme::pack::active();
        grid_policy::effective(&self.ui, theme.as_ref().map(|t| &t.grid), &self.ext_grid)
    }

    /// The selected game shows in a bar under the grid instead of a drawer.
    pub(super) fn drawer_is_bar(&self) -> bool {
        self.grid_policy().drawer == DrawerMode::Bar
    }

    /// The drawer floats over the grid instead of taking its room.
    pub(super) fn drawer_overlays(&self) -> bool {
        self.grid_policy().drawer == DrawerMode::Overlay
    }

    pub(super) fn drawer_open(&self) -> bool {
        // While selecting several games the dock acts on them: the grid takes the whole width.
        self.ui.mode.uses_drawer() && self.focus.is_some() && !self.grid.drawer_closed && !self.sel.active()
    }

    pub(super) fn list_layout(&mut self, viewport_w: f32) -> (f32, usize) {
        if !self.ui.mode.uses_drawer() {
            let (w, cols) = self.focus_list_layout(viewport_w);
            let m = self.list_metrics();
            if self.ui.focus_list {
                self.card_w = w - m.pad_l - m.pad_r + 2. * super::list_view::ROW_INSET;
                return (w, cols);
            }
            let (cols, card) = self.focus_cards(w, cols);
            self.card_w = card;
            return (w, cols);
        }
        let policy = self.grid_policy();
        // An overlaid drawer floats over the cards: the grid keeps its columns.
        let w = if self.drawer_open() && policy.drawer == DrawerMode::Reflow {
            viewport_w - self.panel_width(super::resize::Panel::Drawer, viewport_w) - 2. * DRAWER_INSET
        } else {
            viewport_w
        };
        if self.ui.mode == CollectionMode::List {
            self.card_w = w;
            return (w, 1);
        }
        let gap = self.list_metrics().gap_x;
        let widen = self.card_widen();
        let fixed = policy.columns.and_then(|n| {
            let avail = (w - 2. * GRID_PAD).max(0.);
            grid_policy::fixed_card_width(avail, n, gap, GRID_COVER_W.0 * widen, GRID_COVER_W.1 * widen).map(|card| (usize::from(n), card))
        });
        let (cols, card) = fixed.unwrap_or_else(|| grid_columns(w, self.ui.grid_cover_w * widen, gap));
        self.card_w = card;
        (w, cols)
    }

    fn focus_cards(&self, w: f32, cols: usize) -> (usize, f32) {
        let m = self.list_metrics();
        let room = w - m.pad_l - m.pad_r;
        let widen = self.card_widen();
        let base =
            if (widen - 1.).abs() < 0.01 { cols } else { (((room + m.gap_x) / (theme::CARD_W * widen + m.gap_x)).floor() as usize).max(1) };
        let cols = match self.ui.focus_cover_size {
            FocusCoverSize::Small => base + 1,
            FocusCoverSize::Medium => base,
            FocusCoverSize::Large => base.saturating_sub(1).max(1),
        };
        if cols == base && (widen - 1.).abs() < 0.01 {
            return (cols, theme::CARD_W);
        }
        (cols, ((room - m.gap_x * (cols - 1) as f32) / cols as f32).floor())
    }

    pub(super) fn set_mode(&mut self, mode: CollectionMode, cx: &mut Context<Self>) {
        if self.show_mode(mode, cx) {
            self.save_ui();
        }
    }

    pub(super) fn show_mode(&mut self, mode: CollectionMode, cx: &mut Context<Self>) -> bool {
        if self.ui.mode == mode {
            return false;
        }
        self.ui.mode = mode;
        self.table.clear_cursor();
        // Enter List with the columns in view. Selecting a row opens the drawer.
        self.grid.drawer_closed = mode == CollectionMode::List || !self.ui.grid_open_on_select;
        self.row_heights.clear_core();
        self.grid.bar_expanded = false;
        self.grid.reveal = true;
        self.focus_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
        true
    }

    pub(super) fn start_theme(&mut self, start: heronite_themes::manifest::StartView, cx: &mut Context<Self>) {
        let (mode, rows) = (self.ui.mode, self.ui.focus_list);
        self.ui.start_theme(start.mode, start.rows);
        let (to_mode, to_rows) = (self.ui.mode, self.ui.focus_list);
        if to_mode != mode {
            self.ui.mode = mode;
            self.show_mode(to_mode, cx);
        }
        if to_rows != rows {
            // The rows change height even when the columns stay the same.
            self.rebuild_items();
            self.grid.reveal = true;
        }
        self.save_ui();
        cx.notify();
    }

    /// The Focus list as rows or as covers.
    pub(super) fn set_focus_list(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.ui.focus_list == on {
            return;
        }
        self.ui.focus_list = on;
        self.save_ui();
        // The rows change height even when the columns stay the same.
        self.rebuild_items();
        self.grid.reveal = true;
        cx.notify();
    }

    pub(super) fn grid_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.list_free() || !self.focus_handle.is_focused(window) || ev.keystroke.modifiers.modified() {
            return false;
        }
        match ev.keystroke.key.as_str() {
            "enter" => {
                let Some(key) = self.selected.clone() else { return false };
                // In the grid the drawer shows the game the key acts on.
                if self.ui.mode.uses_drawer() {
                    self.grid.drawer_closed = false;
                }
                self.enter_primary(&key, window, cx);
                true
            }
            "escape" if self.drawer_open() => {
                self.grid.drawer_closed = true;
                true
            }
            _ => false,
        }
    }

    /// Enter on a game: what its big button does, Play or Install.
    pub(super) fn enter_primary(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(app) = self.lib.as_ref().and_then(|l| l.get(key)).map(|g| g.app_name.clone()) else { return false };
        if self.playing.contains_key(&app) || self.preparing.contains_key(&app) || self.primary_hidden(key) {
            return false;
        }
        self.install_or_play(key, window, cx);
        true
    }

    pub(super) fn grid_neighbour(&self, dx: i32, dy: i32) -> Option<SharedString> {
        let rows: Vec<(usize, usize)> = self
            .items
            .iter()
            .filter_map(|it| match *it {
                ListItem::Row { group, start } => Some((group, start)),
                _ => None,
            })
            .collect();
        let len = |ri: usize| {
            let (g, s) = rows[ri];
            (self.groups[g].cards.len() - s).min(self.columns)
        };
        let card = |ri: usize, col: usize| {
            let (g, s) = rows[ri];
            self.groups[g].cards[s + col].key.clone()
        };
        let here = self.selected.as_ref().and_then(|sel| {
            (0..rows.len()).find_map(|ri| {
                let (g, s) = rows[ri];
                self.groups[g].cards[s..s + len(ri)].iter().position(|c| &c.key == sel).map(|col| (ri, col))
            })
        });
        let Some((ri, col)) = here else {
            let folded = self.selected.as_ref().and_then(|sel| self.groups.iter().position(|g| g.cards.iter().any(|c| &c.key == sel)));
            return match folded {
                Some(g) if dx > 0 || dy > 0 => rows.iter().position(|r| r.0 > g).map(|ri| card(ri, 0)),
                Some(g) => rows.iter().rposition(|r| r.0 < g).map(|ri| card(ri, len(ri) - 1)),
                None => (!rows.is_empty()).then(|| card(0, 0)),
            };
        };
        let (ri, col) = if dx > 0 {
            if col + 1 < len(ri) {
                (ri, col + 1)
            } else if ri + 1 < rows.len() {
                (ri + 1, 0)
            } else {
                return None;
            }
        } else if dx < 0 {
            if col > 0 {
                (ri, col - 1)
            } else if ri > 0 {
                (ri - 1, len(ri - 1) - 1)
            } else {
                return None;
            }
        } else {
            let mut next = ri as i32 + dy;
            if dy.abs() > 1 {
                next = next.clamp(0, rows.len() as i32 - 1);
            }
            if next < 0 || next as usize >= rows.len() || next as usize == ri {
                return None;
            }
            let next = next as usize;
            (next, grid_policy::vertical_column(&self.ui, col, len(ri), len(next)))
        };
        Some(card(ri, col))
    }

    pub(super) fn build_ext_widgets(
        &self,
        target: heronite_ext::manifest::WidgetTarget,
        vm: &super::vm::FocusVm,
        layout: Option<(&heronite_themes::layout::LayoutNode, bool)>,
        cx: &mut Context<Self>,
    ) -> super::game_panels::GameWidgetSet {
        use crate::ui::hui::{contribution_slot, Contribution};
        let game_key = vm.key.as_ref();
        let mut slot_key = "";
        let mut items = Vec::new();
        let manifests = crate::ui::hui::cached_manifests();
        for m in &manifests {
            for w in &m.contributes.widgets {
                if w.targets.contains(&target) {
                    let (slot, item_id) = contribution_slot(Contribution::Widget(target), &m.id, &w.id);
                    slot_key = slot;
                    items.push((item_id, (m, w)));
                }
            }
        }
        // Preferences win. Use the full id to break ties, independent of installation order.
        items.sort_by(|a, b| a.0.cmp(&b.0));
        let ordered = crate::ui::hui::slots::filter_and_order(slot_key, items);
        if ordered.is_empty() {
            return Default::default();
        }
        let ext_data = std::cell::LazyCell::new(|| crate::services::extensions::theme_data(Some(game_key)));
        let mut out = super::game_panels::GameWidgetSet::default();
        let mut claimed = Vec::new();
        let places = crate::theme::ext_sections();
        for (full_id, (manifest, spec)) in ordered {
            // Switched off in Settings → Appearance → Game sections: not run.
            let panel = spec.replaced();
            if let Some(panel) = panel {
                if claimed.contains(&panel) || !super::game_panels::eligible(panel, vm, layout, &full_id) {
                    continue;
                }
                claimed.push(panel);
            } else if places.hidden(&full_id) {
                continue;
            }
            // The widget's own surface, live.
            use crate::ui::hui::widgets::{widget_view_for, WidgetShown};
            let live = match spec.surface.as_deref() {
                Some(surf) => widget_view_for(&manifest.id, &spec.id, surf, target, Some(game_key), panel, cx),
                None => WidgetShown::Pending,
            };
            let (body, actions) = match live {
                WidgetShown::Live { body, actions } => (body, actions),
                // Nothing for this game: no room taken.
                WidgetShown::Empty => continue,
                // Published extension data is not a successful replacement frame.
                WidgetShown::Pending if panel.is_some() => continue,
                WidgetShown::Pending => match ext_data_rows(&manifest.id, ext_data.as_deref()) {
                    Some(rows) => (rows, Vec::new()),
                    None => continue,
                },
            };
            let title = spec.label.clone().unwrap_or_else(|| manifest.name.clone()).into();
            let source = panel.map(|_| {
                let owner = heronite_i18n::tr!("Extension · {name}", name = &manifest.name);
                div()
                    .id(SharedString::from(format!("panel-source-{full_id}")))
                    .flex_none()
                    .aria_label(owner.clone())
                    .child(crate::ui::icon(crate::icons::Icon::Extension, px(15.), theme::text_muted()))
                    .tooltip(crate::ui::tooltip(owner))
                    .into_any_element()
            });
            let part = ExtWidgetPart { title, source, body, actions };
            out.insert(full_id, panel, layout.is_none_or(|(_, auto)| auto), part);
        }
        out
    }
}

pub(super) struct ExtWidgetPart {
    pub title: SharedString,
    /// Host attribution beside the title when taking over a native panel.
    pub source: Option<AnyElement>,
    pub body: AnyElement,
    /// Its title's icon buttons (a refresh), at the title's right.
    pub actions: Vec<AnyElement>,
}

pub(super) fn ext_data_rows(ext_id: &str, data: Option<&heronite_themes::ExtThemeData>) -> Option<AnyElement> {
    let mut pairs: Vec<heronite_ext::hui::KvPair> = Vec::new();
    let prefix = format!("{ext_id}.");
    for (k, v) in data.iter().flat_map(|d| d.game.iter().chain(d.global.iter())) {
        let Some(short) = k.strip_prefix(&prefix) else { continue };
        if pairs.iter().any(|p| p.label == short) {
            continue;
        }
        let text = match v {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Bool(b) => b.to_string(),
            serde_json::Value::Number(n) => n.to_string(),
            _ => continue,
        };
        pairs.push(heronite_ext::hui::KvPair { label: short.to_owned(), value: text, tone: heronite_ext::hui::Tone::Neutral });
        if pairs.len() >= 4 {
            break;
        }
    }
    if pairs.is_empty() {
        return None;
    }
    let nodes = [heronite_ext::hui::HuiNode::Kv { id: format!("ext:{ext_id}:data"), items: pairs }];
    Some(crate::ui::hui::render_widget_nodes(&nodes))
}
