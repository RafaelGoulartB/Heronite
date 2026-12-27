use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::CoverLabel;
use heronite_data::cover_family::CoverFamily;
use heronite_data::settings::CoverAspect;

use super::vm::{CardVm, ListItem};
use super::{card, grid_policy, list, list_row, whole_cover, CollectionView};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button_sm, ButtonKind};
use crate::ui::icon;
use heronite_i18n::tr;

pub(super) const ROW_INSET: f32 = 4.;

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type OnHover = Box<dyn Fn(&bool, &mut Window, &mut App)>;

/// Backdrop style of the list column.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ListSurface {
    /// Built-in Focus, Grid or List surface (paints the default stage gradient in Focus).
    Default,
    /// Placed inside a desktop theme's opaque `<panel>` (`library.panel`).
    ThemedSolid,
    /// Placed inside a desktop theme's translucent `<glass>` (`library.panel`).
    ThemedGlass,
}

/// A card in the list: a game with several genres, categories... has one in the
/// group of each, all in sight at once.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct CardSpot {
    group: SharedString,
    key: SharedString,
}

impl CardSpot {
    /// Tells apart the elements of a game's cards, whose own ids only have its
    /// key: GPUI keeps the pointer and the animations of an element by its id,
    /// and two with the same one flip each other's hover at every move.
    fn element_id(&self) -> ElementId {
        ElementId::Name(format!("spot-{}-{}", self.group, self.key).into())
    }
}

impl CollectionView {
    pub(super) fn list_column_width(viewport_w: f32) -> (f32, usize) {
        if viewport_w <= 780. {
            (theme::LIST_COL_W_SM, 1)
        } else if viewport_w <= 1100. {
            (theme::LIST_COL_W_MD, 2)
        } else {
            (theme::LIST_COL_W, 3)
        }
    }

    /// The Focus list shows one game per row (`focusList`), not covers.
    pub(super) fn focus_rows(&self) -> bool {
        !self.ui.mode.uses_drawer() && self.ui.focus_list
    }

    pub(super) fn cover_h(&self) -> f32 {
        self.card_w * self.card_aspect
    }

    /// Settings → Appearance → "Cover aspect" of the cards.
    pub(super) fn set_card_shape(&mut self, shape: CoverAspect) {
        self.card_shape = shape;
        self.card_aspect = card_aspect(shape);
    }

    pub(super) fn card_widen(&self) -> f32 {
        (1.5 / self.card_aspect).sqrt()
    }

    /// Size the covers are requested at.
    fn cover_request(&self) -> (f32, f32) {
        if self.focus_rows() {
            return (list_row::THUMB_W, list_row::THUMB_W * self.cover_aspect);
        }
        if !self.ui.mode.uses_drawer() {
            return (self.card_w, self.cover_h());
        }
        let w = (self.card_w / 16.).ceil() * 16.;
        (w, w * self.card_aspect)
    }

    fn card_art(
        &mut self,
        key: &SharedString,
        cover_key: &SharedString,
        w: f32,
        h: f32,
        scale: f32,
        whole: bool,
    ) -> (Option<ImageSource>, bool) {
        let size = ((w * scale).round() as u32, (h * scale).round() as u32);
        let pick = self.family_art(key, cover_key, self.card_shape.family(), size, 100, "b", whole);
        (pick.src, pick.failed)
    }

    pub(super) fn cover(&mut self, key: &SharedString, w: f32, h: f32, scale: f32, priority: i32) -> Option<ImageSource> {
        self.tall_cover(key, w, h, scale, priority, false)
    }

    pub(super) fn tall_cover(&mut self, key: &SharedString, w: f32, h: f32, scale: f32, priority: i32, whole: bool) -> Option<ImageSource> {
        let (pw, ph) = ((w * scale).round() as u32, (h * scale).round() as u32);
        let id = cover_id(key, w, h, scale, whole);
        let variant = whole_cover::variant(whole).0;
        let art = &self.art;
        let still = self.images.get_or_request(&id, || art.cover(key), pw, ph, variant, priority);
        self.live_cover(&id, still, |art| art.cover(key)).map(ImageSource::Render)
    }

