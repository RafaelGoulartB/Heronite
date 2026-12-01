//! Collection node renderers (`List`, `Table`, `GameGrid`, `ExternalGrid`,
//! `Chart`, `Diff`) for the desktop HUI declarative renderer.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::hui::{ChartKind, ChartSeries, DiffItem, ExternalGridItem, ListItem, TableColumn, TableRow, Tone};
use heronite_i18n::tr;
use serde_json::json;

use super::pictures::{EXTERNAL_COVER_H, EXTERNAL_COVER_W, GAME_COVER_H, GAME_COVER_W};
use super::render::{render_badge, RenderState};
use super::{ext_icon, tone_colors};
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

pub(super) fn render_list(id: &str, items: &[ListItem], st: &RenderState<'_>) -> AnyElement {
    if items.is_empty() {
        return div().text_size(px(13.)).text_color(theme::text_dim()).child(tr!("Nothing to show.")).into_any_element();
    }
    let rows = items.iter().map(|it| {
        let (fg, _, _) = tone_colors(it.tone);
        let action = it.action.clone();
        let item_id = it.id.clone();
        let cb = st.cb.clone();
        let clickable = action.is_some();
        div()
            .id(SharedString::from(format!("{id}-item-{}", it.id)))
            .flex()
            .items_center()
            .gap(px(10.))
            .w_full()
            .px(px(12.))
            .py(px(9.))
            .rounded(px(theme::r_item()))
            .bg(theme::card_fill())
            .border_1()
            .border_color(theme::card_border())
            .when(clickable, |d| {
                let act = action.unwrap_or_default();
                d.cursor_pointer().hover(|s| s.bg(theme::menu_item_hover())).on_click(move |_, w, cx| {
                    if let Some(cb) = &cb {
                        (cb.send)(json!({ "action": act, "id": item_id }), w, cx);
                    }
                })
            })
            .children(it.icon.as_deref().map(|ic| icon(ext_icon(ic), px(18.), fg)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.5))
                            .font_weight(theme::W_500)
                            .text_color(theme::text_primary())
                            .child(it.title.clone()),
                    )
                    .children(
                        it.subtitle
                            .as_ref()
                            .map(|sub| div().truncate().text_size(px(12.)).text_color(theme::text_muted()).child(sub.clone())),
                    ),
            )
            .children(it.badge.as_ref().map(|b| render_badge(b, it.tone, None)))
    });
    div().id(SharedString::from(id.to_owned())).flex().flex_col().gap(px(6.)).w_full().children(rows).into_any_element()
}

pub(super) fn render_table(id: &str, columns: &[TableColumn], rows: &[TableRow], st: &RenderState<'_>) -> AnyElement {
    if columns.is_empty() {
        return div().into_any_element();
    }
    let header =
        div().flex().items_center().w_full().gap(px(8.)).px(px(10.)).py(px(6.)).border_b_1().border_color(theme::card_border()).children(
            columns.iter().map(|c| {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.5))
                    .font_weight(theme::W_BOLD)
                    .text_color(theme::text_muted())
                    .child(c.label.clone())
            }),
        );
    let body = rows.iter().map(|r| {
        let clickable = r.action.is_some();
        let act = r.action.clone().unwrap_or_default();
        let rid = r.id.clone();
        let cb = st.cb.clone();
        div()
            .id(SharedString::from(format!("{id}-row-{}", r.id)))
            .flex()
            .items_center()
            .w_full()
            .gap(px(8.))
            .px(px(10.))
            .py(px(7.))
            .border_b_1()
            .border_color(theme::row_separator())
            .when(clickable, |d| {
                d.cursor_pointer().hover(|s| s.bg(theme::menu_item_hover())).on_click(move |_, w, cx| {
                    if let Some(cb) = &cb {
                        (cb.send)(json!({ "action": act, "id": rid }), w, cx);
                    }
                })
            })
            .children((0..columns.len()).map(|ci| {
                let text = r.cells.get(ci).cloned().unwrap_or_default();
                div().flex_1().min_w_0().truncate().text_size(px(12.5)).text_color(theme::text_primary()).child(text)
            }))
    });
    div()
        .id(SharedString::from(id.to_owned()))
        .flex()
        .flex_col()
        .w_full()
        .rounded(px(theme::r_item()))
        .bg(theme::card_fill())
        .border_1()
        .border_color(theme::card_border())
        .child(header)
        .children(body)
        .into_any_element()
}

