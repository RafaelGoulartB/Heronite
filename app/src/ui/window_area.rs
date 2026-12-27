// Client-side window border and resize-edge helpers adapted from `gpui-component` 0.7.1
// (`src/window_border.rs`), Copyright 2024 - 2026 Longbridge <https://longbridge.com>, licensed
// under the Apache License, Version 2.0 (see `licenses/Apache-2.0.txt`). Modified for Heronite
// to integrate with `gpui-base::Root` and a deferred input context menu overlay.

use std::collections::HashMap;

use gpui_kit::base::{Root, RootPlugin, TextSelection};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use crate::theme;

const CONTEXT_MENU_PRIORITY: usize = 100;

#[derive(Default)]
struct ContextMenuHosts(HashMap<WindowId, WeakEntity<InputContextMenuOverlay>>);

impl Global for ContextMenuHosts {}

#[cfg(not(target_os = "linux"))]
const SHADOW_SIZE: Pixels = px(0.0);
#[cfg(target_os = "linux")]
const SHADOW_SIZE: Pixels = px(20.0);
/// The frame's border, drawn inside its shadow.
const FRAME_BORDER: f32 = 1.;
const BORDER_SIZE: Pixels = px(FRAME_BORDER);
/// Half-width of the resize hit band on each side of the visible frame edge.
const RESIZE_HIT_SIZE: Pixels = px(4.0);
const BORDER_RADIUS: Pixels = px(0.0);

/// Registers the window chrome plugin (rem size, root surface defaults, Linux client-side window frame, and right-click edit menus for text inputs) on [`Root`].
pub fn init_window_chrome(cx: &mut App) {
    Root::register_plugin::<WindowChrome>(cx, WindowChrome::new);
}

/// Returns whether an input context menu is currently open in `window`.
pub(crate) fn input_context_menu_open(window: &Window, cx: &App) -> bool {
    cx.try_global::<ContextMenuHosts>()
        .and_then(|hosts| hosts.0.get(&window.window_handle().window_id()))
        .and_then(WeakEntity::upgrade)
        .is_some_and(|overlay| overlay.read(cx).is_open())
}

/// Opens the right-click Cut/Copy/Paste/Select All menu for an input at `position`.
pub(crate) fn show_input_context_menu(
    capabilities: gpui_kit::base::input::InputContextMenuCapabilities,
    position: Point<Pixels>,
    action_context: Option<FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) {
    let overlay = cx
        .try_global::<ContextMenuHosts>()
        .and_then(|hosts| hosts.0.get(&window.window_handle().window_id()))
        .and_then(WeakEntity::upgrade)
        .or_else(|| {
            window
                .root::<Root>()
                .flatten()
                .and_then(|root| root.read(cx).plugin::<WindowChrome>())
                .map(|chrome| chrome.read(cx).context_menu.clone())
        });
    let Some(overlay) = overlay else {
        return;
    };
    overlay.update(cx, |this, cx| {
        this.open(capabilities, position, action_context, window, cx);
    });
}

/// Where the views are drawn, in window coordinates.
pub fn content_bounds(window: &Window) -> Bounds<Pixels> {
    // Only `window_border` sets the client inset (every frame, before the views render).
    let decorations = if window.client_inset().is_some() { window.window_decorations() } else { Decorations::Server };
    inset(window.viewport_size(), frame_insets(decorations, window_paddings(window)))
}

/// The size of [`content_bounds`]: what layouts fit in.
pub fn content_size(window: &Window) -> Size<Pixels> {
    content_bounds(window).size
}

fn client_frame_insets(shadow_size: Pixels, tiling: &Tiling) -> Edges<Pixels> {
    let mut insets = Edges::all(shadow_size);
    if tiling.top {
        insets.top = px(0.0);
    }
    if tiling.bottom {
        insets.bottom = px(0.0);
    }
    if tiling.left {
        insets.left = px(0.0);
    }
    if tiling.right {
        insets.right = px(0.0);
    }
    insets
}

