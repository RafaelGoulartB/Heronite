//! Collection node renderers (`List`, `Table`, `GameGrid`, `ExternalGrid`,
//! `Chart`, `Diff`) for the desktop HUI declarative renderer.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::hui::{ChartKind, ChartSeries, DiffItem, ExternalGridItem, ListItem, TableColumn, TableRow, Tone};
use heronite_i18n::tr;
use serde_json::json;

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
        let clickable = action.is_some() && !st.busy;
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
        let clickable = r.action.is_some() && !st.busy;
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

pub(super) fn render_game_grid(id: &str, game_keys: &[String], on_select: Option<&str>, st: &RenderState<'_>) -> AnyElement {
    let cards = game_keys.iter().enumerate().map(|(i, key)| {
        let k = key.clone();
        let act = on_select.map(str::to_owned);
        let cb = st.cb.clone();
        let clickable = act.is_some() && !st.busy;
        div()
            .id(SharedString::from(format!("{id}-g-{i}")))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .py(px(8.))
            .w(px(180.))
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
            .child(icon(Icon::SportsEsports, px(16.), theme::accent()))
            .child(div().flex_1().min_w_0().truncate().text_size(px(12.5)).text_color(theme::text_primary()).child(key.clone()))
    });
    div().id(SharedString::from(id.to_owned())).flex().flex_wrap().gap(px(8.)).w_full().children(cards).into_any_element()
}

pub(super) fn render_external_grid(id: &str, items: &[ExternalGridItem], on_select: Option<&str>, st: &RenderState<'_>) -> AnyElement {
    let cards = items.iter().map(|it| {
        let iid = it.id.clone();
        let act = on_select.map(str::to_owned);
        let cb = st.cb.clone();
        let clickable = act.is_some() && !st.busy;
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
        ChartKind::Bar | ChartKind::Line => {
            for (si, s) in series.iter().enumerate() {
                let col: Hsla = if s.tone == Tone::Neutral { theme::chart_series(si).into() } else { tone_colors(s.tone).0 };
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
        ChartKind::Donut => {
            let points: Vec<&(String, f64)> = series.first().map(|s| s.points.iter().collect()).unwrap_or_default();
            let total: f64 = points.iter().map(|(_, v)| v.max(0.0)).sum::<f64>().max(1e-9);
            let mut bar = div().flex().w_full().h(px(12.)).rounded_full().overflow_hidden().bg(theme::chart_empty());
            let mut legend = div().flex().flex_wrap().gap(px(10.));
            for (i, (lbl, val)) in points.into_iter().enumerate() {
                let frac = (val.max(0.0) / total).clamp(0.0, 1.0) as f32;
                let col: Hsla = theme::chart_series(i).into();
                bar = bar.child(div().h_full().w(relative(frac)).bg(col));
                legend = legend.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(12.))
                        .text_color(theme::text_primary())
                        .child(div().size(px(8.)).rounded_full().bg(col))
                        .child(format!("{lbl} ({:.0}%)", frac * 100.0)),
                );
            }
            box_el = box_el.child(bar).child(legend);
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
