//! The user's rating: the control that gives it (stars by halves, or a number out of 100, see
//! [`Scale`]) and how it is drawn elsewhere.

use std::cell::Cell;
use std::rc::Rc;

use crate::ui::input_widget::Input;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::ratings::{self, half_stars, Scale};
use heronite_i18n::tr;

use super::focus_left::{score_color, STAR};
use super::CollectionView;
use crate::icons::Icon;
use crate::theme;
use crate::ui::fields::new_input;
use crate::ui::{icon, tooltip};

/// Where a rating control is: the page and a menu over it may show one each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Page,
    Menu,
}

/// Whose rating it gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Rated {
    Game(SharedString),
    /// The games selected in the list.
    Selection,
}

#[derive(Default)]
pub(super) struct RatingUi {
    /// The rating under the pointer, shown before it is given.
    hover: Option<(Place, u8)>,
    /// The control the pointer is over: its "Clear" shows.
    over: Option<Place>,
    /// Where the bars are, to read the pointer on them.
    bars: [Rc<Cell<Bounds<Pixels>>>; 2],
    typing: Option<Typing>,
}

impl RatingUi {
    /// The control under the pointer is another game's now: no leave event comes.
    pub fn leave(&mut self) {
        self.hover = None;
        self.over = None;
    }
}

/// The number being typed.
struct Typing {
    place: Place,
    rated: Rated,
    input: Entity<InputState>,
    _sub: Subscription,
}

const SEGMENTS: u8 = 10;

/// A star `halves` full (`0..=2`), over `empty`.
fn star(halves: u8, size: f32, empty: impl IntoElement) -> Div {
    let full = icon(Icon::Star, px(size), theme::readable(rgb(STAR)));
    let filled = div().absolute().top_0().left_0().h_full().w(px(size * f32::from(halves) / 2.)).overflow_hidden().child(full);
    div().relative().flex_none().size(px(size)).when(halves < 2, |d| d.child(empty)).when(halves > 0, |d| d.child(filled))
}

/// How full star `n` (`1..=5`) is, for a rating drawn as `half_stars`.
fn fill(n: u8, half_stars: u8) -> u8 {
    half_stars.saturating_sub((n - 1) * 2).min(2)
}

/// A rating as the captions under covers show it.
pub(super) fn mark(rating: u8) -> Div {
    match ratings::scale() {
        Scale::Stars => div()
            .flex()
            .items_center()
            .children((1..=5).map(|n| star(fill(n, half_stars(rating)), 13., icon(Icon::Star, px(13.), theme::ink_a(0.2))))),
        Scale::Hundred => score_chip(f64::from(rating), rating.to_string()),
    }
}

/// A score on its colour: green, amber or red.
pub(super) fn score_chip(score: f64, text: impl Into<SharedString>) -> Div {
    let color = score_color(score);
    div()
        .flex_none()
        .px(px(7.))
        .rounded(px(5.))
        .bg(Rgba { a: 0.16, ..color })
        .font_weight(theme::W_BOLD)
        .text_color(theme::readable(color))
        .child(text.into())
}

/// The rating at `x` of a bar: its left end is 1, its right end 100.
fn rating_at(bar: Bounds<Pixels>, x: Pixels) -> Option<u8> {
    let width = f32::from(bar.size.width);
    (width > 0.).then(|| (f32::from(x - bar.origin.x) / width * 100.).ceil().clamp(1., 100.) as u8)
}

/// What was typed: `None` when it is no number, `Some(None)` for no rating.
fn typed(text: &str) -> Option<Option<u8>> {
    let text = text.trim();
    if text.is_empty() {
        return Some(None);
    }
    let n: f64 = text.replace(',', ".").parse().ok().filter(|n: &f64| n.is_finite())?;
    Some(Some(n.round().clamp(0., 100.) as u8).filter(|n| *n > 0))
}

impl CollectionView {
    /// "Your rating" of a game, on its page or in the grid's panel.
    pub(super) fn rating_row(&self, key: &SharedString, cx: &mut Context<Self>) -> Div {
        self.rating_control(Place::Page, Rated::Game(key.clone()), self.facts.rating(key), cx)
            .pt(px(4.))
            .text_size(px(13.))
            // Sits on the art, not on a panel.
            .text_color(theme::ink_a(0.66))
    }

