//! The grid's game bar (`DrawerMode::Bar`): the selected game in a card
//! along the window's foot, instead of the drawer at the grid's side: the
//! game's cover, its title with Play, favourite and settings under it, then
//! its numbers. Its width is the same for every game, so it does not jump
//! as the selection moves.

use std::cell::Cell;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_package::ui_parts::UiPart;

use super::grid::DRAWER_INSET;
use super::vm::FocusVm;
use super::{whole_cover, CollectionView};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{close_button, panel_button};
use crate::ui::hidden_parts::hidden;
use heronite_i18n::tr;

const PLAY_W: f32 = 150.;
/// The cover's width: as tall as the title and the buttons under it.
const THUMB_W: f32 = 48.;
/// The card's width with its numbers, and without them (narrow windows).
/// The title takes what is left and long ones are cut.
const BAR_W: f32 = 804.;
const BAR_W_SLIM: f32 = 436.;
/// Each number's width: the same columns for every game, with room for
/// longer labels ("Zuletzt gespielt").
const NUMBER_W: f32 = 96.;
/// Narrower windows leave the numbers out.
const NUMBERS_MIN_VW: f32 = 900.;

/// The expanded bar's share of the Collection's height, and the most it takes.
const EXPANDED: f32 = 0.72;
const EXPANDED_MAX_H: f32 = 780.;

/// The expanded bar's height, its foot included, in a Collection of `body` px.
pub(super) fn expanded_h(body: f32) -> f32 {
    (body * EXPANDED).min(EXPANDED_MAX_H)
}

/// Measure the outer body independently of the list's scroll padding.
#[derive(Default)]
pub(super) struct BarSize {
    pub footer: Cell<Pixels>,
    pub body: Cell<Pixels>,
    window: Cell<Pixels>,
}

impl BarSize {
    /// Account for the resize before laying out the next frame. Otherwise
    /// the old padding alone can exceed the new height when unmaximizing.
    pub fn resize(&self, height: Pixels) {
        let delta = height - self.window.replace(height);
        self.body.set((self.body.get() + delta).max(px(0.)));
    }

    /// Only the part above the reserved footer covers the list.
    fn overlap(&self) -> Pixels {
        (px(expanded_h(self.body.get().into())) - self.footer.get()).max(px(0.))
    }
}

impl CollectionView {
    pub(super) fn grid_bar_overlap(&self) -> Pixels {
        if self.ui.mode.uses_drawer() && self.grid.bar_expanded {
            self.grid.bar_size.overlap()
        } else {
            px(0.)
        }
    }

    pub(super) fn visible_list_height(&self) -> f32 {
        f32::from(self.list_state.viewport_bounds().size.height - self.grid_bar_overlap())
    }

    /// The grid's game bar, or `None` with no game selected.
    pub(super) fn render_grid_bar(&mut self, vw: f32, vh: f32, scale: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let width = vw - 2. * DRAWER_INSET;
        if self.grid.bar_expanded {
            let max_width = theme::pack::active().and_then(|t| t.grid.expanded_width).map_or(BAR_W, f32::from);
            let width = max_width.min(width);
            let content = self.grid_drawer_content(width, vw, vh, scale, cx)?;
            let panel = crate::ui::glass::glass_panel(theme::R_DRAWER)
                .id("grid-bar-details")
                .occlude()
                .shadow_lg()
                .relative()
                .flex()
                .flex_col()
                .overflow_hidden()
                .w(px(width))
                .h_full()
                .text_color(theme::text_primary())
                .children(content)
                .child(self.bar_controls(cx).absolute().top(px(12.)).right(px(10.)));
            // Animate the panel alone. Neither the grid nor its scroll position moves.
            let panel = if theme::animations() {
                panel
                    .with_animation(
                        "grid-bar-expand",
                        Animation::new(std::time::Duration::from_millis(200)).with_easing(ease_in_out),
                        |el, t| el.h(relative(0.15 + 0.85 * t)),
                    )
                    .into_any_element()
            } else {
                panel.into_any_element()
            };
            return Some(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w_full()
                    .flex()
                    .justify_center()
                    .items_end()
                    .h(relative(EXPANDED))
                    .max_h(px(EXPANDED_MAX_H))
                    .pb(px(DRAWER_INSET))
                    .child(panel)
                    .into_any_element(),
            );
        }
        let vm = self.focus.clone()?;
        let epic = self.epic_focus(&self.acting_key(&vm.key), vm.installed, cx);
        let play = self.play_area(&vm, epic, cx);
        let buttons = (!hidden(UiPart::ActionButtons)).then(|| self.action_buttons(&vm, cx));
        let numbers = (vw >= NUMBERS_MIN_VW).then(|| self.bar_numbers(&vm));
        let thumb = self.bar_thumb(&vm, scale);
        let title = div()
            .truncate()
            .font_family(theme::font_heading())
            .font_weight(theme::W_BOLD)
            .text_size(px(15.))
            .text_color(theme::text_bright())
            .child(vm.title.clone());
        let controls = div().flex().items_center().gap(px(8.)).child(div().flex_none().w(px(PLAY_W)).child(play)).children(buttons);
        let game = div().flex().flex_col().flex_1().gap(px(8.)).min_w_0().child(title).child(controls);
        let width = width.min(if numbers.is_some() { BAR_W } else { BAR_W_SLIM });
        let rule = div().flex_none().w(px(1.)).h(px(44.)).bg(theme::ink_a(0.1));
        let card = crate::ui::glass::glass_panel(theme::R_DRAWER)
            .id("grid-bar")
            .occlude()
            .flex()
            .items_center()
            .gap(px(16.))
            .p(px(12.))
            .pr(px(10.))
            .w(px(width))
            .text_color(theme::text_primary())
            .child(thumb)
            .child(game)
            .children(numbers.map(|n| div().flex().flex_none().items_center().gap(px(16.)).child(rule).child(n)))
            .child(self.bar_controls(cx).self_start());
        let card = if theme::animations() {
            card.with_animation("grid-bar-in", Animation::new(std::time::Duration::from_millis(200)).with_easing(ease_in_out), |el, t| {
                el.opacity(t).relative().top(px(12. * (1. - t)))
            })
            .into_any_element()
        } else {
            card.into_any_element()
        };
        let size = self.grid.bar_size.clone();
        Some(
            div()
                .relative()
                .flex_none()
                .w_full()
                .flex()
                .justify_center()
                .px(px(DRAWER_INSET))
                .pb(px(DRAWER_INSET))
                .child(card)
                .child(canvas(move |bounds, _, _| size.footer.set(bounds.size.height), |_, _, _, _| {}).absolute().inset_0())
                .into_any_element(),
        )
    }

