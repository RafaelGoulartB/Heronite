use gpui_kit::component::input::{Backspace, Enter, Escape, InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::kit::{self, u};
use super::pointer::Clickable;
use super::{hint, Btn, Hint, Pad, PadTarget};
use crate::theme;
use crate::ui::fields;
use heronite_i18n::{n_, tr, trc};

pub enum OskEvent {
    Done(String),
    Cancel,
}

const ROWS: [&str; 5] = ["1234567890", "qwertyuiop", "asdfghjkl'", "zxcvbnm,.-", "/:?=&_%#+@"];
const SPECIAL: [&str; 4] = [n_!("Shift"), n_!("Space"), "\u{232b}", n_!("Done")];
const SPECIAL_ROW: usize = ROWS.len();

/// The same editing state handles native input (including composition and clipboard)
/// and the on-screen keys. The window is first available when the keyboard renders.
enum Text {
    Initial(String),
    Line(Entity<InputState>),
    Paragraphs(Entity<TextareaState>),
}

impl Text {
    fn editor(&mut self, multiline: bool, window: &mut Window, cx: &mut App) -> AnyView {
        if let Self::Initial(value) = self {
            *self = if multiline {
                let input = fields::new_textarea(window, cx, value, 3);
                input.update(cx, |s, cx| {
                    s.set_selected_range(value.len()..value.len(), cx);
                    s.focus(window, cx);
                });
                Self::Paragraphs(input)
            } else {
                let input = fields::new_input(window, cx, value, "");
                input.update(cx, |s, cx| s.focus(window, cx));
                Self::Line(input)
            };
        }
        match self {
            Self::Initial(_) => unreachable!(),
            Self::Line(input) => input.clone().into(),
            Self::Paragraphs(input) => input.clone().into(),
        }
    }

    fn value(&self, cx: &App) -> String {
        match self {
            Self::Initial(value) => value.clone(),
            Self::Line(input) => input.read(cx).value().to_string(),
            Self::Paragraphs(input) => input.read(cx).value().to_string(),
        }
    }

    fn type_char(&mut self, ch: char, window: &mut Window, cx: &mut App) {
        match self {
            Self::Initial(value) => value.push(ch),
            Self::Line(input) => input.update(cx, |s, cx| s.replace(ch.to_string(), window, cx)),
            Self::Paragraphs(input) => input.update(cx, |s, cx| s.replace(ch.to_string(), window, cx)),
        }
    }

    fn backspace(&mut self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Initial(value) => {
                value.pop();
            }
            Self::Line(input) => input.focus_handle(cx).dispatch_action(&Backspace, window, cx),
            Self::Paragraphs(input) => input.focus_handle(cx).dispatch_action(&Backspace, window, cx),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Line,
    Multiline,
    Compact,
}

pub struct Osk {
    title: SharedString,
    text: Text,
    row: usize,
    col: usize,
    shift: bool,
    layout: Layout,
    /// A picture above the text (the capture it is about).
    image: Option<std::path::PathBuf>,
}

impl EventEmitter<OskEvent> for Osk {}

impl Osk {
    pub fn new(title: impl Into<SharedString>, initial: &str) -> Self {
        // A single-line editor strips line breaks even when confirming an existing value unchanged.
        let layout = if initial.contains(['\n', '\r']) { Layout::Multiline } else { Layout::Line };
        Self { title: title.into(), text: Text::Initial(initial.to_string()), row: 1, col: 0, shift: false, layout, image: None }
    }

    /// Shows `path` above the text.
    pub fn image(mut self, path: Option<std::path::PathBuf>) -> Self {
        self.image = path;
        self
    }

    /// A longer field, such as a game's notes, where Shift+Enter inserts a line break.
    pub fn multiline(mut self) -> Self {
        self.layout = Layout::Multiline;
        self
    }

    /// A bottom sheet that fills a narrow host's width.
    pub fn compact(mut self) -> Self {
        self.layout = Layout::Compact;
        self
    }

    fn key_at(&self, row: usize, col: usize) -> char {
        let c = ROWS[row].chars().nth(col).unwrap_or(' ');
        if self.shift {
            c.to_ascii_uppercase()
        } else {
            c
        }
    }

    fn row_len(row: usize) -> usize {
        if row == SPECIAL_ROW {
            SPECIAL.len()
        } else {
            ROWS[row].chars().count()
        }
    }

    /// Moves the cursor; returns false at the edges.
    fn step(&mut self, pad: Pad) {
        let (r, c) = (self.row, self.col);
        match pad {
            Pad::Left => self.col = if c == 0 { Self::row_len(r) - 1 } else { c - 1 },
            Pad::Right => self.col = (c + 1) % Self::row_len(r),
            Pad::Up if r > 0 => {
                self.row = r - 1;
                if r == SPECIAL_ROW {
                    self.col = (c * 10 + 5) / SPECIAL.len();
                }
            }
            Pad::Down if r < SPECIAL_ROW => {
                self.row = r + 1;
                if self.row == SPECIAL_ROW {
                    self.col = (c * SPECIAL.len() / 10).min(SPECIAL.len() - 1);
                }
            }
            _ => {}
        }
        self.col = self.col.min(Self::row_len(self.row) - 1);
    }

    fn press(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.row == SPECIAL_ROW {
            match self.col {
                0 => self.shift = !self.shift,
                1 => self.text.type_char(' ', window, cx),
                2 => self.text.backspace(window, cx),
                _ => cx.emit(OskEvent::Done(self.text.value(cx))),
            }
        } else {
            let c = self.key_at(self.row, self.col);
            self.text.type_char(c, window, cx);
            self.shift = false;
        }
    }
}

impl PadTarget for Osk {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match pad {
            Pad::Up | Pad::Down | Pad::Left | Pad::Right => self.step(pad),
            Pad::A => self.press(window, cx),
            Pad::X => self.text.backspace(window, cx),
            Pad::Y => self.text.type_char(' ', window, cx),
            Pad::LT | Pad::LB => self.shift = !self.shift,
            Pad::Start | Pad::RT => cx.emit(OskEvent::Done(self.text.value(cx))),
            Pad::B => cx.emit(OskEvent::Cancel),
            _ => return false,
        }
        cx.notify();
        true
    }

    fn hints(&self, _: &App) -> Vec<Hint> {
        keyboard_hints(super::look::glyphs() == heronite_data::console_theme::Glyphs::Keyboard)
    }
}

/// Key height and text size, full size and compact.
const KEY: (f32, f32) = (52., 19.);
const KEY_COMPACT: (f32, f32) = (42., 16.);

/// The buttons of the keyboard, for a host that draws its own hints.
pub fn keyboard_hints(keys: bool) -> Vec<Hint> {
    if keys {
        return vec![
            hint(Btn::X, trc!("keyboard", "Delete")).key("Backspace"),
            hint(Btn::Start, tr!("Done")).key("Enter"),
            hint(Btn::B, tr!("Cancel")),
        ];
    }
    vec![
        hint(Btn::A, tr!("Type")),
        hint(Btn::X, trc!("keyboard", "Delete")),
        hint(Btn::Y, tr!("Space")),
        hint(Btn::LT, tr!("Shift")),
        hint(Btn::Start, tr!("Done")),
        hint(Btn::B, tr!("Cancel")),
    ]
}

fn key(label: String, focused: bool, wide: f32, on: bool, (h, text): (f32, f32)) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_grow(1.)
        .flex_basis(u(wide))
        .min_w_0()
        .h(u(h))
        .rounded(u(12.))
        .text_size(u(text))
        .when(focused, |d| d.relative().text_color(theme::console_on_focus()).font_weight(theme::W_BOLD).child(kit::focus_pill(12.)))
        .when(!focused, |d| d.bg(if on { theme::accent_tint() } else { kit::ink(0.07) }).text_color(theme::text_primary()))
        .child(div().relative().child(label))
}