fn window_paddings(window: &Window) -> Edges<Pixels> {
    let shadow_size = window.client_inset().unwrap_or(SHADOW_SIZE);
    match window.window_decorations() {
        Decorations::Server => Edges::all(px(0.0)),
        Decorations::Client { tiling } => client_frame_insets(shadow_size, &tiling),
    }
}

/// The window frame on each side: the shadow `paddings`, plus the border on every side that is not tiled.
fn frame_insets(decorations: Decorations, paddings: Edges<Pixels>) -> Edges<Pixels> {
    let Decorations::Client { tiling } = decorations else {
        return Edges::all(px(0.));
    };
    let side = |pad: Pixels, tiled: bool| if tiled { pad } else { pad + px(FRAME_BORDER) };
    Edges {
        top: side(paddings.top, tiling.top),
        right: side(paddings.right, tiling.right),
        bottom: side(paddings.bottom, tiling.bottom),
        left: side(paddings.left, tiling.left),
    }
}

fn inset(viewport: Size<Pixels>, e: Edges<Pixels>) -> Bounds<Pixels> {
    let width = (viewport.width - e.left - e.right).max(px(0.));
    let height = (viewport.height - e.top - e.bottom).max(px(0.));
    Bounds { origin: point(e.left, e.top), size: size(width, height) }
}

struct InputContextMenu {
    capabilities: gpui_kit::base::input::InputContextMenuCapabilities,
    position: Point<Pixels>,
    action_context: Option<FocusHandle>,
    selected_idx: Option<usize>,
}

struct ContextMenuEntry {
    id: &'static str,
    label: &'static str,
    enabled: bool,
    separator_before: bool,
    action: fn() -> Box<dyn Action>,
}

fn context_menu_entries(cap: gpui_kit::base::input::InputContextMenuCapabilities) -> [ContextMenuEntry; 4] {
    let editable = cap.is_editable();
    let copyable = cap.is_copyable();
    [
        ContextMenuEntry {
            id: "input-ctx-cut",
            label: tr!("Cut"),
            enabled: editable && copyable,
            separator_before: false,
            action: || Box::new(gpui_kit::base::input::Cut),
        },
        ContextMenuEntry {
            id: "input-ctx-copy",
            label: tr!("Copy"),
            enabled: copyable,
            separator_before: false,
            action: || Box::new(gpui_kit::base::input::Copy),
        },
        ContextMenuEntry {
            id: "input-ctx-paste",
            label: tr!("Paste"),
            enabled: editable,
            separator_before: false,
            action: || Box::new(gpui_kit::base::input::Paste),
        },
        ContextMenuEntry {
            id: "input-ctx-select-all",
            label: tr!("Select all"),
            enabled: !cap.is_disabled(),
            separator_before: true,
            action: || Box::new(gpui_kit::base::input::SelectAll),
        },
    ]
}

/// Deferred right-click Cut/Copy/Paste/Select All menu overlay shared by both
/// [`WindowChrome`] (main window) and [`crate::quick_launch::view::QuickLauncher`].
///
/// Deliberately avoids stealing focus from the originating input so inline
/// editors that commit or close on blur stay intact while the menu is open;
/// keyboard navigation is handled via a window-scoped keystroke interceptor
/// active only while the menu is shown.
pub(crate) struct InputContextMenuOverlay {
    menu: Option<InputContextMenu>,
    key_sub: Option<Subscription>,
    _subs: Vec<Subscription>,
}