/// A cover in its box: the picture, or an empty tinted box while it loads.
fn cover_box(tex: Option<ImageSource>, w: f32, h: f32) -> Div {
    let d = div().flex_none().w(px(w)).h(px(h)).rounded(px(6.)).overflow_hidden().bg(theme::ink_a(0.06));
    match tex {
        Some(tex) => d.child(img(tex).size_full().object_fit(ObjectFit::Cover)),
        None => d.flex().items_center().justify_center().child(icon(Icon::Image, px(14.), theme::text_dim())),
    }
}

pub(super) fn render_game_grid(id: &str, game_keys: &[String], on_select: Option<&str>, st: &RenderState<'_>) -> AnyElement {
    let cards = game_keys.iter().enumerate().map(|(i, key)| {
        let k = key.clone();
        let act = on_select.map(str::to_owned);
        let cb = st.cb.clone();
        let clickable = act.is_some();
        let title = st.pictures.title(key).map_or_else(|| tr!("Game not in the library").to_string(), str::to_owned);
        let cover = st.pictures.picture(&format!("game-art:{key}"), GAME_COVER_W, GAME_COVER_H);
        div()
            .id(SharedString::from(format!("{id}-g-{i}")))
            .flex()
            .items_center()
            .gap(px(10.))
            .p(px(8.))
            .w(px(200.))
            .rounded(px(theme::r_item()))
            .bg(theme::card_fill())
            .border_1()
            .border_color(theme::card_border())
            .when(clickable, |d| {
                let act = act.unwrap_or_default();
                d.cursor_pointer().hover(|s| s.bg(theme::menu_item_hover())).on_click(move |_, w, cx| {
                    if let Some(cb) = &cb {
                        (cb.send)(json!({ "action": act, "gameKey": k }), w, cx);
                    }
                })
            })
            .child(cover_box(cover, GAME_COVER_W, GAME_COVER_H))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .line_height(px(16.))
                    .text_color(theme::text_primary())
                    .line_clamp(2)
                    .child(title),
            )
    });
    div().id(SharedString::from(id.to_owned())).flex().flex_wrap().gap(px(8.)).w_full().children(cards).into_any_element()
}

pub(super) fn render_external_grid(id: &str, items: &[ExternalGridItem], on_select: Option<&str>, st: &RenderState<'_>) -> AnyElement {
    let cards = items.iter().map(|it| {
        let iid = it.id.clone();
        let act = on_select.map(str::to_owned);
        let cb = st.cb.clone();
        let clickable = act.is_some();
        let picture = it.image.as_deref().map(|src| {
            let tex = st.pictures.picture(src, EXTERNAL_COVER_W, EXTERNAL_COVER_H);
            let frame = div().w_full().h(px(EXTERNAL_COVER_H)).rounded(px(6.)).overflow_hidden().bg(theme::ink_a(0.06));
            match tex {
                Some(tex) => frame.child(img(tex).size_full().object_fit(ObjectFit::Cover)),
                None => frame.flex().items_center().justify_center().child(icon(Icon::Image, px(22.), theme::text_dim())),
            }
        });
        div()
            .id(SharedString::from(format!("{id}-eg-{}", it.id)))
            .flex()
            .flex_col()
            .gap(px(4.))
            .p(px(10.))
            .w(px(190.))
            .rounded(px(theme::r_item()))
            .bg(theme::card_fill())
            .border_1()
            .border_color(theme::card_border())
            .when(clickable, |d| {
                let act = act.unwrap_or_default();
                d.cursor_pointer().hover(|s| s.bg(theme::menu_item_hover())).on_click(move |_, w, cx| {
                    if let Some(cb) = &cb {
                        (cb.send)(json!({ "action": act, "id": iid }), w, cx);
                    }
                })
            })
            .children(picture)
            .child(div().truncate().text_size(px(13.)).font_weight(theme::W_500).text_color(theme::text_primary()).child(it.title.clone()))
            .children(it.subtitle.as_ref().map(|s| div().truncate().text_size(px(11.5)).text_color(theme::text_muted()).child(s.clone())))
            .children(it.badge.as_ref().map(|b| render_badge(b, Tone::Accent, None)))
    });
    div().id(SharedString::from(id.to_owned())).flex().flex_wrap().gap(px(8.)).w_full().children(cards).into_any_element()
}

