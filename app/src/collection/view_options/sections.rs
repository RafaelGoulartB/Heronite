//! The "Sections" tab: the blocks of a game's page, dragged into another
//! order. The page behind takes each new order while the chip is held.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::{Block, DlcView, ExtSections, Section, Sections};
use heronite_data::settings::{self, StoreMediaKinds};
use heronite_i18n::tr;
use heronite_themes::LayoutTarget;

use super::widgets::{chip, kicker, note, option_row, segments};
use super::Held;
use crate::collection::focus::{block_key, in_side_column, Arrangement};
use crate::collection::{theme_layout, CollectionView};
use crate::icons::Icon;
use crate::pages::settings::appearance::{ext_section_labels, section_label};
use crate::theme;
use crate::ui::controls::toggle;
use crate::ui::flip::flip;
use crate::ui::icon;

/// How long a section keeps its frame after it is shown or dropped.
const LIT: Duration = Duration::from_millis(900);

/// The payload of the drag.
struct SectionDrag;

/// The section in hand.
pub(super) struct Dragged {
    block: Block,
    /// The order it goes back to on Esc.
    before: (Sections, Arc<ExtSections>),
}

/// A section the page scrolls to.
pub(super) struct Follow {
    key: SharedString,
    last: Instant,
    /// Frames left to find it: a section just shown is not laid out yet.
    tries: u8,
}

/// What follows the pointer.
struct SectionGhost {
    label: SharedString,
    ext: bool,
}

impl Render for SectionGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        section_chip(true, self.ext, self.label.clone())
            .font_family(theme::font_body())
            .bg(theme::glass_fill_solid())
            .border_color(theme::accent())
            .shadow(theme::glass_shadow_sm())
    }
}

fn section_chip(on: bool, ext: bool, label: SharedString) -> Div {
    let faint = if on { theme::ink_a(0.5) } else { theme::ink_a(0.35) };
    chip(on)
        .h(px(28.))
        .pl(px(6.))
        .pr(px(11.))
        .gap(px(4.))
        .text_size(px(12.5))
        .when(!on, |d| d.border_dashed())
        .child(icon(Icon::DragIndicator, px(14.), faint))
        .children(ext.then(|| icon(Icon::Extension, px(13.), faint)))
        .child(label)
}

/// Whether the chip laid out at `chip` comes before one held at `at`, the
/// rows read from the top and from the left.
fn comes_before(chip: Bounds<Pixels>, at: Point<Pixels>) -> bool {
    let between_rows = px(3.);
    if at.y > chip.bottom() + between_rows {
        return true;
    }
    at.y >= chip.top() - between_rows && at.x > chip.center().x
}

impl CollectionView {
    /// What the page needs to move its sections with the menu.
    pub(in crate::collection) fn arrangement(&self) -> Arrangement {
        Arrangement { epoch: self.view_look.epoch, places: self.view_look.page.clone(), lit: self.view_look.lit.clone() }
    }