impl InputContextMenuOverlay {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let window_id = window.window_handle().window_id();
        let weak = cx.entity().downgrade();
        if !cx.has_global::<ContextMenuHosts>() {
            cx.set_global(ContextMenuHosts::default());
        }
        cx.global_mut::<ContextMenuHosts>().0.insert(window_id, weak);
        let active_sub = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.dismiss(cx);
            }
        });
        let release = cx.on_release(move |_, cx| {
            if cx.has_global::<ContextMenuHosts>() {
                cx.global_mut::<ContextMenuHosts>().0.remove(&window_id);
            }
        });
        Self { menu: None, key_sub: None, _subs: vec![active_sub, release] }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.menu.is_some()
    }

    fn open(
        &mut self,
        capabilities: gpui_kit::base::input::InputContextMenuCapabilities,
        position: Point<Pixels>,
        action_context: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entries = context_menu_entries(capabilities);
        let selected_idx = entries.iter().position(|e| e.enabled);
        self.menu = Some(InputContextMenu { capabilities, position, action_context, selected_idx });
        let handle = window.window_handle();
        let weak = cx.entity().downgrade();
        self.key_sub = Some(cx.intercept_keystrokes(move |ev, window, cx| {
            if window.window_handle() != handle {
                return;
            }
            let Some(this) = weak.upgrade() else {
                return;
            };
            if this.update(cx, |this, cx| this.handle_key(&ev.keystroke, window, cx)) {
                cx.stop_propagation();
            }
        }));
        cx.notify();
    }

    fn handle_key(&mut self, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu.is_none() {
            return false;
        }
        match ks.key.as_str() {
            "escape" => {
                self.dismiss(cx);
            }
            "down" => {
                self.step_selection(true, cx);
            }
            "up" => {
                self.step_selection(false, cx);
            }
            "home" => {
                self.select_edge(true, cx);
            }
            "end" => {
                self.select_edge(false, cx);
            }
            "enter" | "space" => {
                if let Some(menu) = self.menu.as_ref() {
                    let entries = context_menu_entries(menu.capabilities);
                    if let Some(entry) = menu.selected_idx.and_then(|i| entries.get(i)).filter(|e| e.enabled) {
                        self.trigger(entry.action, window, cx);
                    }
                }
            }
            _ => {}
        }
        // Swallow all keystrokes while the context menu is open so keys cannot
        // mutate the focused input or trigger background shortcuts underneath.
        true
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.key_sub = None;
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    fn trigger(&mut self, action: fn() -> Box<dyn Action>, window: &mut Window, cx: &mut Context<Self>) {
        self.key_sub = None;
        let focus = self.menu.take().and_then(|m| m.action_context);
        cx.notify();
        if let Some(handle) = focus.as_ref() {
            if !handle.is_focused(window) {
                handle.focus(window, cx);
            }
        }
        window.dispatch_action(action(), cx);
    }

    fn step_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        let entries = context_menu_entries(menu.capabilities);
        let enabled: Vec<usize> = entries.iter().enumerate().filter_map(|(i, e)| e.enabled.then_some(i)).collect();
        if enabled.is_empty() {
            menu.selected_idx = None;
            return;
        }
        menu.selected_idx = Some(match menu.selected_idx.and_then(|cur| enabled.iter().position(|&i| i == cur)) {
            Some(pos) if forward => enabled[(pos + 1) % enabled.len()],
            Some(pos) => enabled[(pos + enabled.len() - 1) % enabled.len()],
            None if forward => enabled[0],
            None => *enabled.last().unwrap(),
        });
        cx.notify();
    }

    fn select_edge(&mut self, first: bool, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        let entries = context_menu_entries(menu.capabilities);
        menu.selected_idx = if first { entries.iter().position(|e| e.enabled) } else { entries.iter().rposition(|e| e.enabled) };
        cx.notify();
    }
}