pub(super) fn render_chart(id: &str, kind: ChartKind, title: Option<&str>, series: &[ChartSeries]) -> AnyElement {
    let max_val = series.iter().flat_map(|s| s.points.iter().map(|(_, v)| v.abs())).fold(0.0_f64, f64::max).max(1e-9);
    let mut box_el = div()
        .id(SharedString::from(id.to_owned()))
        .flex()
        .flex_col()
        .gap(px(8.))
        .w_full()
        .p(px(12.))
        .rounded(px(theme::r_card()))
        .bg(theme::card_fill())
        .border_1()
        .border_color(theme::card_border())
        .children(title.map(|t| div().text_size(px(13.)).font_weight(theme::W_BOLD).text_color(theme::text_bright()).child(t.to_owned())));
    match kind {
        ChartKind::Bar => {
            for (si, s) in series.iter().enumerate() {
                let col = series_color(s, si);
                let mut rows = div().flex().flex_col().gap(px(5.)).w_full();
                if series.len() > 1 {
                    rows = rows.child(div().text_size(px(11.5)).font_weight(theme::W_500).text_color(col).child(s.label.clone()));
                }
                for (lbl, val) in &s.points {
                    let frac = (val.abs() / max_val).clamp(0.0, 1.0) as f32;
                    rows = rows.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .w_full()
                            .child(div().w(px(96.)).truncate().text_size(px(12.)).text_color(theme::text_muted()).child(lbl.clone()))
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(8.))
                                    .rounded_full()
                                    .bg(theme::chart_empty())
                                    .overflow_hidden()
                                    .child(div().h_full().w(relative(frac)).rounded_full().bg(col)),
                            )
                            .child(
                                div()
                                    .w(px(52.))
                                    .text_right()
                                    .text_size(px(12.))
                                    .text_color(theme::text_primary())
                                    .child(format!("{val:.1}")),
                            ),
                    );
                }
                box_el = box_el.child(rows);
            }
        }
        ChartKind::Line => {
            let lines: Vec<(Hsla, Vec<f64>)> =
                series.iter().enumerate().map(|(i, s)| (series_color(s, i), s.points.iter().map(|(_, v)| *v).collect())).collect();
            // The labels of the longest series sit under the first, middle and last point.
            let labels: Vec<&str> = series
                .iter()
                .max_by_key(|s| s.points.len())
                .map(|s| s.points.iter().map(|(l, _)| l.as_str()).collect())
                .unwrap_or_default();
            box_el = box_el.child(line_canvas(lines)).child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(px(11.))
                    .text_color(theme::text_muted())
                    .children(line_label_picks(labels.len()).into_iter().map(|i| div().child(labels[i].to_owned()))),
            );
            if series.len() > 1 {
                box_el = box_el.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(10.))
                        .children(series.iter().enumerate().map(|(i, s)| legend_item(series_color(s, i), s.label.clone()))),
                );
            }
        }
        ChartKind::Donut => {
            let points: Vec<&(String, f64)> = series.first().map(|s| s.points.iter().collect()).unwrap_or_default();
            let fractions = donut_fractions(&points.iter().map(|(_, v)| *v).collect::<Vec<_>>());
            let colors: Vec<Hsla> = (0..points.len()).map(|i| theme::chart_series(i).into()).collect();
            let total: f64 = points.iter().map(|(_, v)| v.max(0.0)).sum();
            let ring = div()
                .relative()
                .flex_none()
                .size(px(DONUT_SIZE))
                .child(donut_canvas(fractions.iter().copied().zip(colors.iter().copied()).collect()))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(15.))
                        .font_weight(theme::W_BOLD)
                        .text_color(theme::text_bright())
                        .child(format!("{total:.0}")),
                );
            let legend = div().flex().flex_col().gap(px(5.)).min_w_0().children(
                points.iter().enumerate().map(|(i, (lbl, _))| legend_item(colors[i], format!("{lbl} ({:.0}%)", fractions[i] * 100.0))),
            );
            box_el = box_el.child(div().flex().items_center().gap(px(16.)).child(ring).child(legend));
        }
    }
    box_el.into_any_element()
}