impl Osk {
    /// A click on the key at `row`, `col`: it is typed (or used) at once.
    fn click_key(row: usize, col: usize, cx: &mut Context<Self>) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |_, window, cx| {
            cx.stop_propagation();
            this.update(cx, |k, cx| {
                (k.row, k.col) = (row, col);
                k.press(window, cx);
                cx.notify();
            })
            .ok();
        }
    }

    fn grid(&self, cx: &mut Context<Self>) -> Div {
        let (gap, size, letter, (space, other)) =
            if self.layout == Layout::Compact { (6., KEY_COMPACT, 30., (110., 60.)) } else { (8., KEY, 56., (300., 110.)) };
        let mut grid = div().flex().flex_col().gap(u(gap));
        for (r, line) in ROWS.iter().enumerate() {
            grid = grid.child(div().flex().gap(u(gap)).children(line.chars().enumerate().map(|(c, _)| {
                key(self.key_at(r, c).to_string(), self.row == r && self.col == c, letter, false, size)
                    .on_mouse_down(MouseButton::Left, Self::click_key(r, c, cx))
            })));
        }
        grid.child(div().flex().gap(u(gap)).children(SPECIAL.iter().enumerate().map(|(i, label)| {
            let wide = if i == 1 { space } else { other };
            key(tr(label).to_string(), self.row == SPECIAL_ROW && self.col == i, wide, i == 0 && self.shift, size)
                .on_mouse_down(MouseButton::Left, Self::click_key(SPECIAL_ROW, i, cx))
        })))
    }

    /// The compact sheet: title, the text over a few lines, the keys.
    fn render_compact(&self, editor: AnyView, cx: &mut Context<Self>) -> Div {
        let field = div()
            .h(u(86.))
            .px(u(14.))
            .py(u(10.))
            .rounded(u(14.))
            .bg(kit::well(0.35))
            .border_1()
            .border_color(theme::accent_tint_border())
            .text_size(u(16.))
            .line_height(u(22.))
            .text_color(theme::text_primary())
            .child(editor);
        // A click on the dim cancels; the sheet takes its own clicks.
        let dim = div().absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(Self::click_out));
        div().absolute().inset_0().child(dim.child(kit::scrim())).child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .eats_clicks()
                .flex()
                .flex_col()
                .gap(u(12.))
                .px(u(14.))
                .pt(u(18.))
                .pb(u(14.))
                .rounded_t(u(24.))
                .bg(theme::console_sidebar())
                .border_t_1()
                .border_b_1()
                .border_color(kit::ink(0.1))
                .child(kit::title(self.title.clone(), 18.).px(u(4.)))
                .children(self.image.clone().map(|path| {
                    div()
                        .h(u(120.))
                        .rounded(u(12.))
                        .overflow_hidden()
                        .bg(kit::well(0.35))
                        .child(img(path).size_full().rounded(u(12.)).object_fit(ObjectFit::Cover))
                }))
                .child(field)
                .child(self.grid(cx)),
        )
    }

    fn click_out(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        cx.emit(OskEvent::Cancel);
    }

    fn render_full(&self, editor: AnyView, cx: &mut Context<Self>) -> Div {
        let grid = self.grid(cx);
        let field = div()
            .flex()
            .items_center()
            .h(u(56.))
            .when(self.layout == Layout::Multiline, |d| d.h(u(96.)).py(u(10.)).line_height(u(24.)))
            .px(u(20.))
            .rounded(u(14.))
            .bg(kit::well(0.35))
            .border_1()
            .border_color(kit::ink(0.12))
            .text_size(u(20.))
            .text_color(theme::text_primary())
            .child(editor);
        div().absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(Self::click_out)).child(kit::scrim()).child(
            div().absolute().left_0().right_0().bottom(u(70.)).flex().justify_center().child(kit::panel_in(
                "osk-panel",
                div()
                    .w(u(820.))
                    .flex()
                    .flex_col()
                    .gap(u(16.))
                    .p(u(24.))
                    .rounded(u(24.))
                    .bg(theme::console_sidebar())
                    .border_1()
                    .border_color(kit::ink(0.1))
                    .child(kit::title(self.title.clone(), 22.))
                    .shadow(kit::shadow(0.5, 18., 48.))
                    .eats_clicks()
                    .child(field)
                    .child(grid),
            )),
        )
    }
}

impl Render for Osk {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = self.text.editor(self.layout != Layout::Line, window, cx);
        let root = if self.layout == Layout::Compact { self.render_compact(editor, cx) } else { self.render_full(editor, cx) };
        root.key_context(super::input::TEXT_ENTRY)
            .capture_action(cx.listener(|this, enter: &Enter, _, cx| {
                if this.layout != Layout::Line && enter.shift {
                    cx.propagate();
                } else {
                    cx.stop_propagation();
                    cx.emit(OskEvent::Done(this.text.value(cx)));
                }
            }))
            .capture_action(cx.listener(|_, _: &Escape, _, cx| {
                cx.stop_propagation();
                cx.emit(OskEvent::Cancel);
            }))
    }
}