impl Render for InputContextMenuOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(menu) = self.menu.as_ref() else {
            return div().into_any_element();
        };
        let entries = context_menu_entries(menu.capabilities);
        let selected_idx = menu.selected_idx;
        let bounds = window.viewport_size();
        let menu_w = px(156.);
        let menu_h = px(140.);
        let left = menu.position.x.min((bounds.width - menu_w - px(8.)).max(px(8.))).max(px(8.));
        let top = menu.position.y.min((bounds.height - menu_h - px(8.)).max(px(8.))).max(px(8.));

        let mut panel = div()
            .id("input-context-menu-panel")
            .role(Role::Menu)
            .absolute()
            .left(left)
            .top(top)
            .w(menu_w)
            .p(px(4.))
            .rounded(px(8.))
            .bg(theme::navbar_background())
            .border_1()
            .border_color(theme::ink_a(0.14))
            .shadow_md()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());

        for (idx, entry) in entries.into_iter().enumerate() {
            if entry.separator_before {
                panel = panel.child(div().h(px(1.)).my(px(3.)).bg(theme::ink_a(0.1)));
            }
            let selected = entry.enabled && selected_idx == Some(idx);
            let action = entry.action;
            let a11y_overlay = cx.entity().clone();
            let row = div()
                .id(entry.id)
                .role(Role::MenuItem)
                .aria_label(entry.label)
                .aria_selected(selected)
                .px(px(10.))
                .py(px(6.))
                .rounded(px(6.))
                .text_size(px(13.))
                .text_color(if entry.enabled { theme::text_primary() } else { theme::text_muted() })
                .when(selected, |d| d.bg(theme::ink_a(0.1)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if entry.enabled {
                            this.trigger(action, window, cx);
                        }
                    }),
                )
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .when(entry.enabled, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(theme::ink_a(0.1)))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered {
                                if let Some(menu) = this.menu.as_mut() {
                                    if menu.selected_idx != Some(idx) {
                                        menu.selected_idx = Some(idx);
                                        cx.notify();
                                    }
                                }
                            }
                        }))
                        .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
                            a11y_overlay.update(cx, |this, cx| this.trigger(action, window, cx));
                        })
                })
                .child(entry.label);
            panel = panel.child(row);
        }

        let backdrop = div()
            .id("input-context-menu-backdrop")
            .w(bounds.width)
            .h(bounds.height)
            .relative()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _window, cx| {
                    cx.stop_propagation();
                    this.dismiss(cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _window, cx| {
                    cx.stop_propagation();
                    this.dismiss(cx);
                }),
            )
            .child(panel);

        deferred(anchored().position(point(px(0.), px(0.))).child(backdrop)).with_priority(CONTEXT_MENU_PRIORITY).into_any_element()
    }
}

struct WindowChrome {
    context_menu: Entity<InputContextMenuOverlay>,
}

impl WindowChrome {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let context_menu = cx.new(|cx| InputContextMenuOverlay::new(window, cx));
        Self { context_menu }
    }
}

impl RootPlugin for WindowChrome {
    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.set_rem_size(px(16.));
        TextSelection::activate_scope(Default::default(), window, cx);
    }

    fn style(&self, surface: &mut Stateful<Div>, _window: &mut Window, _cx: &mut App) {
        surface
            .style()
            .refine(&StyleRefinement::default().font_family(theme::font_body()).bg(theme::background()).text_color(theme::text_primary()));
    }

    fn decorate(&self, surface: AnyElement, _root: &Root, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        WindowBorder { child: surface }
    }
}

impl Render for WindowChrome {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.context_menu.clone()
    }
}

#[derive(IntoElement)]
struct WindowBorder {
    child: AnyElement,
}

impl RenderOnce for WindowBorder {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let Decorations::Client { tiling } = window.window_decorations() else {
            return self.child;
        };
        // Keep the platform client inset stable. When the window is tiled on all sides we stop
        // drawing shadow padding, but `set_client_inset` must still use the full shadow size.
        // Clearing it makes the first resize after restore double-count the shadow in
        // `compute_outer_size`, and the window jumps larger.
        let is_tiled = tiling.top && tiling.bottom && tiling.left && tiling.right;
        let platform_inset = SHADOW_SIZE;
        let visual_shadow = if is_tiled { px(0.0) } else { SHADOW_SIZE };
        window.set_client_inset(platform_inset);
        let window_size = window.window_bounds().get_bounds().size;
        let is_window_active = window.is_window_active();
        let border_color = if theme::is_light() { Hsla { h: 0., s: 0., l: 0.8, a: 1.0 } } else { Hsla { h: 0., s: 0., l: 0.2, a: 1.0 } };