    fn render_item(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.items.get(ix).copied() else {
            return div().into_any_element();
        };
        match item {
            ListItem::Header { group } => {
                let g = &self.groups[group];
                let gid = g.id.clone();
                let pick = self.group_pick(&gid, cx);
                let header = list::group_header(g, pick)
                    .id(SharedString::from(format!("group-{gid}")))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_group_fold(&gid, cx)));
                let m = self.list_metrics();
                // Pinned: the copy over the list stands in for it, otherwise
                // both show, a few pixels apart, while it scrolls under.
                let stuck = self.stuck_group == Some(group);
                div().pl(px(m.pad_l)).pr(px(m.pad_r)).when(stuck, |d| d.opacity(0.)).child(header).into_any_element()
            }
            ListItem::Row { group, start } if self.ui.mode == super::CollectionMode::List => {
                let g = &self.groups[group];
                let c = g.cards[start].clone();
                let spot = CardSpot { group: g.id.clone(), key: c.key.clone() };
                let (pt, pb) = self.row_padding(group, start);
                let (on_select, on_hover, _) = self.card_listeners(&spot, cx);
                let row = self.table_row(&c, window.scale_factor()).id(("table-row", ix)).on_click(on_select).on_hover(on_hover);
                let el = self.with_context_menu(spot, row.into_any_element(), cx);
                div().pt(px(pt)).pb(px(pb)).child(el).into_any_element()
            }
            ListItem::Row { group, start } if self.focus_rows() => {
                let g = &self.groups[group];
                let c = g.cards[start].clone();
                let spot = CardSpot { group: g.id.clone(), key: c.key.clone() };
                let (pt, pb) = self.row_padding(group, start);
                let m = self.list_metrics();
                div()
                    .pl(px(m.pad_l - ROW_INSET))
                    .pr(px(m.pad_r - ROW_INSET))
                    .pt(px(pt))
                    .pb(px(pb))
                    .child(self.render_row(c, spot, window.scale_factor(), cx))
                    .into_any_element()
            }
            ListItem::Row { group, start } => {
                let (gid, cards): (SharedString, Vec<Arc<CardVm>>) = {
                    let g = &self.groups[group];
                    (g.id.clone(), g.cards[start..(start + self.columns).min(g.cards.len())].to_vec())
                };
                let (pt, pb) = self.row_padding(group, start);
                let m = self.list_metrics();
                let mut row = div().flex().pl(px(m.pad_l)).pr(px(m.pad_r)).gap(px(m.gap_x)).pt(px(pt)).pb(px(pb));
                if grid_policy::centred(&self.ui) {
                    row = row.w_full().justify_center();
                }
                let scale = window.scale_factor();
                let arts: Vec<_> = cards.iter().map(|c| self.card_cover_art(c, scale)).collect();
                // "Whole cover": the row's covers of a family share a height.
                let shelf =
                    whole_cover::on().then(|| whole_cover::Shelf::of(arts.iter().map(|a| a.0.as_ref()), self.card_w, self.cover_h()));
                // The desktop theme's card plan, cached per (theme, geometry, flags and, for a
                // layout that reads extension data, the game's signature).
                let area = crate::ui::content_size(window);
                let viewport = (f32::from(area.width), f32::from(area.height));
                let has_theme_card = self.theme_card_cache.sync(self.card_w, viewport, self.ui.mode.uses_drawer(), card_look().radius);
                for (c, (cover, no_art)) in cards.into_iter().zip(arts) {
                    let cover_box = shelf.map_or((self.card_w, self.cover_h()), |s| s.cover_box(cover.as_ref()));
                    let spot = CardSpot { group: gid.clone(), key: c.key.clone() };
                    row = row.child(self.render_card(c, spot, cover, no_art, cover_box, scale, has_theme_card.then_some(viewport), cx));
                }
                row.into_any_element()
            }
            ListItem::End => div().h(px(super::list_heights::END_H)).into_any_element(),
        }
    }

    fn card_cover_art(&mut self, c: &CardVm, scale: f32) -> (Option<ImageSource>, bool) {
        let (rw, rh) = self.cover_request();
        let whole = whole_cover::on();
        if self.card_shape.family() != CoverFamily::Tall {
            return self.card_art(&c.key, &c.cover_key, rw, rh, scale, whole);
        }
        let cover = self.tall_cover(&c.cover_key, rw, rh, scale, 100, whole);
        let failed = cover.is_none() && self.images.is_failed(&cover_id(&c.cover_key, rw, rh, scale, whole));
        (cover, failed)
    }

    /// `theme_viewport`: the window's content size when the theme provides a card layout.
    #[allow(clippy::too_many_arguments, reason = "the card's picture and place, as the row has them")]
    fn render_card(
        &mut self,
        c: Arc<CardVm>,
        spot: CardSpot,
        cover: Option<ImageSource>,
        no_art: bool,
        cover_box: (f32, f32),
        scale: f32,
        theme_viewport: Option<(f32, f32)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = c.key.clone();
        let cover_h = self.cover_h();
        let mut look = card_look();
        let a = theme::appearance();
        // The grid's own choice of what goes under the covers.
        let title = if self.ui.mode.uses_drawer() {
            look.caption = self.ui.grid_label.info();
            self.ui.grid_label.title()
        } else {
            look.stores_inset = FOCUS_STORES_INSET;
            a.cover_label == CoverLabel::Title
        };
        let (on_select, on_hover, on_play) = self.card_listeners(&spot, cx);
        let selected = self.selected.as_ref() == Some(&key);
        let state = card::CardState {
            vm: &c,
            cover,
            no_art,
            width: self.card_w,
            cover_h,
            cover_box,
            title,
            selected,
            hovered: self.hovered.as_ref() == Some(&spot),
            leaving: self.leaving.as_ref() == Some(&spot),
            grey_uninstalled: self.grey_uninstalled,
            pick: self.sel.active().then(|| self.sel.contains(&key)),
            epic: self.epic_card(&key, cx),
            categories: if look.categories.is_some() { self.card_categories(&key) } else { Vec::new() },
            stores: if look.stores { self.card_stores(&key) } else { Vec::new() },
            look,
            scale,
        };
        let el = match theme_viewport.and_then(|viewport| {
            self.theme_card_cache.plan(
                &key,
                self.card_w,
                viewport,
                self.ui.mode.uses_drawer(),
                look.radius,
                selected,
                c.installed,
                c.playing,
                c.favourite,
                !no_art,
            )
        }) {
            Some((drawn, plan)) => {
                let status = if plan.has_status_dot { self.card_status_colour(&key) } else { None };
                let mut images = std::collections::HashMap::new();
                for spec in &plan.contents.images {
                    let src = match spec {
                        heronite_themes::layout::ImageSourceSpec::Theme(rel) => {
                            self.theme_picture(&drawn, rel, self.card_w, cover_h.max(64.), scale)
                        }
                        heronite_themes::layout::ImageSourceSpec::GameCover => state.cover.clone(),
                        _ => None,
                    };
                    if let Some(src) = src {
                        images.insert(spec.clone(), src);
                    }
                }
                let theme_card = card::ThemeCard { drawn: &drawn, plan: &plan, status, images };
                card::theme_card(state, theme_card, on_select, on_hover, on_play)
            }
            None => card::card(state, on_select, on_hover, on_play),
        };
        self.with_context_menu(spot, el, cx)
    }

    fn card_status_colour(&self, key: &str) -> Option<Hsla> {
        let lib = self.lib.as_ref()?;
        let game = lib.get(key)?;
        let status = heronite_data::status::display_status(game.status_raw.as_deref(), &lib.statuses)?;
        Some(theme::status_color_of(status).into())
    }

    fn card_stores(&self, key: &str) -> Vec<Icon> {
        let a = theme::appearance();
        if a.cover_stores_hide_grouped && self.ui.group_by == heronite_data::GroupBy::Store {
            return Vec::new();
        }
        let mut games = self.with_copies(key);
        if let Some(i) = games.iter().position(|g| g.key == key) {
            games[..=i].rotate_right(1);
        }
        let mut icons = super::store_badges::game_icons(&games);
        if !a.cover_stores_all {
            icons.truncate(1);
        }
        icons
    }

    fn render_row(&mut self, c: Arc<CardVm>, spot: CardSpot, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let key = c.key.clone();
        let (rw, rh) = self.cover_request();
        let cover = self.cover(&c.cover_key, rw, rh, scale, 100);
        let (on_select, on_hover, on_play) = self.card_listeners(&spot, cx);
        let el = list_row::row(
            list_row::RowState {
                vm: &c,
                cover,
                width: self.card_w,
                thumb_h: rh,
                selected: self.selected.as_ref() == Some(&key),
                hovered: self.hovered.as_ref() == Some(&spot),
                grey_uninstalled: self.grey_uninstalled,
                pick: self.sel.active().then(|| self.sel.contains(&key)),
                epic: self.epic_card(&key, cx),
                look: card_look(),
            },
            on_select,
            on_hover,
            on_play,
        );
        self.with_context_menu(spot, el, cx)
    }

    fn card_listeners(&self, spot: &CardSpot, cx: &mut Context<Self>) -> (OnClick, OnHover, OnClick) {
        let (k1, spot, k3) = (spot.key.clone(), spot.clone(), spot.key.clone());
        (
            Box::new(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.card_clicked(k1.clone(), ev, window, cx);
                cx.notify();
            })),
            Box::new(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hovered = Some(spot.clone());
                } else if this.hovered.as_ref() == Some(&spot) {
                    this.hovered = None;
                    this.leaving = Some(spot.clone());
                }
                cx.notify();
            })),
            Box::new(cx.listener(move |this, _, _, cx| {
                this.primary_action(&k3, cx);
                cx.notify();
            })),
        )
    }

    /// The card `el` in its place, with the game's context menu on a right click.
    fn with_context_menu(&self, spot: CardSpot, el: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(spot.element_id())
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.open_context_menu(spot.key.clone(), ev.position, cx);
                }),
            )
            .child(el)
            .into_any_element()
    }

    pub(super) fn sticky(&self) -> Option<(usize, f32)> {
        let top = self.list_state.logical_scroll_top();
        let item = self.items.get(top.item_ix)?;
        let group = match *item {
            ListItem::Header { group } => {
                if top.offset_in_item <= px(0.) {
                    return None; // header itself is at the top, not stuck
                }
                group
            }
            ListItem::Row { group, .. } => group,
            ListItem::End => return None,
        };
        if !self.groups[group].show_header {
            return None;
        }
        let next_header =
            self.items[top.item_ix + 1..].iter().position(|it| matches!(it, ListItem::Header { .. })).map(|p| top.item_ix + 1 + p);
        let mut shift = 0.;
        if let Some(nh) = next_header {
            let vp = self.list_state.viewport_bounds();
            if let Some(b) = self.list_state.bounds_for_item(nh) {
                let dist = f32::from(b.origin.y - vp.origin.y);
                if dist < list::GROUP_HEADER_H {
                    shift = dist - list::GROUP_HEADER_H;
                }
            }
        }
        Some((group, shift))
    }

    pub(super) fn render_list_column(&mut self, list_w: f32, surface: ListSurface, cx: &mut Context<Self>) -> Div {
        let themed = surface != ListSurface::Default;
        // The list's padding lives inside each row: GPUI clips list content to
        // the list bounds, and the selection ring sits 2px outside the cover.
        // GPUI uses the list's trailing padding for both its scroll limit
        // and scroll_to_reveal_item, while still painting the rows behind
        // the overlay. Opening the panel does not request a reveal.
        let overlap = self.grid_bar_overlap();
        let rows = list(self.list_state.clone(), cx.processor(Self::render_item)).size_full().when(overlap > px(0.), |l| l.pb(overlap));
        let list_el = div().size_full().child(rows);
        let wheel_layer = self.wheel_layer(cx);
        let list_scrollbar = crate::ui::scrollbar_draggable(
            "list-scrollbar",
            self.list_state.scroll_px_offset_for_scrollbar().y,
            self.list_scroll_max(),
            self.list_state.viewport_bounds().size.height,
            {
                let (state, weak) = (self.list_state.clone(), cx.entity().downgrade());
                move |distance, _, cx| {
                    state.set_offset_from_scrollbar(point(px(0.), px(-distance)));
                    weak.update(cx, |_, cx| cx.notify()).ok();
                }
            },
            Some(Rc::new({
                let state = self.list_state.clone();
                move |started| {
                    if started {
                        state.scrollbar_drag_started();
                    } else {
                        state.scrollbar_drag_ended();
                    }
                }
            })),
        );
        // Games exist, but the search and the filters leave none.
        let no_match = self.lib.as_ref().is_some_and(|lib| !lib.games.is_empty()) && self.groups.iter().all(|g| g.cards.is_empty());
        let m = self.list_metrics();
        let grid = self.ui.mode.uses_drawer();
        let rows = self.focus_rows();
        let sticky = self.sticky();
        self.stuck_group = sticky.map(|(g, _)| g);
        let sticky = sticky.map(|(g, shift)| {
            let gid = self.groups[g].id.clone();
            let pick = self.group_pick(&gid, cx);
            // Clickable like the header it stands in for, which is out of
            // reach above the list; the shade under it is not.
            let header = list::group_header(&self.groups[g], pick)
                .id(SharedString::from(format!("group-pinned-{gid}")))
                .block_mouse_except_scroll()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_group_fold(&gid, cx)));
            div()
                .absolute()
                .top(px(shift))
                .left_0()
                .right_0()
                .pl(px(m.pad_l))
                .pr(px(m.pad_r))
                .child(if self.ui.mode == super::CollectionMode::List {
                    div().absolute().inset_0().bg(theme::glass_fill_solid())
                } else if surface == ListSurface::ThemedGlass && !grid {
                    list::stuck_scrim_glass()
                } else if surface == ListSurface::ThemedSolid && !grid {
                    list::stuck_scrim_themed()
                } else if rows {
                    list::stuck_scrim_rows()
                } else {
                    list::stuck_scrim(grid)
                })
                .child(header)
        });
        div()
            .relative()
            .when(themed, |d| d.flex_1().min_w_0().w_full())
            .when(!themed, |d| d.w(px(list_w)).flex_none())
            .h_full()
            // A pinned header pushed up by the next one stays in the column
            // (the list already clips its rows here).
            .overflow_hidden()
            // The grid sits on the stage's own scrims; a themed library panel paints its own.
            .when(!grid && !themed, |d| {
                d.bg(linear_gradient(
                    90.,
                    linear_color_stop(theme::stage_ink_a(0.28), 0.),
                    linear_color_stop(theme::stage_ink_a(0.1), 0.72),
                ))
            })
            .child(list_el)
            .child(wheel_layer)
            .children(sticky)
            .children(list_scrollbar)
            .when(no_match, |d| d.child(self.render_no_match(cx)))
    }

    fn group_pick(&self, gid: &SharedString, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (n, total) = self.sel.active().then(|| self.group_selection(gid)).flatten()?;
        let tri = if n == 0 {
            super::selection::Tri::None
        } else if n == total {
            super::selection::Tri::All
        } else {
            super::selection::Tri::Some
        };
        let gid = gid.clone();
        Some(
            div()
                .id(SharedString::from(format!("group-pick-{gid}")))
                .relative()
                .ml(px(6.))
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(22.))
                .pl(px(3.))
                .pr(px(9.))
                .rounded_full()
                .bg(theme::ink_a(0.05))
                .text_size(px(12.))
                .font_weight(theme::W_REGULAR)
                .text_color(theme::text_muted())
                .cursor_pointer()
                .hover(|s| s.bg(theme::ink_a(0.1)).text_color(theme::text_bright()))
                .child(super::dock::tri_mark(tri).size(px(16.)))
                .child(if n == total { tr!("Unselect group") } else { tr!("Select group") })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_group_selection(&gid);
                    cx.notify();
                })),
        )
    }

    /// The list when the search and the filters hide every game.
    fn render_no_match(&self, cx: &mut Context<Self>) -> Div {
        let filtered = self.filters_on() > 0;
        let hint = if filtered { tr!("Try another search, or clear the filters.") } else { tr!("Try another name.") };
        div()
            .absolute()
            .top(px(48.))
            .left_0()
            .right_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .px(px(24.))
            .child(icon(Icon::FaSearch, px(26.), theme::text_dim()))
            .child(
                div()
                    .mt(px(4.))
                    .text_size(px(15.))
                    .font_weight(theme::W_BOLD)
                    .text_color(theme::text_primary())
                    .child(tr!("No games match")),
            )
            .child(div().text_center().text_size(px(13.)).text_color(theme::text_muted()).child(hint))
            .child(div().mt(px(6.)).child(button_sm("no-match-clear", ButtonKind::Glass, tr!("Show all games")).on_click(cx.listener(
                |this, _, window, cx| {
                    this.search.clear();
                    this.search_input.update(cx, |s, cx| s.set_value("", window, cx));
                    this.ui.clear_filters();
                    this.save_ui();
                    this.refresh_groups();
                    cx.notify();
                },
            ))))
    }
}