    /// The page shows its sections in two columns: the menu then has two groups.
    pub(in crate::collection) fn note_section_columns(&mut self, two: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.view_look.two_columns, two) != two && self.display_menu_open() {
            cx.notify();
        }
    }

    pub(super) fn sections_tab(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let a = theme::appearance();
        let target = if self.ui.grid_view { LayoutTarget::Drawer } else { LayoutTarget::Focus };
        let hint = if theme_layout::layout_of(target).is_some() {
            tr!("The theme in use places the sections itself. Click to show or hide.")
        } else {
            tr!("Drag to change the order. Click to show or hide.")
        };
        let exts = ext_section_labels();
        let places = theme::ext_sections();
        let columns = section_columns(self.view_look.two_columns && !self.ui.grid_view);
        let two = columns.len() > 1;
        let all = columns.iter().flat_map(|(_, c)| c);
        let shown = |b: &Block| match b {
            Block::Own(s) => a.sections.shown(*s),
            Block::Ext(id) => !places.hidden(id),
        };
        let count = tr!("{shown} of {total} shown", shown = all.clone().filter(|b| shown(b)).count(), total = all.count());
        let mut order = div()
            .id("sections-order")
            .flex()
            .flex_col()
            .gap(px(8.))
            .on_drag_move::<SectionDrag>(
                cx.listener(|this, ev: &DragMoveEvent<SectionDrag>, window, cx| this.drag_section(ev.event.position, window, cx)),
            )
            .child(kicker(tr!("Game sections"), Some(count)))
            .child(note(hint));
        for (side, blocks) in columns {
            if two {
                order = order.child(note(if side { tr!("Side column") } else { tr!("Main column") }));
            }
            let mut chips = div().flex().flex_wrap().gap(px(6.));
            for block in blocks {
                let (label, ext) = match &block {
                    Block::Own(s) => (SharedString::from(section_label(*s)), false),
                    Block::Ext(id) => (exts.iter().find(|(x, ..)| x == id).map(|(_, l, _)| l.clone()).unwrap_or_default().into(), true),
                };
                let on = shown(&block);
                chips = chips.child(self.section_chip(block, label, on, ext, cx));
            }
            order = order.child(chips);
        }
        let mut out = vec![self.look_row("sections", Some(Held::Sections), order)];
        if a.sections.shown(Section::Dlc) {
            let views = [(DlcView::Line, tr!("One line")), (DlcView::Card, tr!("Full card"))];
            let control = segments("dlc-view", &views, a.dlc_view, false, cx, |this, v, cx| {
                this.view_look.epoch += 1;
                this.set_look(|a| a.dlc_view = v, cx);
            });
            out.push(self.look_row("dlc", None, option_row(tr!("DLC"), control)));
        }
        if a.sections.shown(Section::Media) {
            let (kinds, autoplay) = self.store_media_look();
            let items = [
                (StoreMediaKinds::Both, tr!("Both")),
                (StoreMediaKinds::Videos, tr!("Videos")),
                (StoreMediaKinds::Screenshots, tr!("Screenshots")),
            ];
            let control = segments("media-kinds", &items, kinds, false, cx, move |this, v, cx| this.save_store_media(v, autoplay, cx));
            out.push(self.look_row("media", None, option_row(tr!("Store media"), control)));
            if kinds.videos() {
                let row = option_row(tr!("Autoplay trailers"), toggle("media-autoplay-sw", autoplay, false))
                    .id("media-autoplay")
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.save_store_media(kinds, !autoplay, cx)));
                out.push(self.look_row("autoplay", None, row));
            }
        }
        out
    }

    fn section_chip(&mut self, block: Block, label: SharedString, on: bool, ext: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let key = block_key(&block);
        let in_hand = self.view_look.drag.as_ref().is_some_and(|d| d.block == block);
        let weak = cx.entity().downgrade();
        let (dragged, name) = (block.clone(), label.clone());
        let el = section_chip(on, ext, label)
            .id(SharedString::from(format!("section-{key}")))
            .cursor(CursorStyle::OpenHand)
            .when(in_hand, |d| d.opacity(0.28))
            .on_drag(SectionDrag, move |_, _, _, cx| {
                weak.update(cx, |this, cx| this.take_section(dragged.clone(), cx)).ok();
                cx.new(|_| SectionGhost { label: name.clone(), ext })
            })
            .on_click(cx.listener(move |this, _, window, cx| this.toggle_section(&block, window, cx)));
        flip(key, self.view_look.epoch, &self.view_look.chips, el)
    }

    fn take_section(&mut self, block: Block, cx: &mut Context<Self>) {
        self.view_look.held = Some(Held::Sections);
        self.light_section(Some(block_key(&block)), None, cx);
        self.view_look.drag = Some(Dragged { block, before: (theme::appearance().sections, theme::ext_sections()) });
        cx.notify();
    }

    /// The section in hand is at `at`: it takes the place under it.
    fn drag_section(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.view_look.drag.as_ref().map(|d| d.block.clone()) else { return };
        cx.set_active_drag_cursor_style(CursorStyle::ClosedHand, window);
        let two = self.view_look.two_columns && !self.ui.grid_view;
        let Some((side, column)) = section_columns(two).into_iter().find(|(_, c)| c.contains(&block)) else { return };
        let mut order: Vec<Block> = column.iter().filter(|b| **b != block).cloned().collect();
        let to = {
            let chips = self.view_look.chips.borrow();
            order.iter().filter(|b| chips.get(&block_key(b)).is_some_and(|r| comes_before(*r, at))).count()
        };
        order.insert(to, block.clone());
        if order == column {
            return;
        }
        let (own, places) = (theme::appearance().sections, theme::ext_sections());
        let (sections, ext) = places.arranged(&own, &ext_ids(), &order, &block, !side);
        // An extension's section cannot open the side column: nothing moved.
        if ext.blocks(&sections, &ext_ids()) == places.blocks(&own, &ext_ids()) {
            return;
        }
        theme::set_ext_sections(ext);
        self.view_look.epoch += 1;
        self.apply_look(|a| a.sections = sections, false, cx);
        self.follow_section(block_key(&block), window, cx);
    }

    /// The pointer let go of the section: its place is saved.
    pub(super) fn drop_section(&mut self, cx: &mut Context<Self>) {
        let Some(Dragged { block, before }) = self.view_look.drag.take() else { return };
        self.view_look.held = None;
        self.light_section(Some(block_key(&block)), Some(LIT), cx);
        if before != (theme::appearance().sections, theme::ext_sections()) {
            self.save_ext_sections(cx);
            self.set_look(|_| {}, cx);
        }
    }

    /// Esc while a section is dragged; false when none is.
    pub(super) fn put_section_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(Dragged { before: (sections, ext), .. }) = self.view_look.drag.take() else { return false };
        cx.stop_active_drag(window);
        self.view_look.held = None;
        self.view_look.epoch += 1;
        self.light_section(None, None, cx);
        theme::set_ext_sections((*ext).clone());
        self.apply_look(|a| a.sections = sections, false, cx);
        true
    }

    fn toggle_section(&mut self, block: &Block, window: &mut Window, cx: &mut Context<Self>) {
        self.view_look.epoch += 1;
        let key = block_key(block);
        self.view_look.page.borrow_mut().remove(&key);
        let shown = match block {
            Block::Own(s) => {
                self.set_look(|a| a.sections = a.sections.toggled(*s), cx);
                theme::appearance().sections.shown(*s)
            }
            Block::Ext(id) => {
                theme::set_ext_sections(theme::ext_sections().toggled(id));
                self.save_ext_sections(cx);
                !theme::ext_sections().hidden(id)
            }
        };
        if shown {
            self.light_section(Some(key.clone()), Some(LIT), cx);
            self.follow_section(key, window, cx);
        }
        cx.notify();
    }

    /// Frames `key` on the page, until it is changed or for `during`.
    fn light_section(&mut self, key: Option<SharedString>, during: Option<Duration>, cx: &mut Context<Self>) {
        self.view_look.lit = key;
        self.view_look.lit_task = during.map(|during| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(during).await;
                this.update(cx, |this, cx| {
                    this.view_look.lit = None;
                    cx.notify();
                })
                .ok();
            })
        });
    }

    pub(super) fn save_ext_sections(&self, cx: &mut Context<Self>) {
        let (ext, app) = (theme::ext_sections(), self.app_paths.clone());
        cx.background_spawn(async move {
            if let Err(err) = ext.save(&app) {
                log::warn!("saving appearance.json: {err:#}");
            }
        })
        .detach();
    }

    /// Scrolls the page until the section `key` is in sight.
    fn follow_section(&mut self, key: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let running = self.view_look.follow.is_some();
        self.view_look.follow = Some(Follow { key, last: Instant::now(), tries: 4 });
        if !running {
            cx.on_next_frame(window, |this, window, cx| this.tick_follow(window, cx));
        }
    }

    fn tick_follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.view_look.follow.as_mut() else { return };
        let now = Instant::now();
        let dt = now.duration_since(f.last).as_secs_f32().clamp(0.001, 0.05);
        f.last = now;
        let place = self.view_look.page.borrow().get(&f.key).copied();
        let Some(place) = place else {
            f.tries = f.tries.saturating_sub(1);
            if f.tries == 0 {
                self.view_look.follow = None;
            } else {
                cx.notify();
                cx.on_next_frame(window, |this, window, cx| this.tick_follow(window, cx));
            }
            return;
        };
        let left = f32::from(out_of_sight(place, self.focus_scroll.bounds()));
        // Exponential ease-out, as the wheel's (`scroll.rs`), a little slower.
        let step = if theme::animations() && left.abs() >= 1. { left * (1. - (-dt / 0.06).exp()) } else { left };
        let at = self.focus_scroll.offset();
        let y = (at.y - px(step)).clamp(-self.focus_scroll.max_offset().y, px(0.));
        if left == 0. || y == at.y {
            self.view_look.follow = None;
            return;
        }
        self.focus_scroll.set_offset(point(at.x, y));
        cx.notify();
        cx.on_next_frame(window, |this, window, cx| this.tick_follow(window, cx));
    }

    // Store media

    /// What "Store media" shows and whether its first trailer plays by itself.
    pub(super) fn store_media_look(&self) -> (StoreMediaKinds, bool) {
        self.settings_now().map(|s| (s.store_media_kinds, s.video_autoplay)).unwrap_or_default()
    }

    pub(super) fn save_store_media(&mut self, kinds: StoreMediaKinds, autoplay: bool, cx: &mut Context<Self>) {
        let saved = settings::save_store_media_kinds(&self.data_paths, kinds)
            .and_then(|_| settings::save_video_autoplay(&self.data_paths, autoplay));
        self.settings_saved(saved);
        // The media of a game are picked when the library loads.
        self.reload(cx);
    }
}