        div()
            .id("window-backdrop")
            .bg(transparent_black())
            .flex()
            .flex_col()
            .overflow_hidden()
            .when(!(tiling.top || tiling.right), |d| d.rounded_tr(BORDER_RADIUS))
            .when(!(tiling.top || tiling.left), |d| d.rounded_tl(BORDER_RADIUS))
            .when(!tiling.top, |d| d.pt(visual_shadow))
            .when(!tiling.bottom, |d| d.pb(visual_shadow))
            .when(!tiling.left, |d| d.pl(visual_shadow))
            .when(!tiling.right, |d| d.pr(visual_shadow))
            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                let Decorations::Client { tiling } = window.window_decorations() else {
                    return;
                };
                if tiling.top && tiling.bottom && tiling.left && tiling.right {
                    return;
                }
                let size = window.window_bounds().get_bounds().size;
                let pos = window.mouse_position();
                let insets = client_frame_insets(platform_inset, &tiling);
                if let Some(edge) = resize_edge(pos, size, insets, &tiling, RESIZE_HIT_SIZE) {
                    window.start_window_resize(edge);
                }
            })
            .size_full()
            .child(
                div()
                    .cursor(CursorStyle::default())
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .when(!(tiling.top || tiling.right), |d| d.rounded_tr(BORDER_RADIUS))
                    .when(!(tiling.top || tiling.left), |d| d.rounded_tl(BORDER_RADIUS))
                    .border_color(border_color)
                    .when(!tiling.top, |d| d.border_t(BORDER_SIZE))
                    .when(!tiling.bottom, |d| d.border_b(BORDER_SIZE))
                    .when(!tiling.left, |d| d.border_l(BORDER_SIZE))
                    .when(!tiling.right, |d| d.border_r(BORDER_SIZE))
                    .when(!tiling.is_tiled(), |d| {
                        let opacity = if is_window_active { 1.0 } else { 0.7 };
                        d.shadow(vec![
                            BoxShadow {
                                color: Hsla { h: 0., s: 0., l: 0., a: 0.18 * opacity },
                                blur_radius: px(10.),
                                spread_radius: px(-1.),
                                offset: point(px(0.0), px(2.0)),
                                inset: false,
                            },
                            BoxShadow {
                                color: Hsla { h: 0., s: 0., l: 0., a: 0.18 * opacity },
                                blur_radius: px(3.),
                                spread_radius: px(0.),
                                offset: point(px(0.0), px(1.0)),
                                inset: false,
                            },
                        ])
                    })
                    .on_mouse_move(|_, _, cx| {
                        cx.stop_propagation();
                    })
                    .bg(transparent_black())
                    .child(self.child),
            )
            .child(div().absolute().size_full().children(resize_hit_zones(window_size, platform_inset, RESIZE_HIT_SIZE, &tiling)))
            .into_any_element()
    }
}