pub(super) fn render_diff(id: &str, items: &[DiffItem]) -> AnyElement {
    let (danger_fg, danger_bg, _) = tone_colors(Tone::Danger);
    let (ok_fg, ok_bg, _) = tone_colors(Tone::Success);
    let rows = items.iter().map(|it| {
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .p(px(10.))
            .rounded(px(theme::r_item()))
            .bg(theme::card_fill())
            .border_1()
            .border_color(theme::card_border())
            .child(div().text_size(px(12.)).font_weight(theme::W_BOLD).text_color(theme::text_muted()).child(it.label.clone()))
            .child(
                div()
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .bg(danger_bg)
                    .text_size(px(12.5))
                    .text_color(danger_fg)
                    .child(format!("- {}", it.before)),
            )
            .child(
                div()
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .bg(ok_bg)
                    .text_size(px(12.5))
                    .text_color(ok_fg)
                    .child(format!("+ {}", it.after)),
            )
    });
    div().id(SharedString::from(id.to_owned())).flex().flex_col().gap(px(6.)).w_full().children(rows).into_any_element()
}

fn series_color(s: &ChartSeries, index: usize) -> Hsla {
    if s.tone == Tone::Neutral {
        theme::chart_series(index).into()
    } else {
        tone_colors(s.tone).0
    }
}

fn legend_item(color: Hsla, text: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(5.))
        .text_size(px(12.))
        .text_color(theme::text_primary())
        .child(div().flex_none().size(px(8.)).rounded_full().bg(color))
        .child(text)
}

const DONUT_SIZE: f32 = 120.;
const DONUT_STROKE: f32 = 20.;
const LINE_HEIGHT: f32 = 130.;

/// Which of `n` x labels to show: the first, the middle and the last.
pub(super) fn line_label_picks(n: usize) -> Vec<usize> {
    match n {
        0 => Vec::new(),
        1 => vec![0],
        2 => vec![0, 1],
        _ => vec![0, (n - 1) / 2, n - 1],
    }
}

/// Each value's share of the total of the positive ones (0 when there is none).
pub(super) fn donut_fractions(values: &[f64]) -> Vec<f32> {
    let total: f64 = values.iter().map(|v| v.max(0.0)).sum();
    values.iter().map(|v| if total > 0.0 { (v.max(0.0) / total) as f32 } else { 0.0 }).collect()
}

/// Where the `i`th of `n` points of a line sits across `0..=1`, and how high
/// (`0..=1`, from the bottom) for `value` between `lo` and `hi`.
pub(super) fn line_point(i: usize, n: usize, value: f64, lo: f64, hi: f64) -> (f32, f32) {
    let x = if n <= 1 { 0.5 } else { i as f32 / (n - 1) as f32 };
    let y = if hi > lo { ((value - lo) / (hi - lo)).clamp(0.0, 1.0) as f32 } else { 0.5 };
    (x, y)
}

