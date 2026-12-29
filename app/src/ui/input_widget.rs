// Adapted from `gpui-component` 0.7.1 (`src/input/input.rs`), Copyright 2024 - 2026 Longbridge
// <https://longbridge.com>, licensed under the Apache License, Version 2.0 (see
// `licenses/Apache-2.0.txt`). Modified for Heronite to sit directly on `gpui-base` and integrate
// with Heronite's input context menu overlay.

use std::rc::Rc;

use gpui_kit::base::input::{InputBaseState, InputModeKind, InputState, TextareaState};
use gpui_kit::base::InputBase;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::window_area::show_input_context_menu;

const LINE_HEIGHT: Rems = Rems(1.25);

fn editor_style(cx: &App) -> gpui_kit::base::input::InputEditorStyle {
    let c = &gpui_kit::base::Theme::global(cx).tokens.colors;
    gpui_kit::base::input::InputEditorStyle {
        foreground: c.foreground,
        muted_foreground: c.muted_foreground,
        background: c.surface,
        border: c.border,
        selection: c.selection,
        caret: crate::theme::ink_a(0.9),
        ..Default::default()
    }
}

/// The accessible frame both fields are drawn in, with `state` set up for this draw.
fn input_frame<M: InputModeKind>(
    state: &Entity<InputBaseState<M>>,
    paddings: Edges<Pixels>,
    text_align: Option<TextAlign>,
    role: Role,
    window: &mut Window,
    cx: &mut App,
) -> InputBase {
    let focus_handle = state.read(cx).focus_handle(cx);
    let style = editor_style(cx);
    state.update(cx, |s, cx| {
        s.set_editor_paddings(paddings);
        s.set_editor_style(style);
        s.set_text_align(text_align.unwrap_or(TextAlign::Left), cx);
        let handle = focus_handle.clone();
        s.on_context_menu(Rc::new(move |_, capabilities, position, window, cx| {
            show_input_context_menu(capabilities, position, Some(handle.clone()), window, cx);
        }));
    });

    let read = state.read(cx);
    let pres = read.presentation();
    let disabled = pres.is_disabled();
    let editable = !disabled && !pres.is_readonly();
    let placeholder = Some(pres.placeholder().clone()).filter(|p| !p.is_empty());
    let a11y_value = (window.is_a11y_active() && !pres.is_masked()).then(|| read.value().to_string());
    let focused = focus_handle.is_focused(window) && !disabled;
    let frame_focus_handle =
        window.use_keyed_state(("input-frame-focus", state.entity_id()), cx, |_, cx| cx.focus_handle()).read(cx).clone();
    let focused = focused || (frame_focus_handle.contains_focused(window, cx) && !disabled);

    let a11y_focus_state = state.clone();
    let a11y_value_state = state.clone();
    InputBase::new(("input", state.entity_id()))
        .focused(focused)
        .disabled(disabled)
        .track_focus(&frame_focus_handle)
        .role(role)
        .when_some(placeholder.clone(), |this, label| this.accessibility_label(label))
        .when_some(placeholder, |this, placeholder| this.aria_placeholder(placeholder))
        .when_some(a11y_value, |this, value| this.aria_value(value))
        .on_a11y_action(AccessibleAction::Focus, move |_, window, cx| {
            a11y_focus_state.update(cx, |s, cx| {
                if !s.presentation().is_disabled() {
                    s.focus(window, cx);
                }
            });
        })
        .when(editable, |this| {
            this.on_a11y_action(AccessibleAction::SetValue, move |data, window, cx| {
                if let Some(accesskit::ActionData::Value(value)) = data {
                    a11y_value_state.update(cx, |s, cx| {
                        let pres = s.presentation();
                        if !pres.is_disabled() && !pres.is_readonly() {
                            s.replace_all(value.to_string(), window, cx);
                        }
                    });
                }
            })
        })
        .flex()
        .size_full()
        .line_height(LINE_HEIGHT)
        .text_sm()
        .items_center()
        .gap(px(6.))
}

#[derive(IntoElement)]
pub struct Input {
    state: Entity<InputState>,
    style: StyleRefinement,
    disabled: bool,
}

impl Input {
    pub fn new(state: &Entity<InputState>) -> Self {
        Self { state: state.clone(), style: StyleRefinement::default(), disabled: false }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Styled for Input {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Input {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (state, disabled) = (self.state, self.disabled);
        state.update(cx, |s, cx| s.set_disabled(disabled, cx));
        let mut el = input_frame(&state, Edges::default(), self.style.text.text_align, Role::TextInput, window, cx)
            .when(disabled, |this| this.capture_any_mouse_down(|_, _, cx| cx.stop_propagation()))
            .px(px(10.))
            .py(px(8.))
            .h_8();
        el.style().refine(&self.style);
        el.child(gpui_kit::base::Input::new(&state)).relative()
    }
}

#[derive(IntoElement)]
pub struct Textarea {
    state: Entity<TextareaState>,
    style: StyleRefinement,
    pad_x: Pixels,
    pad_y: Pixels,
}

impl Textarea {
    pub fn new(state: &Entity<TextareaState>) -> Self {
        Self { state: state.clone(), style: StyleRefinement::default(), pad_x: px(10.), pad_y: px(8.) }
    }

    pub fn paddings(mut self, x: Pixels, y: Pixels) -> Self {
        self.pad_x = x;
        self.pad_y = y;
        self
    }
}

impl Styled for Textarea {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Textarea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state;
        let paddings = Edges { top: self.pad_y, right: self.pad_x, bottom: self.pad_y, left: self.pad_x };
        let mut el = input_frame(&state, paddings, self.style.text.text_align, Role::MultilineTextInput, window, cx).h_auto();
        el.style().refine(&self.style);
        el.child(div().flex().flex_col().size_full().child(div().relative().flex_1().child(gpui_kit::base::Textarea::new(&state))))
            .relative()
    }
}