/// The ids of the installed extensions' sections.
fn ext_ids() -> Vec<String> {
    ext_section_labels().into_iter().map(|(id, ..)| id).collect()
}

/// The sections in order, whole or one list per column of the page (`true`: the side one).
fn section_columns(two: bool) -> Vec<(bool, Vec<Block>)> {
    let places = theme::ext_sections();
    let blocks = places.blocks(&theme::appearance().sections, &ext_ids());
    if !two {
        return vec![(false, blocks)];
    }
    let (side, main) = blocks.into_iter().partition(|b| in_side_column(b, &places));
    vec![(false, main), (true, side)]
}

/// How far `section` has to move up for a view at `view` to show its start
/// (negative: down); 0 when it does.
fn out_of_sight(section: Bounds<Pixels>, view: Bounds<Pixels>) -> Pixels {
    let margin = px(16.);
    let start = section.size.height.min(view.size.height / 2.);
    let (first, last) = (view.top() + margin, view.bottom() - margin - start);
    if section.top() < first {
        section.top() - first
    } else if section.top() > last {
        section.top() - last
    } else {
        px(0.)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{point, px, size, Bounds, Pixels};

    use super::{comes_before, out_of_sight};

    fn at(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) }
    }

    #[test]
    fn a_chip_goes_where_the_rows_are_read() {
        // Two rows: a wide chip and a narrow one, then a third.
        let chips = [at(0., 0., 120., 28.), at(126., 0., 60., 28.), at(0., 34., 80., 28.)];
        let place = |x: f32, y: f32| chips.iter().filter(|c| comes_before(**c, point(px(x), px(y)))).count();
        assert_eq!(place(10., 14.), 0);
        assert_eq!(place(70., 14.), 1);
        assert_eq!(place(180., 14.), 2);
        assert_eq!(place(5., 48.), 2);
        assert_eq!(place(300., 48.), 3);
        assert_eq!(place(-40., -90.), 0);
        assert_eq!(place(-40., 400.), 3);
    }

    #[test]
    fn the_page_scrolls_only_to_a_section_out_of_sight() {
        let view = at(0., 100., 800., 600.);
        assert_eq!(out_of_sight(at(0., 200., 800., 150.), view), px(0.));
        assert_eq!(out_of_sight(at(0., 40., 800., 150.), view), px(-76.));
        assert_eq!(out_of_sight(at(0., 900., 800., 150.), view), px(366.));
        // Taller than the view: its start is what has to be seen.
        assert_eq!(out_of_sight(at(0., 120., 800., 2000.), view), px(0.));
    }
}