    fn bar_controls(&self, cx: &mut Context<Self>) -> Div {
        let expanded = self.grid.bar_expanded;
        let (arrow, label) = if expanded { (Icon::FaChevronDown, tr!("Collapse")) } else { (Icon::FaChevronUp, tr!("Expand")) };
        let toggle = panel_button("grid-bar-expand-button", arrow, 12.)
            .when(expanded, |d| d.bg(theme::art_button_fill()))
            .tooltip(crate::ui::tooltip(label))
            .on_click(cx.listener(|this, _, _, cx| {
                this.grid.bar_expanded = !this.grid.bar_expanded;
                cx.notify();
            }));
        let close = close_button("grid-bar-close")
            .when(expanded, |d| d.bg(theme::art_button_fill()))
            .tooltip(crate::ui::tooltip(tr!("Close")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.grid.drawer_closed = true;
                cx.notify();
            }));
        div().flex_none().flex().gap(px(4.)).child(toggle).child(close)
    }

    /// The selected game's cover, as tall as the title and the buttons.
    fn bar_thumb(&mut self, vm: &FocusVm, scale: f32) -> Div {
        let h = (THUMB_W * self.cover_aspect).round();
        let whole = whole_cover::on();
        let cover = self.tall_cover(&vm.cover_key, THUMB_W, h, scale, 200, whole);
        let fit = if whole { ObjectFit::Contain } else { ObjectFit::Cover };
        let r = theme::r_tile().min(6.);
        div()
            .flex_none()
            .w(px(THUMB_W))
            .h(px(h))
            .rounded(px(r))
            .bg(theme::ink_a(0.06))
            .children(cover.map(|src| img(src).size_full().rounded(px(r)).object_fit(fit)))
    }

    /// Played, last played and sessions, a label over each value: the
    /// drawer's number tiles, for a bar too slim for them. All three for
    /// every game ("—" for no sessions), in columns of one width.
    fn bar_numbers(&mut self, vm: &FocusVm) -> Div {
        let sessions = self.drawer_sessions(&vm.key);
        let last = vm.last_played.clone().unwrap_or_else(|| tr!("Never").into());
        let number = |label: &'static str, value: SharedString| {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(NUMBER_W))
                .gap(px(1.))
                .child(div().truncate().text_size(px(11.)).text_color(theme::ink_a(0.55)).child(label))
                .child(div().truncate().text_size(px(14.)).font_weight(theme::W_BOLD).text_color(theme::text_bright()).child(value))
        };
        let rule = || div().flex_none().w(px(1.)).h(px(28.)).bg(theme::ink_a(0.1));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(16.))
            .child(number(tr!("Played"), vm.playtime.clone()))
            .child(rule())
            .child(number(tr!("Last played"), last))
            .child(rule())
            .child(number(tr!("Sessions"), sessions))
    }
}

#[cfg(test)]
mod tests {
    use super::{px, BarSize};

    #[test]
    fn only_the_part_of_the_panel_above_the_compact_footer_covers_rows() {
        let size = BarSize::default();
        size.resize(px(1000.));
        size.body.set(px(950.));
        size.footer.set(px(110.));
        // 72% of the 950 px body includes the 110 px footer once.
        assert_eq!(size.overlap(), px(574.));
        size.footer.set(px(120.));
        assert_eq!(size.overlap(), px(564.));
        // The panel is capped at 780. A large resize must not carry
        // that padding into the shorter list, even for one frame.
        size.resize(px(1440.));
        assert_eq!(size.overlap(), px(660.));
        size.resize(px(800.));
        assert_eq!(size.overlap(), px(420.));
        size.resize(px(200.));
        assert_eq!(size.overlap(), px(0.));
    }
}
