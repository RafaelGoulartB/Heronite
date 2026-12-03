//! `header.collection__header`: 42px. Left, over the list column: ☰, the
//! search pill and the View button (its menu is `view_menu/`, its hover
//! arrow shows or hides the quick toolbar); then the quick toolbar when on and
//! there is room, and the active filters it does not already show; right: the view switches
//! and the metadata pill (refresh is on the ☰ menu's Collection row).

use std::time::Duration;

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::{FacetKind, InstallFilter};

use super::view_menu::Pick;
use super::CollectionView;
use crate::icons::Icon;
use crate::theme;
use crate::ui::dropdown::{dropdown, Align, PART_BUTTON};
use crate::ui::window_controls;
use crate::ui::{icon, tool_button_base};
use heronite_i18n::tr;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Menu {
    /// Show / sort / group / filter.
    View,
    Nav,
    /// The downloads pill's queue.
    Downloads,
    /// The update pill's release and actions.
    Update,
    /// The Steam pill's restart (`steam_pill.rs`).
    Steam,
    /// The ffmpeg pill's install (`ffmpeg_pill.rs`).
    Ffmpeg,
    /// The metadata pill's update (`metadata_pill.rs`).
    Metadata,
    /// The active view mode's options (`view_mode.rs`); opens on click only.
    Display,
    /// Space-dependent Collection shortcuts (`toolbar`).
    Quick(super::toolbar::QuickMenu),
    /// Overflow menu for `shell.header.actions` beyond the 2 visible buttons.
    ExtOverflow,
}

const CLOSE_DELAY: Duration = Duration::from_millis(180);
/// Hover intent: passing over a button on the way elsewhere opens nothing.
const OPEN_DELAY: Duration = Duration::from_millis(140);

pub(super) fn facet_label(k: FacetKind) -> &'static str {
    match k {
        FacetKind::Series => tr!("Series"),
        FacetKind::Developer => tr!("Developer"),
        FacetKind::Publisher => tr!("Publisher"),
        FacetKind::Genre => tr!("Genre"),
        FacetKind::Platform => tr!("Platform"),
        FacetKind::Store => tr!("Store"),
        FacetKind::Theme => tr!("Theme"),
        FacetKind::Feature => tr!("Feature"),
        FacetKind::GameMode => tr!("Game mode"),
        FacetKind::Tag => tr!("Steam tag"),
    }
}

pub(super) fn install_label(filter: InstallFilter) -> &'static str {
    match filter {
        InstallFilter::All => tr!("All"),
        InstallFilter::Installed => tr!("Installed"),
        InstallFilter::Uninstalled => tr!("Not installed"),
    }
}