/// The lines of a line chart: one polyline per series over a baseline.
fn line_canvas(lines: Vec<(Hsla, Vec<f64>)>) -> Canvas<()> {
    let all = lines.iter().flat_map(|(_, v)| v.iter().copied());
    let lo = all.clone().fold(f64::INFINITY, f64::min).min(0.0);
    let hi = all.fold(f64::NEG_INFINITY, f64::max).max(lo + 1e-9);
    let base: Hsla = theme::chart_empty();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let pad = 4.;
            let at = |x: f32, y: f32| {
                point(bounds.origin.x + px(pad + x * (w - 2. * pad)), bounds.origin.y + px(pad + (1. - y) * (h - 2. * pad)))
            };
            let mut axis = PathBuilder::stroke(px(1.));
            let zero = ((0.0 - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
            axis.move_to(at(0., zero));
            axis.line_to(at(1., zero));
            if let Ok(path) = axis.build() {
                window.paint_path(path, base);
            }
            for (color, values) in &lines {
                let n = values.len();
                let mut line = PathBuilder::stroke(px(2.));
                for (i, v) in values.iter().enumerate() {
                    let (x, y) = line_point(i, n, *v, lo, hi);
                    if i == 0 {
                        line.move_to(at(x, y));
                    } else {
                        line.line_to(at(x, y));
                    }
                }
                if let Ok(path) = line.build() {
                    window.paint_path(path, *color);
                }
                for (i, v) in values.iter().enumerate() {
                    let (x, y) = line_point(i, n, *v, lo, hi);
                    let c = at(x, y);
                    let r = px(3.);
                    let mut dot = PathBuilder::fill();
                    dot.add_polygon(&[point(c.x - r, c.y), point(c.x, c.y - r), point(c.x + r, c.y), point(c.x, c.y + r)], true);
                    if let Ok(path) = dot.build() {
                        window.paint_path(path, *color);
                    }
                }
            }
        },
    )
    .w_full()
    .h(px(LINE_HEIGHT))
}

/// A ring of arcs, `parts` being each one's share of the turn and colour.
fn donut_canvas(parts: Vec<(f32, Hsla)>) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let c = bounds.center();
            let r = f32::from(bounds.size.width.min(bounds.size.height)) / 2. - DONUT_STROKE / 2.;
            let mut from = 0.0_f32;
            // A faint full ring first: shows through when nothing is positive.
            let empty: Hsla = theme::chart_empty();
            let mut all = vec![(1.0_f32, empty)];
            all.extend(parts.iter().copied());
            for (k, (frac, color)) in all.into_iter().enumerate() {
                let (start, end) = if k == 0 { (0.0, 1.0) } else { (from, from + frac) };
                if k > 0 {
                    from = end;
                }
                if end - start <= f32::EPSILON {
                    continue;
                }
                let steps = ((end - start) * 96.).ceil().max(2.) as usize;
                let mut b = PathBuilder::stroke(px(DONUT_STROKE));
                for i in 0..=steps {
                    let a = (start + (end - start) * i as f32 / steps as f32) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                    let p = point(c.x + px(r * a.cos()), c.y + px(r * a.sin()));
                    if i == 0 {
                        b.move_to(p);
                    } else {
                        b.line_to(p);
                    }
                }
                if let Ok(path) = b.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::{donut_fractions, line_label_picks, line_point};

    #[test]
    fn donut_shares_add_up_and_ignore_negatives() {
        let f = donut_fractions(&[1.0, 3.0, -5.0]);
        assert!((f[0] - 0.25).abs() < 1e-6 && (f[1] - 0.75).abs() < 1e-6 && f[2] == 0.0);
        assert_eq!(donut_fractions(&[0.0, 0.0]), [0.0, 0.0]);
        assert!(donut_fractions(&[]).is_empty());
    }

    #[test]
    fn line_points_spread_over_the_width_and_the_range() {
        assert_eq!(line_point(0, 3, 0.0, 0.0, 10.0), (0.0, 0.0));
        assert_eq!(line_point(1, 3, 5.0, 0.0, 10.0), (0.5, 0.5));
        assert_eq!(line_point(2, 3, 10.0, 0.0, 10.0), (1.0, 1.0));
        assert_eq!(line_point(0, 1, 4.0, 4.0, 4.0), (0.5, 0.5), "a single flat point sits in the middle");
    }

    #[test]
    fn labels_are_first_middle_last() {
        assert!(line_label_picks(0).is_empty());
        assert_eq!(line_label_picks(2), [0, 1]);
        assert_eq!(line_label_picks(7), [0, 3, 6]);
    }
}
