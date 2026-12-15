use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::kit::{self, u};
use super::list::{ListNav, Outcome, Row};
use super::{hint, Btn, Hint, Pad, PadTarget};
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

/// The value picked, by its index in the list.
pub struct Picked(pub usize);

pub struct Choice {
    pub label: SharedString,
    /// How many games it shows; `Some(0)` fades it (it can still be picked).
    pub count: Option<usize>,
}

pub struct Picker {
    title: SharedString,
    choices: Vec<Choice>,
    current: usize,
    /// One action row per choice (id = its index), for [`ListNav`].
    rows: Vec<Row>,
    nav: ListNav,
}

impl EventEmitter<Picked> for Picker {}

impl Picker {
    pub fn new(title: impl Into<SharedString>, choices: Vec<Choice>, current: usize) -> Self {
        let rows: Vec<Row> =
            choices.iter().enumerate().map(|(i, c)| Row::action(SharedString::from(i.to_string()), c.label.clone())).collect();
        let mut nav = ListNav::default();
        nav.focus_id(&rows, &current.to_string());
        Self { title: title.into(), choices, current, rows, nav }
    }
}

impl PadTarget for Picker {
    fn on_pad(&mut self, pad: Pad, _: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.nav.on_pad(pad, &self.rows) {
            Outcome::Activate(id) => {
                if let Ok(i) = id.parse() {
                    cx.emit(Picked(i));
                }
            }
            Outcome::Moved | Outcome::Edge(_) | Outcome::Changed(..) => {}
            Outcome::Ignored => return false,
        }
        cx.notify();
        true
    }

    fn hints(&self, _: &App) -> Vec<Hint> {
        vec![hint(Btn::A, tr!("Select")), hint(Btn::B, tr!("Cancel"))]
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (choices, current) = (&self.choices, self.current);
        let list = self.nav.render_with("console-picker", &self.rows, true, |i, _, focused| {
            let c = &choices[i];
            let on = i == current;
            let color: Hsla = if focused { theme::console_on_focus().into() } else { theme::text_primary().into() };
            kit::row_base(focused)
                .when(c.count == Some(0) && !focused, |d| d.opacity(0.45))
                .child(div().relative().flex_none().w(u(22.)).children(on.then(|| icon(Icon::Check, u(20.), color))))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(u(17.))
                        .font_weight(if on { theme::W_BOLD } else { theme::W_REGULAR })
                        .text_color(color)
                        .child(c.label.clone()),
                )
                .children(c.count.map(|n| {
                    div().relative().flex_none().text_size(u(15.)).text_color(Hsla { a: color.a * 0.65, ..color }).child(n.to_string())
                }))
                .into_any_element()
        });
        kit::modal(self.title.clone(), 560., list.min_h_0())
    }
}