impl CollectionView {
    pub(super) fn new_search_input(window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let state = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_placeholder(tr!("Search games"), window, cx);
            s
        });
        cx.subscribe_in(&state, window, |this, state, _ev: &gpui_kit::component::input::InputEvent, _window, cx| {
            let value = state.read(cx).value().to_string();
            if value != this.search {
                this.search = value;
                this.refresh_search();
                this.scroll_list_to_top();
                cx.notify();
            }
        })
        .detach();
        state
    }

    fn open_header_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        if let Menu::Quick(which) = menu {
            if !self.toolbar.shows(which) || !theme::appearance().quick_toolbar_controls {
                return;
            }
        }
        if self.open_menu != Some(menu) {
            self.open_menu = Some(menu);
            self.menu_parts = PART_BUTTON;
            self.nav_addons = 0;
            self.nav_addons_close = None;
            // A menu closed under the pointer saw no hover end.
            self.pages.collection_hovered = false;
        }
        self.menu_open = None;
        self.menu_close = None;
        cx.notify();
    }

    /// `part`: which piece of the dropdown changed hover (see
    /// `ui::dropdown::PART_*`). Opens after [`OPEN_DELAY`] on the button and
    /// closes 180ms after the last part is left.
    pub(super) fn menu_hover(&mut self, menu: Menu, part: u8, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            if self.open_menu != Some(menu) {
                self.menu_open = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(OPEN_DELAY).await;
                    this.update(cx, |this, cx| this.open_header_menu(menu, cx)).ok();
                }));
                return;
            }
            self.menu_parts |= part;
            self.menu_close = None;
            cx.notify();
        } else if self.open_menu == Some(menu) {
            self.menu_parts &= !part;
            if self.menu_parts != 0 {
                return;
            }
            self.menu_close = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(CLOSE_DELAY).await;
                this.update(cx, |this, cx| {
                    // While typing in the View menu it stays until Esc or a click outside.
                    let held = menu == Menu::View && this.view_menu.holds_open();
                    if this.open_menu == Some(menu) && this.menu_parts == 0 && !held {
                        this.open_menu = None;
                        cx.notify();
                    }
                })
                .ok();
            }));
        } else if part == PART_BUTTON {
            self.menu_open = None;
        }
    }

    pub(super) fn hover_dropdown(
        &self,
        menu: Menu,
        button: Stateful<Div>,
        align: Align,
        body: impl FnOnce(&Self, &mut Context<Self>) -> AnyElement,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let open = self.open_menu == Some(menu);
        let content = open.then(|| body(self, cx));
        dropdown(
            SharedString::from(format!("dd-{menu:?}")),
            button.on_click(cx.listener(move |this, _, _, cx| this.open_header_menu(menu, cx))),
            content,
            align,
            {
                let weak = cx.entity().downgrade();
                std::rc::Rc::new(move |part, hovered, _: &mut Window, cx: &mut App| {
                    weak.update(cx, |this, cx| this.menu_hover(menu, part, hovered, cx)).ok();
                })
            },
        )
    }

    /// "Show hidden games": persists the flag and reloads the library with or
    /// without the games hidden in Heroic. Behind a PIN, turning it on asks
    /// for the PIN first; turning it off locks them again.
    pub(super) fn set_show_hidden(&mut self, on: bool, cx: &mut Context<Self>) {
        use crate::services::hidden_lock as lock;
        if !on {
            lock::lock();
        } else if !lock::open(&self.app_paths) {
            self.open_hidden_pin(crate::dialogs::hidden_pin::PinMode::Unlock, cx);
            return;
        }
        if self.ui.show_hidden != on {
            self.ui.show_hidden = on;
            self.save_ui();
            self.refreshing = true;
            self.spawn_load(cx);
            self.mirror_hidden_lock(cx);
        }
        cx.notify();
    }

    /// The PIN dialog of hidden games, in `mode`.
    pub(in crate::collection) fn open_hidden_pin(&mut self, mode: crate::dialogs::hidden_pin::PinMode, cx: &mut Context<Self>) {
        use crate::dialogs::hidden_pin::{HiddenPinDialog, PinDone};
        let app = self.app_paths.clone();
        let view = cx.new(|cx| HiddenPinDialog::new(mode, app, cx));
        cx.subscribe(&view, |this, _, done: &PinDone, cx| this.hidden_pin_done(done.0, cx)).detach();
        // Settings follows whatever happened, even when closed after "Forgot
        // the PIN?" turned the PIN off.
        cx.subscribe(&view, |this, _, ev: &crate::dialogs::DialogEvent, cx| {
            if *ev == crate::dialogs::DialogEvent::Close {
                this.mirror_hidden_lock(cx);
            }
        })
        .detach();
        self.open_dialog(view, cx);
    }

    fn hidden_pin_done(&mut self, mode: crate::dialogs::hidden_pin::PinMode, cx: &mut Context<Self>) {
        use crate::dialogs::hidden_pin::PinMode;
        use crate::services::hidden_lock as lock;
        match mode {
            PinMode::Unlock => {
                lock::unlock();
                self.set_show_hidden(true, cx);
            }
            // A new PIN keeps hidden games as they are on screen now.
            PinMode::Set | PinMode::Change if self.ui.show_hidden => lock::unlock(),
            PinMode::Set | PinMode::Change => lock::lock(),
            PinMode::Remove => {}
        }
    }

    pub(super) fn set_install_filter(&mut self, f: InstallFilter, cx: &mut Context<Self>) {
        self.ui.install_filter = f;
        self.save_ui();
        self.refresh_groups();
        cx.notify();
    }

    /// Whether the View menu hides any game (its button turns accent).
    fn view_filtered(&self) -> bool {
        self.ui.active_filters() > 0 || self.ui.show_hidden
    }

    /// The View button and its menu (show / sort / group / filter).
    fn view_dropdown(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = self.open_menu == Some(Menu::View);
        let view_btn =
            tool_button_base("btn-View", open).on_click(cx.listener(|this, _, window, cx| this.focus_view_search(window, cx))).child(icon(
                Icon::Tune,
                theme::TOOL_ICON,
                if self.view_filtered() {
                    theme::accent().into()
                } else if open {
                    theme::text_bright()
                } else {
                    theme::tool_icon()
                },
            ));
        self.hover_dropdown(Menu::View, view_btn, Align::Left, |this, cx| this.view_menu(cx), cx)
    }

    /// The canvas that measures the lane of the quick toolbar (it notifies
    /// only when the lane's width changes).
    fn quick_lane_watch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let measured = self.toolbar.width.clone();
        let entity = cx.entity_id();
        canvas(
            move |bounds, _, cx| {
                let width = f32::from(bounds.size.width).floor();
                if measured.replace(Some(width)) != Some(width) {
                    cx.notify(entity);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// One piece of the header on its own, for a desktop theme's
    /// `layouts/shell.xml` (`nav.menu_button`, `search.box`...), `w` px of
    /// room. `None`: nothing to show now (no pill is up, no filter is set).
    pub(super) fn header_widget(&mut self, id: &str, w: f32, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(match id {
            "nav.menu_button" => self.nav_dropdown(cx).into_any_element(),
            "search.box" => div().flex().flex_none().w(px(w.clamp(180., 360.))).child(self.search_box(window, cx)).into_any_element(),
            "view.filter_button" => self.view_dropdown(cx).into_any_element(),
            "view.quick_toolbar" => {
                let widths = self.quick_widths(window);
                let shown = self.quick_fit(&widths, &self.chip_widths(window), 0.);
                let quick = self.quick_toolbar(shown.controls, &widths, window, cx);
                let pins = self.pinned_groups(shown.pins, &widths, window, cx);
                div()
                    .id("hdr-quick")
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h(theme::HEADER_H)
                    .items_center()
                    .gap(px(super::toolbar::GAP))
                    .overflow_hidden()
                    .child(self.quick_lane_watch(cx))
                    .children(quick)
                    .children(pins)
                    .into_any_element()
            }
            "view.filter_chips" => {
                let widths = self.quick_widths(window);
                let shown = self.quick_fit(&widths, &self.chip_widths(window), 0.);
                let chips = self.filter_chips(shown, window, cx);
                if chips.is_empty() {
                    return None;
                }
                div().flex().flex_wrap().items_center().gap(px(6.)).min_w_0().children(chips).into_any_element()
            }
            "view.mode_switch" => self.view_mode_controls(window, cx).into_any_element(),
            "status.pills" => {
                let pills: Vec<AnyElement> =
                    [self.ffmpeg_pill(cx), self.steam_pill(cx), self.update_pill(cx), self.downloads_pill(window, cx)]
                        .into_iter()
                        .flatten()
                        .map(IntoElement::into_any_element)
                        .chain(self.ext_status_pills())
                        .chain(self.metadata_pill(window, cx).map(IntoElement::into_any_element))
                        .collect();
                if pills.is_empty() {
                    return None;
                }
                div().flex().flex_none().items_center().gap(px(10.)).children(pills).into_any_element()
            }
            "ext.header_actions" | "ext.region.header_actions" => self.ext_header_actions_row(cx)?,
            "window.controls" => window_controls::controls(window, cx)?.into_any_element(),
            _ => return None,
        })
    }

    pub(super) fn render_header(&mut self, list_w: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        // What Settings → Extensions switched on or off lives in one place;
        // the Collection's copy follows it (what it saves keeps the change).
        crate::ui::hui::slots::seed_prefs(&self.ui.ext_slots);
        let shared = crate::ui::hui::slots::prefs();
        if self.ui.ext_slots != shared {
            self.ui.ext_slots = shared;
        }
        crate::ui::hui::pictures::sync_library(self.lib.as_ref(), &self.cover_chains, cx);
        let view = self.view_dropdown(cx);
        let view = self.view_button_group(view, cx);
        let (nav, search, onboarding) = (self.nav_dropdown(cx), self.search_box(window, cx), self.onboarding_button(cx));
        // Spans the list column (up to its border) so the search reads as
        // the list's own.
        let left = self.header_left((list_w - 24.).max(300.), move |el, t| el.child(nav).child(search).child(view(t)));
        let widths = self.quick_widths(window);
        // "Getting started" follows the quick controls in their lane.
        let reserved = if onboarding.is_some() { f32::from(theme::TOOL_BTN) + super::toolbar::GAP } else { 0. };
        let shown = self.quick_fit(&widths, &self.chip_widths(window), reserved);
        let chips = self.filter_chips(shown, window, cx);
        let quick = self.quick_toolbar(shown.controls, &widths, window, cx);
        let pins = self.pinned_groups(shown.pins, &widths, window, cx);
        // This flex lane has zero basis and min-width: its children cannot
        // change its allocation. Notify only when that allocation changes.
        let watch = self.quick_lane_watch(cx);

        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(theme::HEADER_H)
            .px(px(12.))
            .gap(px(10.))
            .child(left)
            .child(
                // 6px after the View button, as between the left controls.
                div()
                    .id("hdr-middle")
                    .ml(px(-4.))
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(px(super::toolbar::GAP))
                    .overflow_hidden()
                    .child(watch)
                    .children(quick)
                    .children(pins)
                    .children(onboarding)
                    .child(
                        window_controls::drag_area(
                            div().id("hdr-drag").flex().flex_1().h_full().min_w_0().items_center().gap(px(6.)).overflow_hidden(),
                            window,
                        )
                        // Over the drag area: a click on a chip is the chip's.
                        .children(chips.into_iter().map(|chip| chip.occlude())),
                    ),
            )
            .children(self.ffmpeg_pill(cx))
            .children(self.steam_pill(cx))
            .children(self.update_pill(cx))
            .children(self.downloads_pill(window, cx))
            .children(self.ext_status_pills())
            .children(self.ext_header_actions_row(cx))
            .child(self.view_mode_controls(window, cx))
            .children(self.metadata_pill(window, cx))
            .children(window_controls::controls(window, cx))
    }

    /// Extension `shell.header.actions`: capped at 2 visible icon buttons, with
    /// an overflow `…` dropdown when more actions are contributed.
    fn ext_header_actions_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::ui::hui::{cached_manifests, contribution_slot, eval_ext_when, ext_icon, Contribution, ExtWhenGame};
        let manifests = cached_manifests();
        if manifests.is_empty() {
            return None;
        }
        let mut slot_key = "";
        let sel_key = self.selected.as_deref();
        let ext_data = crate::services::extensions::theme_data(sel_key);
        let gctx = self
            .focus
            .as_ref()
            .map(|f| ExtWhenGame { selected: true, installed: f.installed, playing: f.playing, favourite: f.favourite })
            .unwrap_or_default();
        let mut items = Vec::new();
        for m in manifests {
            for act in &m.contributes.header_actions {
                if let Some(expr) = &act.when {
                    if !eval_ext_when(expr, &m.id, ext_data.as_deref(), gctx) {
                        continue;
                    }
                }
                let (slot, item_id) = contribution_slot(Contribution::HeaderAction, &m.id, &act.id);
                slot_key = slot;
                items.push((item_id, (m.id.clone(), act.clone())));
            }
        }
        let ordered = crate::ui::hui::slots::filter_and_order(slot_key, items);
        let shell_widgets = self.ext_shell_widgets(cx);
        if ordered.is_empty() {
            return (!shell_widgets.is_empty())
                .then(|| div().flex().flex_none().items_center().gap(px(6.)).children(shell_widgets).into_any_element());
        }
        const MAX_VISIBLE: usize = 2;
        let selected_arg = self.selected.as_deref().map(|k| serde_json::json!({ "gameKey": k })).unwrap_or(serde_json::Value::Null);
        let mut row = div().flex().flex_none().items_center().gap(px(4.)).children(shell_widgets);
        for (i, (_, (ext_id, act))) in ordered.iter().take(MAX_VISIBLE).enumerate() {
            let ic = act.icon.as_deref().map(ext_icon).unwrap_or(Icon::Extension);
            let eid = ext_id.clone();
            let cmd = act.command.clone();
            let args = selected_arg.clone();
            row = row.child(
                tool_button_base(SharedString::from(format!("hdr-ext-act-{i}")), false)
                    .child(icon(ic, theme::TOOL_ICON, theme::tool_icon()))
                    .tooltip(crate::ui::tooltip(act.label.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.invoke_ext_command(eid.clone(), cmd.clone(), args.clone(), cx))),
            );
        }
        if ordered.len() > MAX_VISIBLE {
            let overflow: Vec<(String, heronite_ext::manifest::ActionItem)> =
                ordered.into_iter().skip(MAX_VISIBLE).map(|(_, pair)| pair).collect();
            let open = self.open_menu == Some(Menu::ExtOverflow);
            let btn = tool_button_base("hdr-ext-overflow", open).tooltip(crate::ui::tooltip(tr!("More extension actions"))).child(icon(
                Icon::MoreHoriz,
                theme::TOOL_ICON,
                if open { theme::text_bright() } else { theme::tool_icon() },
            ));
            let args = selected_arg;
            let dd = self.hover_dropdown(
                Menu::ExtOverflow,
                btn,
                Align::Right,
                move |_, cx| {
                    let mut panel = crate::ui::dropdown::menu_panel(210.);
                    for (i, (ext_id, act)) in overflow.into_iter().enumerate() {
                        let ic = act.icon.as_deref().map(ext_icon).unwrap_or(Icon::Extension);
                        let cmd = act.command.clone();
                        let args = args.clone();
                        panel = panel.child(
                            crate::ui::dropdown::menu_item(SharedString::from(format!("hdr-ext-ov-{i}")), false)
                                .child(icon(ic, px(16.), theme::text_muted()))
                                .child(act.label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_menu = None;
                                    this.invoke_ext_command(ext_id.clone(), cmd.clone(), args.clone(), cx);
                                })),
                        );
                    }
                    panel.into_any_element()
                },
                cx,
            );
            row = row.child(dd);
        }
        Some(row.into_any_element())
    }

    /// The `shell` widgets of the extensions, live (their surface), each in
    /// a compact box of the header's height and at most a pill wide: they sit
    /// with the header actions, where a theme's shell has its
    /// `ext.region.header_actions` (or the app's own header).
    fn ext_shell_widgets(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        use crate::ui::hui::widgets::{widget_view, WidgetShown};
        use crate::ui::hui::{cached_manifests, contribution_slot, Contribution};
        use heronite_ext::manifest::WidgetTarget;
        let mut slot_key = "";
        let mut items = Vec::new();
        for m in cached_manifests() {
            for w in m.contributes.widgets.iter().filter(|w| w.targets.contains(&WidgetTarget::Shell)) {
                let (slot, item_id) = contribution_slot(Contribution::Widget(WidgetTarget::Shell), &m.id, &w.id);
                slot_key = slot;
                items.push((item_id, (m.id.clone(), w.clone())));
            }
        }
        let game = self.selected.clone();
        crate::ui::hui::slots::filter_and_order(slot_key, items)
            .into_iter()
            .filter_map(|(_, (ext_id, w))| {
                let surface = w.surface.as_deref()?;
                let WidgetShown::Live { body: el, .. } = widget_view(&ext_id, &w.id, surface, WidgetTarget::Shell, game.as_deref(), cx)
                else {
                    return None;
                };
                Some(div().flex_none().max_w(px(360.)).max_h(theme::HEADER_H).overflow_hidden().child(el).into_any_element())
            })
            .collect()
    }

    /// Extension `shell.status.pills`: compact header pills for active
    /// extension background jobs.
    fn ext_status_pills(&self) -> Vec<AnyElement> {
        let jobs = crate::ui::hui::active_jobs();
        jobs.into_iter()
            .take(2)
            .enumerate()
            .map(|(i, job)| {
                div()
                    .id(SharedString::from(format!("hdr-ext-job-{i}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .px(px(10.))
                    .rounded_full()
                    .bg(theme::accent_tint())
                    .border_1()
                    .border_color(theme::accent_tint_border())
                    .text_size(px(12.))
                    .font_weight(theme::W_500)
                    .text_color(theme::readable(theme::accent()))
                    .child(icon(Icon::Extension, px(13.), theme::readable(theme::accent())))
                    .child(div().max_w(px(140.)).truncate().child(format!("{} \u{b7} {}", job.ext_name, job.label)))
                    .into_any_element()
            })
            .collect()
    }

    /// Each filter chip's pick and width, before the quick toolbar takes any.
    fn chip_widths(&self, window: &Window) -> Vec<(Pick, f32)> {
        self.view_tokens().into_iter().map(|(kind, choice)| (choice.pick, chip_width(kind, &choice.label, window))).collect()
    }

    /// One removable chip per filter the View menu has set, except those the
    /// quick toolbar's `shown` controls and pins already carry.
    fn filter_chips(&self, shown: super::toolbar::Shown, window: &Window, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        self.view_tokens()
            .into_iter()
            .filter(|(_, choice)| !self.chip_shown_elsewhere(&choice.pick, shown))
            .enumerate()
            .map(|(i, (kind, choice))| {
                let pick = choice.pick;
                filter_chip(("chip", i), kind, &choice.label)
                    .w(px(chip_width(kind, &choice.label, window)))
                    .on_click(cx.listener(move |this, _, _, cx| this.apply_pick(&pick, cx)))
            })
            .collect()
    }

    /// 32px pill: faint fill, brighter with an accent ring while focused;
    /// a clear button once something is typed.
    fn search_box(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let focused = self.search_input.read(cx).focus_handle(cx).is_focused(window);
        let has_text = !self.search.is_empty();
        div()
            .id("hdr-search")
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .h(theme::TOOL_BTN)
            .pl(px(12.))
            .pr(px(if has_text { 4. } else { 12. }))
            .rounded_full()
            .border_1()
            .border_color(if focused { theme::input_border_focus() } else { theme::ink_a(0.) })
            .bg(if focused || has_text { theme::search_fill_hover() } else { theme::search_fill() })
            .hover(|s| s.bg(theme::search_fill_hover()))
            .child(icon(Icon::FaSearch, px(12.), theme::ink_a(if focused || has_text { 0.75 } else { 0.42 })))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(14.))
                    .text_color(theme::ink_a(0.92))
                    .child(Input::new(&self.search_input).appearance(false)),
            )
            // `/` or Ctrl F from the list (`keys.rs`).
            .when(!focused && !has_text, |d| d.child(crate::ui::controls::kbd("/")))
            .when(has_text, |d| {
                d.child(
                    div()
                        .id("hdr-search-clear")
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(24.))
                        .rounded_full()
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::ink_a(0.1)))
                        .child(icon(Icon::Close, px(14.), theme::ink_a(0.7)))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.search_input.update(cx, |s, cx| s.set_value("", window, cx));
                            this.search.clear();
                            this.refresh_groups();
                            this.scroll_list_to_top();
                            cx.notify();
                        })),
                )
            })
    }
}

