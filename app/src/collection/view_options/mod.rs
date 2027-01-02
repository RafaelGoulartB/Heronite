//! The active view’s options: how the active view looks, seen on
//! the Collection as it is changed.

mod background;
mod colour;
mod covers;
mod layout;
mod sections;
mod sliders;
mod state;
mod widgets;

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::settings::EffectiveSettings;
use heronite_i18n::tr;

use super::header::Menu;
use super::CollectionView;
use crate::icons::Icon;
use crate::theme;
use crate::ui::flip::Places;
use crate::ui::{glass, icon, scroll_of, with_scrollbar};

use sections::{Dragged, Follow};
use sliders::{LookField, LookSlider};
pub(super) use state::LookState;
use widgets::{faded, link, Pick};

pub(super) const MENU_W: f32 = 440.;
const MENU_PAD: f32 = 14.;
/// Between the rows and the tabs over them, and the footer under them.
const ROWS_PAD: f32 = 13.;
const TAB_H: f32 = 46.;
const TABS_PAD: f32 = 4.;
/// Least height of a tab's rows: the menu does not jump between the short ones.
const TAB_MIN_H: f32 = 250.;
const SLIDE: SpringConfig = SpringConfig::new(520., 40., 1.);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum LookTab {
    #[default]
    Layout,
    Sections,
    Background,
    Covers,
    Colour,
}

impl LookTab {
    pub(super) const ALL: [Self; 5] = [Self::Layout, Self::Sections, Self::Background, Self::Covers, Self::Colour];

    fn name(self) -> &'static str {
        match self {
            Self::Layout => tr!("Layout"),
            Self::Sections => tr!("Sections"),
            Self::Background => tr!("Background"),
            Self::Covers => tr!("Covers"),
            Self::Colour => tr!("Colour"),
        }
    }

    fn icon(self, mode: super::CollectionMode) -> Icon {
        match self {
            Self::Layout => super::view_mode::mode_label(mode).0,
            Self::Sections => Icon::ViewAgenda,
            Self::Background => Icon::Image,
            Self::Covers => Icon::ViewCovers,
            Self::Colour => Icon::Palette,
        }
    }
}

/// The control in hand: while it is, the menu shows its row only.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Held {
    Slider(LookField),
    Sections,
    /// "Hold to compare": the page shows the look the menu was opened with.
    Compare,
}

/// The menu's lists; one is open at a time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dropdown {
    CoverLabel,
    CategoryStyle,
    Reset,
}

/// What the menu keeps while the app runs.
#[derive(Default)]
pub(super) struct LookMenu {
    tab: LookTab,
    sliders: Vec<LookSlider>,
    list_height_drag: Option<f32>,
    held: Option<Held>,
    dropdown: Option<Dropdown>,
    /// The look when the menu was opened; `None` while it is closed.
    base: Option<LookState>,
    /// The look to go back to while [`Self::base`] shows.
    comparing: Option<LookState>,
    /// The settings the menu saved since the library was loaded.
    saved: Option<Box<EffectiveSettings>>,
    drag: Option<Dragged>,
    /// Changes with the order of the sections and with what is shown.
    epoch: u64,
    /// Where the chips of the sections are, and the sections on the page.
    chips: Places,
    page: Places,
    two_columns: bool,
    lit: Option<SharedString>,
    lit_task: Option<Task<()>>,
    follow: Option<Follow>,
}

impl LookMenu {
    /// Shows the covers' tab (where the Cover aspect and its notice are).
    pub(super) fn open_covers(&mut self) {
        self.tab = LookTab::Covers;
    }

    pub(super) fn open_tab(&mut self, tab: LookTab) {
        self.tab = tab;
    }
}

impl CollectionView {
    fn display_menu_open(&self) -> bool {
        self.open_menu == Some(Menu::Display)
    }

    /// Runs at the start of each render: what follows the menu opening and
    /// closing (many places close it) and the pointer letting go of a section.
    pub(super) fn sync_display_menu(&mut self, cx: &mut Context<Self>) {
        if self.view_look.drag.is_some() && !cx.has_active_drag() {
            self.drop_section(cx);
        }
        if self.display_menu_open() {
            if self.view_look.base.is_none() {
                self.view_look.base = Some(self.look_state());
            }
        } else if self.view_look.base.is_some() {
            self.end_compare(cx);
            self.view_look.base = None;
            self.view_look.held = None;
            self.view_look.list_height_drag = None;
            self.view_look.dropdown = None;
            scroll_of("view-options", cx).set_offset(point(px(0.), px(0.)));
        }
    }