fn cursor_style_for_resize_edge(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

fn resize_hit_zones(window_size: Size<Pixels>, shadow_size: Pixels, hit_size: Pixels, tiling: &Tiling) -> Vec<AnyElement> {
    if tiling.top && tiling.bottom && tiling.left && tiling.right {
        return Vec::new();
    }
    let insets = client_frame_insets(shadow_size, tiling);
    let inner_left = insets.left;
    let inner_right = window_size.width - insets.right;
    let inner_top = insets.top;
    let inner_bottom = window_size.height - insets.bottom;
    let frame_origin = point(insets.left, insets.top);
    let band = hit_size + hit_size;
    let span_x = inner_right - inner_left + band;
    let span_y = inner_bottom - inner_top + band;

    let mut zones: Vec<AnyElement> = Vec::new();
    let mut push_zone = |edge: ResizeEdge, origin: Point<Pixels>, zone_size: Size<Pixels>| {
        let origin = origin - frame_origin;
        zones.push(
            div()
                .absolute()
                .left(origin.x)
                .top(origin.y)
                .w(zone_size.width)
                .h(zone_size.height)
                .cursor(cursor_style_for_resize_edge(edge))
                .into_any_element(),
        );
    };

    if !tiling.top {
        push_zone(ResizeEdge::Top, point(inner_left - hit_size, inner_top - hit_size), Size::new(span_x, band));
    }
    if !tiling.bottom {
        push_zone(ResizeEdge::Bottom, point(inner_left - hit_size, inner_bottom - hit_size), Size::new(span_x, band));
    }
    if !tiling.left {
        push_zone(ResizeEdge::Left, point(inner_left - hit_size, inner_top - hit_size), Size::new(band, span_y));
    }
    if !tiling.right {
        push_zone(ResizeEdge::Right, point(inner_right - hit_size, inner_top - hit_size), Size::new(band, span_y));
    }
    if !tiling.top && !tiling.left {
        push_zone(ResizeEdge::TopLeft, point(inner_left - hit_size, inner_top - hit_size), Size::new(band, band));
    }
    if !tiling.top && !tiling.right {
        push_zone(ResizeEdge::TopRight, point(inner_right - hit_size, inner_top - hit_size), Size::new(band, band));
    }
    if !tiling.bottom && !tiling.left {
        push_zone(ResizeEdge::BottomLeft, point(inner_left - hit_size, inner_bottom - hit_size), Size::new(band, band));
    }
    if !tiling.bottom && !tiling.right {
        push_zone(ResizeEdge::BottomRight, point(inner_right - hit_size, inner_bottom - hit_size), Size::new(band, band));
    }
    zones
}

fn resize_edge(pos: Point<Pixels>, size: Size<Pixels>, insets: Edges<Pixels>, tiling: &Tiling, hit_size: Pixels) -> Option<ResizeEdge> {
    let inner_left = insets.left;
    let inner_right = size.width - insets.right;
    let inner_top = insets.top;
    let inner_bottom = size.height - insets.bottom;

    let on_left = pos.x >= inner_left - hit_size
        && pos.x <= inner_left + hit_size
        && pos.y >= inner_top - hit_size
        && pos.y <= inner_bottom + hit_size;
    let on_right = pos.x >= inner_right - hit_size
        && pos.x <= inner_right + hit_size
        && pos.y >= inner_top - hit_size
        && pos.y <= inner_bottom + hit_size;
    let on_top =
        pos.y >= inner_top - hit_size && pos.y <= inner_top + hit_size && pos.x >= inner_left - hit_size && pos.x <= inner_right + hit_size;
    let on_bottom = pos.y >= inner_bottom - hit_size
        && pos.y <= inner_bottom + hit_size
        && pos.x >= inner_left - hit_size
        && pos.x <= inner_right + hit_size;

    if !tiling.top && !tiling.left && on_top && on_left {
        return Some(ResizeEdge::TopLeft);
    }
    if !tiling.top && !tiling.right && on_top && on_right {
        return Some(ResizeEdge::TopRight);
    }
    if !tiling.bottom && !tiling.left && on_bottom && on_left {
        return Some(ResizeEdge::BottomLeft);
    }
    if !tiling.bottom && !tiling.right && on_bottom && on_right {
        return Some(ResizeEdge::BottomRight);
    }
    if !tiling.top && on_top {
        return Some(ResizeEdge::Top);
    }
    if !tiling.bottom && on_bottom {
        return Some(ResizeEdge::Bottom);
    }
    if !tiling.left && on_left {
        return Some(ResizeEdge::Left);
    }
    if !tiling.right && on_right {
        return Some(ResizeEdge::Right);
    }
    None
}