/// Active filter in the header: faint pill, `kind` muted before the value;
/// clicking it removes the filter.
fn chip_width(kind: Option<&str>, label: &str, window: &Window) -> f32 {
    (35. + super::toolbar::text_width(label, window) + kind.map_or(0., |k| super::toolbar::text_width(k, window) + 6.)).min(220.)
}

fn filter_chip(id: impl Into<ElementId>, kind: Option<&'static str>, value: &str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(26.))
        .pl(px(10.))
        .pr(px(6.))
        .max_w(px(220.))
        .rounded_full()
        .bg(theme::chip_fill())
        .text_size(px(12.5))
        .text_color(theme::text_primary())
        .cursor_pointer()
        .hover(|s| s.bg(theme::ink_a(0.12)))
        .children(kind.map(|k| div().flex_none().text_color(theme::text_muted()).child(k)))
        .child(div().min_w_0().truncate().child(value.to_owned()))
        .child(icon(Icon::Close, px(13.), theme::ink_a(0.6)))
}

impl CollectionView {
    /// Opens the Settings page on `section`.
    pub(super) fn open_settings_section(&mut self, section: crate::pages::settings::Section, window: &mut Window, cx: &mut Context<Self>) {
        crate::pages::settings::request_section(section, cx);
        self.navigate(crate::pages::Page::Settings, window, cx);
    }

    /// Hands the Settings page what it needs from the Collection (the
    /// settings already loaded and the focused game's stage artwork).
    pub(super) fn offer_settings_data(&self, cx: &mut Context<Self>) {
        let Some(lib) = self.lib.as_ref() else { return };
        let chain = self.selected.as_ref().and_then(|k| self.stage_chains.get(k).cloned()).unwrap_or_default();
        crate::pages::settings::offer(lib.settings.clone(), chain, self.library_offer(), cx);
    }

    /// The library and its art, for the Settings page's Storage section.
    pub(super) fn library_offer(&self) -> Option<crate::pages::settings::LibraryOffer> {
        let lib = self.lib.clone()?;
        Some(crate::pages::settings::LibraryOffer {
            lib,
            chains: (*self.cover_chains).clone(),
            stages: self.stage_chains.clone(),
            wide: self.family_chains.wide.clone(),
        })
    }
}