    /// Esc in the menu: puts a dragged section back or closes a list. False
    /// when the menu itself is to close.
    pub(super) fn display_menu_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.put_section_back(window, cx) || self.view_look.dropdown.take().is_some()
    }

    /// The menu, `w` wide and at most `max_h` tall.
    pub(super) fn view_options_panel(&mut self, w: f32, max_h: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let (tabs, rows, footer) = (self.look_tabs(cx), self.view_options_rows(window, cx), self.options_footer(cx));
        let scroll = scroll_of("view-options", cx);
        let rows =
            div().id("view-options").min_h_0().overflow_y_scroll().track_scroll(&scroll).px(px(MENU_PAD)).py(px(ROWS_PAD)).child(rows);
        let area = div().flex().flex_col().min_h_0().child(rows);
        // Out of the way too of a control in hand.
        let area = if self.view_look.held.is_some() { area } else { with_scrollbar(area, "view-options-scrollbar", &scroll, 3., 4.) };
        // Apart from the rows, so it can fade and leave one of them.
        let surface = glass::glass_panel(theme::R_POPOVER).absolute().inset_0();
        div()
            .relative()
            .flex()
            .flex_col()
            .w(px(w))
            .max_h(px(max_h))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.view_options_press_out(cx)))
            .child(faded("view-options-surface", self.view_look.held.is_some(), surface))
            .child(div().relative().flex_none().px(px(MENU_PAD)).pt(px(MENU_PAD)).child(tabs))
            .child(area)
            .child(div().relative().flex_none().px(px(MENU_PAD)).pb(px(MENU_PAD)).child(footer))
    }

    /// The rows of the open tab.
    fn view_options_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.view_look.tab;
        let rows = match tab {
            LookTab::Layout => self.layout_tab(window, cx),
            LookTab::Sections => self.sections_tab(cx),
            LookTab::Background => self.background_tab(window, cx),
            LookTab::Covers => self.covers_tab(window.scale_factor(), cx),
            LookTab::Colour => self.colour_tab(window, cx),
        };
        let rows = div().relative().flex().flex_col().gap(px(11.)).min_h(px(TAB_MIN_H)).children(rows);
        // `top` moves the rows without laying the menu out again.
        if theme::animations() {
            let id = SharedString::from(format!("view-tab-{tab:?}-{:?}", self.ui.mode));
            rows.with_animation(id, Animation::new(Duration::from_millis(200)).with_easing(ease_out_quint()), |el, t| {
                el.opacity(t).top(px(-6. * (1. - t)))
            })
            .into_any_element()
        } else {
            rows.into_any_element()
        }
    }

    fn look_tabs(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mode = self.ui.mode;
        let current = self.view_look.tab;
        let n = LookTab::ALL.len() as f32;
        let at = LookTab::ALL.iter().position(|t| *t == current).unwrap_or_default() as f32;
        // Behind the names, sliding to the tab picked.
        let place = move |d: Div, at: f32| d.left(relative(at / n));
        let mark = div()
            .absolute()
            .top_0()
            .bottom_0()
            .w(relative(1. / n))
            .px(px(1.))
            .child(div().size_full().rounded(px(theme::R_MENU)).bg(theme::seg_active()));
        let mark = if theme::animations() {
            mark.with_spring("view-tab-slide", SpringAnimation::new(SLIDE).to(at).with_epsilon(0.002), place).into_any_element()
        } else {
            place(mark, at).into_any_element()
        };
        let mut lane = div().relative().flex().child(mark);
        for (i, tab) in LookTab::ALL.into_iter().enumerate() {
            let on = tab == current;
            let ink: Hsla = if on { theme::accent().into() } else { theme::text_muted().into() };
            lane = lane.child(
                div()
                    .id(("view-tab", i))
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .h(px(TAB_H))
                    .px(px(3.))
                    .text_size(px(12.))
                    .line_height(px(15.))
                    .text_color(if on { theme::text_bright() } else { theme::seg_text().into() })
                    .when(!on, |d| d.cursor_pointer().hover(|s| s.text_color(theme::text_bright())))
                    .child(icon(tab.icon(mode), px(17.), ink))
                    .child(div().max_w_full().truncate().child(tab.name()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.view_look.tab = tab;
                        scroll_of("view-options", cx).set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    })),
            );
        }
        self.look_row("tabs", None, div().p(px(TABS_PAD)).rounded(px(theme::R_MENU + TABS_PAD)).bg(theme::seg_track()).child(lane))
    }

    fn options_footer(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let can_compare = self.can_compare();
        let compare =
            link("view-compare", Icon::Visibility, tr!("Hold to compare")).when(!can_compare, |d| d.opacity(0.4)).when(can_compare, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(theme::ink_a(0.08)).text_color(theme::text_bright()))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.compare(cx)))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_compare(cx)))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_compare(cx)))
            });
        let more = div()
            .id("view-more")
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(2.))
            .cursor_pointer()
            .text_size(px(13.))
            .text_color(theme::accent())
            .hover(|s| s.text_color(theme::text_bright()))
            .child(div().min_w_0().truncate().child(tr!("More in Appearance")))
            .child(icon(Icon::ChevronRight, px(15.), theme::accent()))
            .on_click(cx.listener(|this, _, window, cx| this.open_appearance(window, cx)));
        let reset = self.reset_menu(cx);
        let footer = div().flex().items_center().gap(px(4.)).pt(px(9.)).border_t_1().border_color(theme::row_separator());
        self.look_row("footer", Some(Held::Compare), footer.child(more).child(compare).child(reset))
    }

    /// The button that puts the tab, or the whole menu, back to the defaults.
    fn reset_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let now = self.look_state();
        let tab = self.view_look.tab;
        let everything: Pick = Rc::new(|this, _, cx| this.reset_look(&LookTab::ALL, cx));
        let mut choices = Vec::new();
        if now != self.reset_state(&[tab]) {
            let pick: Pick = Rc::new(move |this, _, cx| this.reset_look(&[tab], cx));
            choices.push((SharedString::from(tr!("Reset {tab}", tab = tab.name())), false, pick));
        }
        let can_reset = now != self.reset_state(&LookTab::ALL);
        let button = div()
            .id("view-reset")
            .flex()
            .items_center()
            .justify_center()
            .size(px(28.))
            .rounded(px(8.))
            // The open list has the tooltip's place.
            .when(self.view_look.dropdown != Some(Dropdown::Reset), |d| d.tooltip(crate::ui::tooltip(tr!("Reset to defaults"))))
            .child(icon(Icon::Refresh, px(15.), theme::text_muted()));
        if !can_reset {
            return button.opacity(0.4).into_any_element();
        }
        choices.push((tr!("Reset everything here").into(), false, everything));
        self.look_select(Dropdown::Reset, button.hover(|s| s.bg(theme::ink_a(0.08))), choices, cx).into_any_element()
    }

    /// "Before", over the Collection while the look it had shows.
    pub(super) fn compare_badge(&self) -> Option<Div> {
        self.view_look.comparing.as_ref()?;
        Some(
            div().absolute().top(px(52.)).left_0().right_0().flex().justify_center().child(
                div()
                    .px(px(14.))
                    .py(px(6.))
                    .rounded_full()
                    .bg(theme::solid_pill())
                    .text_size(px(13.))
                    .text_color(theme::on_solid_pill())
                    .child(tr!("Before")),
            ),
        )
    }

    /// "Group copies of a game": one card per game, or one per copy.
    pub(super) fn set_group_copies(&mut self, on: bool, cx: &mut Context<Self>) {
        self.ui.group_copies = on;
        self.save_ui();
        self.refresh_groups();
        cx.notify();
    }

    /// Only Linux has the switch: a state restored elsewhere must not leave it stuck on.
    pub(in crate::collection) fn combines_pc_linux(&self) -> bool {
        cfg!(target_os = "linux") && self.ui.combine_pc_linux
    }

    /// "Combine PC and Linux games" of Settings.
    pub(in crate::collection) fn set_combine_pc_linux(&mut self, on: bool, cx: &mut Context<Self>) {
        self.ui.combine_pc_linux = on;
        self.save_ui();
        self.console.systems_regrouped();
        self.refresh_groups();
        cx.notify();
    }

    fn relayout_cards(&mut self, cx: &mut Context<Self>) {
        self.row_heights.clear_core();
        self.rebuild_items();
        self.grid.reveal = true;
        cx.notify();
    }

    fn view_options_press_out(&mut self, cx: &mut Context<Self>) {
        // An open list closes first; the switch closes the menu itself.
        if std::mem::take(&mut self.grid.menu_press) || self.view_look.dropdown.is_some() {
            return;
        }
        if self.display_menu_open() {
            self.open_menu = None;
            cx.notify();
        }
    }
}