const FOCUS_STORES_INSET: f32 = 3.;

/// How every card looks, from Settings → Appearance → Covers.
fn card_look() -> card::CardLook {
    let a = theme::appearance();
    card::CardLook {
        radius: a.cover_corners.radius(),
        hover: a.cover_hover,
        badges: a.cover_badges,
        caption: !matches!(a.cover_label, CoverLabel::Title | CoverLabel::Nothing),
        categories: a.cover_categories.then_some(a.category_style),
        stores: a.cover_stores,
        stores_inset: 6.,
    }
}

/// Height / width of a card of `shape`.
pub(super) fn card_aspect(shape: CoverAspect) -> f32 {
    match shape {
        CoverAspect::Steam => 3. / 2.,
        CoverAspect::Igdb => 4. / 3.,
        CoverAspect::Gog => 15. / 11.,
        CoverAspect::Square => 1.,
        CoverAspect::Dvd => 7. / 5.,
        CoverAspect::Banner => 9. / 16.,
    }
}

/// Image id of a cover at a size (one texture per size), cropped or `whole`.
pub(super) fn cover_id(key: &SharedString, w: f32, h: f32, scale: f32, whole: bool) -> SharedString {
    let (pw, ph) = ((w * scale).round() as u32, (h * scale).round() as u32);
    format!("c:{key}:{pw}x{ph}{}", whole_cover::variant(whole).1).into()
}