    /// The label and what gives the rating, in the scale of Settings → Library.
    pub(super) fn rating_control(&self, place: Place, rated: Rated, rating: Option<u8>, cx: &mut Context<Self>) -> Div {
        let id = |part: &str| SharedString::from(format!("rating-{}-{part}", if place == Place::Page { "page" } else { "menu" }));
        let clear = (rating.is_some() && self.rating.over == Some(place)).then(|| {
            let rated = rated.clone();
            div()
                .id(id("clear"))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(20.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(|s| s.bg(theme::ink_a(0.1)))
                .child(icon(Icon::Close, px(14.), theme::ink_a(0.6)))
                .tooltip(tooltip(tr!("Clear rating")))
                .on_click(cx.listener(move |this, _, _, cx| this.rate(place, &rated, None, cx)))
        });
        let shown = self.rating.hover.filter(|(p, _)| *p == place).map(|(_, r)| r).or(rating);
        let (value, bar) = match ratings::scale() {
            Scale::Stars => (self.stars(place, &rated, rating, shown, id, cx).into_any_element(), None),
            Scale::Hundred => {
                (self.number(place, &rated, rating, shown, id("number"), cx), Some(self.bar(place, &rated, shown, id("bar"), cx)))
            }
        };
        let line = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .min_h(px(24.))
            .child(div().flex_1().min_w_0().truncate().child(tr!("Your rating")))
            .child(div().flex().flex_none().items_center().gap(px(4.)).children(clear).child(value));
        let body = div().id(id("row")).flex().flex_col().gap(px(4.)).child(line).children(bar).on_hover(cx.listener(
            move |this, over: &bool, _, cx| {
                this.rating.over = over.then_some(place);
                cx.notify();
            },
        ));
        div().flex().flex_col().min_w_0().child(body)
    }

    /// Five stars; each half of one is a rating of its own.
    fn stars(
        &self,
        place: Place,
        rated: &Rated,
        rating: Option<u8>,
        shown: Option<u8>,
        id: impl Fn(&str) -> SharedString,
        cx: &mut Context<Self>,
    ) -> Div {
        let halves = shown.map_or(0, half_stars);
        div().flex().items_center().mr(px(-2.)).children((1..=5u8).map(|n| {
            // The halves touch, so the pointer is always over one of them.
            let half = |right: bool, cx: &mut Context<Self>| {
                let points = n * 20 - if right { 0 } else { 10 };
                let rated = rated.clone();
                div()
                    .id(id(&format!("{points}")))
                    .absolute()
                    .top_0()
                    .h_full()
                    .w(relative(0.5))
                    .when(right, |d| d.right_0())
                    .when(!right, |d| d.left_0())
                    .cursor_pointer()
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        if *over {
                            this.rating.hover = Some((place, points));
                        } else if this.rating.hover == Some((place, points)) {
                            this.rating.hover = None;
                        }
                        cx.notify();
                    }))
                    // The stars already shown clear the rating.
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let same = rating.map(half_stars) == Some(half_stars(points));
                        this.rate(place, &rated, (!same).then_some(points), cx);
                    }))
            };
            div()
                .relative()
                .flex_none()
                .p(px(2.))
                .child(star(fill(n, halves), 20., icon(Icon::StarBorder, px(20.), theme::ink_a(0.42))))
                .child(half(false, cx))
                .child(half(true, cx))
        }))
    }

    /// The number out of 100; a click types another.
    fn number(
        &self,
        place: Place,
        rated: &Rated,
        rating: Option<u8>,
        shown: Option<u8>,
        id: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(t) = self.rating.typing.as_ref().filter(|t| t.place == place && t.rated == *rated) {
            return div()
                .id(id)
                .w(px(48.))
                .h(px(24.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .border_1()
                .border_color(theme::accent())
                .bg(theme::ink_a(0.05))
                .text_color(theme::text_bright())
                .overflow_hidden()
                .child(Input::new(&t.input).text_size(px(13.)).px(px(8.)))
                .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        this.rating.typing = None;
                        window.focus(&this.focus_handle, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .into_any_element();
        }
        let chip = match shown {
            Some(r) => score_chip(f64::from(r), r.to_string()),
            None => div().flex_none().px(px(7.)).rounded(px(5.)).bg(theme::ink_a(0.06)).text_color(theme::ink_a(0.6)).child("\u{2013}"),
        };
        let rated = rated.clone();
        chip.id(id)
            .min_w(px(36.))
            .flex()
            .justify_center()
            .cursor_text()
            .tooltip(tooltip(tr!("Type a rating")))
            .on_click(cx.listener(move |this, _, window, cx| this.type_rating(place, rated.clone(), rating, window, cx)))
            .into_any_element()
    }

    /// The bar filled up to the rating, a block for every ten points.
    fn bar(&self, place: Place, rated: &Rated, shown: Option<u8>, id: SharedString, cx: &mut Context<Self>) -> Stateful<Div> {
        let shown = shown.unwrap_or(0);
        let color = theme::readable(score_color(f64::from(shown)));
        let cell = self.rating.bars[place as usize].clone();
        let blocks = (0..SEGMENTS).map(|n| {
            let part = ((f32::from(shown) - f32::from(n) * 10.) / 10.).clamp(0., 1.);
            div()
                .flex_1()
                .h(px(8.))
                .rounded(px(3.))
                .overflow_hidden()
                .bg(theme::ink_a(0.12))
                .when(part > 0., |d| d.child(div().h_full().w(relative(part)).bg(color)))
        });
        let rated = rated.clone();
        div()
            .id(id)
            .relative()
            .flex()
            .gap(px(3.))
            .w_full()
            .py(px(4.))
            .cursor_pointer()
            .children(blocks)
            .child(canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().inset_0())
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                let at = rating_at(this.rating.bars[place as usize].get(), ev.position.x).map(|r| (place, r));
                if this.rating.hover != at {
                    this.rating.hover = at;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if !over && this.rating.hover.is_some_and(|(p, _)| p == place) {
                    this.rating.hover = None;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseUpEvent, _, cx| {
                    if let Some(r) = rating_at(this.rating.bars[place as usize].get(), ev.position.x) {
                        this.rate(place, &rated, Some(r), cx);
                    }
                }),
            )
    }

    /// Gives the rating picked on a control; one in a menu closes it.
    fn rate(&mut self, place: Place, rated: &Rated, rating: Option<u8>, cx: &mut Context<Self>) {
        self.rating.hover = None;
        self.rating.typing = None;
        match rated {
            Rated::Game(key) => self.set_rating(key, rating, cx),
            Rated::Selection => self.batch_rating(rating, cx),
        }
        if place == Place::Menu {
            self.rating.over = None;
            self.context_menu = None;
        }
        cx.notify();
    }

    fn type_rating(&mut self, place: Place, rated: Rated, rating: Option<u8>, window: &mut Window, cx: &mut Context<Self>) {
        let input = new_input(window, cx, &rating.map(|r| r.to_string()).unwrap_or_default(), "");
        input.update(cx, |s, cx| s.focus(window, cx));
        let sub = cx.subscribe_in(&input, window, |this, state, ev: &InputEvent, window, cx| {
            if !matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                return;
            }
            let Some(t) = this.rating.typing.take_if(|t| t.input == *state) else { return };
            let text = state.read(cx).value().to_string();
            if matches!(ev, InputEvent::PressEnter { .. }) {
                window.focus(&this.focus_handle, cx);
            }
            // What is no number changes nothing.
            if let Some(rating) = typed(&text) {
                this.rate(t.place, &t.rated, rating, cx);
            }
            cx.notify();
        });
        self.rating.typing = Some(Typing { place, rated, input, _sub: sub });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{point, px, size, Bounds};

    use super::{fill, half_stars, rating_at, typed};

    #[test]
    fn stars_fill_by_halves() {
        let drawn = |rating: u8| (1..=5).map(|n| fill(n, half_stars(rating))).collect::<Vec<_>>();
        assert_eq!(drawn(100), [2, 2, 2, 2, 2]);
        assert_eq!(drawn(87), [2, 2, 2, 2, 1]);
        assert_eq!(drawn(50), [2, 2, 1, 0, 0]);
        assert_eq!(drawn(10), [1, 0, 0, 0, 0]);
    }

    #[test]
    fn the_bar_reaches_every_rating_from_end_to_end() {
        let bar = Bounds { origin: point(px(20.), px(0.)), size: size(px(200.), px(8.)) };
        assert_eq!([20., 21., 193.5, 220., 400.].map(|x| rating_at(bar, px(x))), [1, 1, 87, 100, 100].map(Some));
        assert_eq!(rating_at(Bounds::default(), px(5.)), None);
    }

    #[test]
    fn a_typed_rating_is_kept_in_range_and_nothing_clears() {
        assert_eq!((typed(" 87 "), typed("86,5"), typed("250")), (Some(Some(87)), Some(Some(87)), Some(Some(100))));
        assert_eq!((typed(""), typed("0"), typed("good")), (Some(None), Some(None), None));
    }
}
