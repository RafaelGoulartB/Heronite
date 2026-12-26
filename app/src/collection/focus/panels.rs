use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{h3, panel, small_tabs, CoverFor, DetailsUi, RelatedUi};
use crate::collection::vm::{DetailRow, DetailValue, HltbVm, RelatedGroupVm};
use crate::icons::Icon;
use crate::theme;
use crate::ui::{chip, icon, round_button};
use heronite_i18n::tr;

/// Chip of Details: its padding (`ui::chip`) and the gap between two.
const CHIP_PAD_X: f32 = 6.72;
const CHIP_GAP: f32 = 5.12;
const DETAIL_LABEL_W: f32 = 134.4;
const DETAIL_GAP: f32 = 13.6;

fn details_geometry(column_w: f32) -> (Option<f32>, f32) {
    let chrome = if super::bare_panels() { 0. } else { 2. * 17. };
    let inner = (column_w - chrome).max(80.);
    if column_w < 310. {
        (None, inner)
    } else {
        let label_w = if column_w < 380. { (column_w * 0.34).clamp(90., DETAIL_LABEL_W) } else { DETAIL_LABEL_W };
        (Some(label_w), (inner - label_w - DETAIL_GAP).max(80.))
    }
}

fn compact_path(path: &str, value_w: f32) -> String {
    let max_chars = ((value_w / 7.2).floor() as usize).max(16);
    if path.chars().count() <= max_chars {
        return path.to_owned();
    }
    let sep = if path.contains('\\') && !path.contains('/') { '\\' } else { '/' };
    let parts: Vec<&str> = path.split(sep).filter(|p| !p.is_empty()).collect();
    if parts.len() <= 2 {
        return path.to_owned();
    }
    let mut tail = parts[parts.len() - 1].to_owned();
    for seg in parts[..parts.len() - 1].iter().rev() {
        let candidate = format!("{seg}{sep}{tail}");
        if candidate.chars().count() + 2 > max_chars {
            break;
        }
        tail = candidate;
    }
    format!("\u{2026}{sep}{tail}")
}

fn chips_on_one_line(widths: &[f32], room: f32, plus_w: impl Fn(usize) -> f32) -> usize {
    let chip_w = |w: f32| w + 2. * CHIP_PAD_X;
    let all: f32 = widths.iter().map(|w| chip_w(*w)).sum::<f32>() + CHIP_GAP * widths.len().saturating_sub(1) as f32;
    if all <= room {
        return widths.len();
    }
    let mut used = 0.;
    for (k, w) in widths.iter().enumerate() {
        let next = used + if k > 0 { CHIP_GAP } else { 0. } + chip_w(*w);
        if next + CHIP_GAP + chip_w(plus_w(widths.len() - k - 1)) > room {
            return k.max(1);
        }
        used = next;
    }
    widths.len()
}

/// The rows of Details.
pub(super) fn details_panel(
    rows: &[DetailRow],
    active: &[(&'static str, SharedString)],
    column_w: f32,
    ui: &DetailsUi,
    on_facet: Rc<dyn Fn(&'static str, SharedString, &mut Window, &mut App)>,
    on_open_folder: Rc<dyn Fn(SharedString, &mut Window, &mut App)>,
    on_expand: Rc<dyn Fn(SharedString, &mut Window, &mut App)>,
    on_dlc: Rc<dyn Fn(&mut Window, &mut App)>,
) -> Div {
    let (label_w, value_w) = details_geometry(column_w);
    let mut p = panel(true);
    for (ri, row) in rows.iter().enumerate() {
        let label = div()
            .when_some(label_w, |d, w| d.w(px(w)).flex_none())
            .when(label_w.is_none(), |d| d.text_size(px(11.5)))
            .flex()
            .items_center()
            .gap(px(6.4))
            .min_w_0()
            .line_height(px(18.2))
            .text_color(theme::ink_a(0.66))
            .when(matches!(row.value, DetailValue::Folder { .. }), |d| {
                d.child(icon(Icon::FolderOpen, px(15.2), theme::ink_a(0.66 * 0.72)))
            });
        let row_box = if label_w.is_some() {
            div().flex().items_start().gap(px(DETAIL_GAP)).min_w_0()
        } else {
            div().flex().flex_col().gap(px(3.)).min_w_0()
        };
        let with_cells = |label_text: Div, value: AnyElement| {
            row_box
                .py(px(6.08))
                .text_size(px(13.))
                .when(row.split && !matches!(row.value, DetailValue::Dlc(_)), |d| {
                    d.mt(px(6.4)).pt(px(11.2)).border_t_1().border_color(theme::ink_a(0.12))
                })
                .child(label.child(label_text))
                .child(div().flex_1().min_w_0().overflow_hidden().text_color(theme::ink_a(0.94)).child(value))
        };
        let value: AnyElement = match &row.value {
            DetailValue::Text(t) => div().min_w_0().overflow_hidden().line_height(px(18.2)).child(t.clone()).into_any_element(),
            DetailValue::Extension(field) => {
                p = p.child(
                    field.render(false, &ui.on_field, |label, value| with_cells(label, value.line_height(px(18.2)).into_any_element())),
                );
                continue;
            }
            DetailValue::Chips { values, facet } => {
                let measure = &ui.measure;
                let shown = if ui.open.contains(&row.label) {
                    values.len()
                } else {
                    let widths: Vec<f32> = values.iter().map(|v| measure(v)).collect();
                    chips_on_one_line(&widths, value_w, |n| measure(&format!("+{n}")))
                };
                let mut wrap = div().flex().flex_wrap().min_w_0().max_w_full().gap(px(CHIP_GAP));
                for (ci, v) in values[..shown].iter().enumerate() {
                    let is_active = facet.is_some_and(|f| active.iter().any(|(af, av)| *af == f && av == v));
                    let mut c = chip(v.clone()).max_w_full().overflow_hidden();
                    if is_active {
                        c = c.bg(theme::accent()).text_color(theme::on_accent());
                    }
                    match facet {
                        Some(f) => {
                            let f = *f;
                            let v2 = v.clone();
                            let cb = on_facet.clone();
                            wrap = wrap.child(
                                c.id(SharedString::from(format!("chip-{ri}-{ci}")))
                                    .cursor_pointer()
                                    .when(!is_active, |d| d.hover(|s| s.bg(theme::ink_a(0.2))))
                                    .on_click(move |_, w, cx| cb(f, v2.clone(), w, cx)),
                            );
                        }
                        None => wrap = wrap.child(c),
                    }
                }
                if shown < values.len() {
                    let (expand, label) = (on_expand.clone(), row.label.clone());
                    wrap = wrap.child(
                        chip(format!("+{}", values.len() - shown))
                            .id(SharedString::from(format!("chip-more-{ri}")))
                            .text_color(theme::ink_a(0.6))
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::ink_a(0.2)).text_color(theme::text_bright()))
                            .on_click(move |_, w, cx| expand(label.clone(), w, cx)),
                    );
                }
                wrap.into_any_element()
            }
            DetailValue::Custom { value, filter: Some(filter), .. } => {
                let is_active = active.iter().any(|(kind, v)| *kind == "custom" && v == filter);
                let (cb, filter) = (on_facet.clone(), filter.clone());
                let c = chip(value.clone()).when(is_active, |c| c.bg(theme::accent()).text_color(theme::on_accent()));
                div()
                    .flex()
                    .min_w_0()
                    .child(
                        c.id(SharedString::from(format!("chip-custom-{ri}")))
                            .min_w_0()
                            .max_w_full()
                            .overflow_hidden()
                            .cursor_pointer()
                            .when(!is_active, |d| d.hover(|s| s.bg(theme::ink_a(0.2))))
                            .on_click(move |_, w, cx| cb("custom", filter.clone(), w, cx)),
                    )
                    .into_any_element()
            }
            DetailValue::Custom { value, .. } => {
                div().min_w_0().overflow_hidden().line_height(px(18.2)).child(value.clone()).into_any_element()
            }
            DetailValue::Dlc(names) => {
                let line =
                    with_cells(div().min_w_0().truncate().child(row.label.clone()), dlc_names(names, value_w, ui).into_any_element());
                // The separator stays out of what lights up and opens the drawer.
                let open = on_dlc.clone();
                let reach = if super::bare_panels() { 0. } else { 8. };
                p = p.child(
                    div().when(row.split, |d| d.mt(px(6.4)).pt(px(5.1)).border_t_1().border_color(theme::ink_a(0.12))).child(
                        line.id("focus-dlc-row")
                            .mx(px(-reach))
                            .px(px(reach))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::ink_a(0.07)))
                            .on_click(move |_, w, cx| open(w, cx)),
                    ),
                );
                continue;
            }
            DetailValue::Folder { path, size } => div()
                .flex()
                .flex_col()
                .min_w_0()
                .overflow_hidden()
                .gap(px(2.4))
                .child({
                    let (open_dir, target, tip) = (on_open_folder.clone(), path.clone(), path.clone());
                    let shown = compact_path(path, value_w);
                    div()
                        .id(SharedString::from(format!("focus-folder-{ri}")))
                        .min_w_0()
                        .truncate()
                        .line_height(px(18.2))
                        .cursor_pointer()
                        .hover(|s| s.text_color(theme::accent()))
                        .tooltip(crate::ui::tooltip(tip))
                        .on_click(move |_, w, cx| open_dir(target.clone(), w, cx))
                        .child(shown)
                })
                .children(size.clone().map(|s| div().text_size(px(12.)).text_color(theme::ink_a(0.62)).child(s)))
                .into_any_element(),
        };
        p = p.child(with_cells(div().min_w_0().truncate().child(row.label.clone()), value));
    }
    p
}

/// The names that fit one line, "+N" for the others, and the arrow that says the row opens.
fn dlc_names(names: &[SharedString], room: f32, ui: &DetailsUi) -> Div {
    const ARROW: f32 = 16.;
    let measure = &ui.measure;
    let widths: Vec<f32> = names.iter().map(|n| measure(n)).collect();
    let shown = chips_on_one_line(&widths, room - ARROW - CHIP_GAP, |n| measure(&format!("+{n}")));
    let line = names[..shown]
        .iter()
        .fold(div().flex().flex_1().min_w_0().gap(px(CHIP_GAP)), |line, name| line.child(chip(name.clone()).min_w_0().truncate()));
    let more = (shown < names.len()).then(|| chip(format!("+{}", names.len() - shown)).flex_none().text_color(theme::ink_a(0.6)));
    div().flex().items_center().gap(px(CHIP_GAP)).min_w_0().child(line.children(more)).child(icon(
        Icon::ChevronRight,
        px(ARROW),
        theme::ink_a(0.45),
    ))
}

/// "12h 30m" for a HowLongToBeat time, "—" without one.
pub(in crate::collection) fn format_hours(v: Option<f32>) -> SharedString {
    let Some(v) = v.filter(|v| *v > 0.) else { return "—".into() };
    let total = (v * 60.).round() as i64;
    let (h, m) = (total / 60, total % 60);
    match (h, m) {
        (0, m) => heronite_i18n::tr!("{m}m", m).into(),
        (h, 0) => heronite_i18n::tr!("{h}h", h).into(),
        (h, m) => heronite_i18n::tr!("{h}h {m}m", h, m).into(),
    }
}

fn hltb_note(h: &HltbVm) -> Option<Div> {
    let note = hltb_note_text(h)?;
    Some(div().mt(px(12.)).text_size(px(12.)).text_color(theme::ink_a(0.52)).child(note))
}

/// The words of [`hltb_note`]: how the game was matched, when it is worth a look.
pub(in crate::collection) fn hltb_note_text(h: &HltbVm) -> Option<String> {
    Some(match (&h.name, h.close, h.manual) {
        (_, _, true) => tr!("Match picked by you").to_string(),
        (Some(name), true, _) => tr!("Matched by a similar name: {name}", name = name.as_ref()),
        (None, true, _) => tr!("Matched by a similar name").to_string(),
        _ => return None,
    })
}

/// The colours of the bar's parts: main story, main + extras, completionist.
pub(in crate::collection) const HLTB_COLOURS: [u32; 3] = [0x2aa9a0, 0x5b6ef5, 0x43b35c];

pub(in crate::collection) fn hltb_marker(h: &HltbVm) -> Option<f32> {
    let max = h.complete.unwrap_or(0.).max(h.extra.unwrap_or(0.)).max(h.main.unwrap_or(0.));
    (max > 0. && h.played_hours > 0.).then(|| (h.played_hours / max).min(1.))
}

/// The game was looked up and HowLongToBeat has no times for it.
pub(super) fn hltb_missing_panel() -> Div {
    panel(true).child(div().text_size(px(13.)).text_color(theme::ink_a(0.7)).child(tr!("HowLongToBeat has no times for this game.")))
}

pub(super) fn hltb_panel(h: &HltbVm) -> Div {
    let marker = hltb_marker(h);
    let seg = |c: u32| div().flex_1().min_w_0().h_full().rounded_full().bg(rgb(c));
    let bar = div()
        .relative()
        .flex()
        .gap(px(3.))
        .h(px(12.))
        .mt(px(5.6))
        .mb(px(16.))
        .child(seg(HLTB_COLOURS[0]))
        .child(seg(HLTB_COLOURS[1]))
        .child(seg(HLTB_COLOURS[2]))
        .children(marker.map(|m| {
            div().absolute().top(px(-3.)).left(relative(m)).ml(px(-7.)).w(px(14.)).h(px(18.)).rounded(px(6.)).bg(rgb(0x1a1c20)).shadow(
                vec![BoxShadow {
                    color: theme::shadow_a(0.45),
                    offset: point(px(0.), px(1.)),
                    blur_radius: px(4.),
                    spread_radius: px(0.),
                    inset: false,
                }],
            )
        }));
    let stat = |label: &'static str, v: Option<f32>| {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.4))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_center()
                    .truncate()
                    .text_size(px(12.))
                    .line_height(px(15.))
                    .text_color(theme::ink_a(0.52))
                    .child(label),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .py(px(6.72))
                    .px(px(5.6))
                    .rounded(px(theme::radius(8.)))
                    .bg(theme::focus_chip_fill())
                    .text_size(px(13.))
                    .line_height(px(15.6))
                    .font_weight(theme::W_500)
                    .text_color(theme::ink_a(0.94))
                    .child(format_hours(v)),
            )
    };
    panel(true)
        .child(bar)
        .child(
            div()
                .flex()
                .gap(px(8.8))
                .child(stat(tr!("Main Story"), h.main))
                .child(stat(tr!("Main + Extras"), h.extra))
                .child(stat(tr!("Completionist"), h.complete)),
        )
        .children(hltb_note(h))
}

/// Cover size of "Related games", in logical px.
pub(in crate::collection) const RELATED_COVER_W: f32 = 100.;
pub(in crate::collection) const RELATED_COVER_H: f32 = 150.;

const RELATED_GAP: f32 = 12.;
/// Covers an arrow of the title moves the row by.
const RELATED_STEP: f32 = 3. * (RELATED_COVER_W + RELATED_GAP);

pub(super) fn related_panel(
    groups: &[RelatedGroupVm],
    ui: RelatedUi,
    cover_for: &CoverFor,
    on_select: Rc<dyn Fn(SharedString, &mut Window, &mut App)>,
    on_change: Rc<dyn Fn(RelatedUi, &mut Window, &mut App)>,
) -> Div {
    let RelatedUi { tab, scroll } = ui;
    let tab = tab.min(groups.len().saturating_sub(1));
    let Some(g) = groups.get(tab) else { return panel(false) };
    let picker: AnyElement = if groups.len() > 1 {
        let labels: Vec<SharedString> = groups.iter().map(|g| g.title.clone()).collect();
        let pick = on_change.clone();
        let on_tab: Rc<dyn Fn(usize, &mut Window, &mut App)> =
            Rc::new(move |i, w, cx| pick(RelatedUi { tab: i, ..Default::default() }, w, cx));
        small_tabs("related-tab", &labels, tab, on_tab).into_any_element()
    } else {
        div().text_size(px(12.5)).text_color(theme::ink_a(0.52)).child(g.title.clone()).into_any_element()
    };
    let title = h3(tr!("Related games")).flex().flex_wrap().justify_between().items_center().gap_x(px(12.)).gap_y(px(8.)).min_w_0().child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_w_0()
            .max_w_full()
            .gap(px(8.))
            .font_family(theme::font_body())
            .font_weight(theme::W_REGULAR)
            .children(scroll_arrows(&scroll))
            .child(picker),
    );
    let mut row = div()
        .id(SharedString::from(format!("rel-row-{tab}")))
        .flex()
        .gap(px(RELATED_GAP))
        .pb(px(4.))
        .overflow_x_scroll()
        // Sideways swipes only; the wheel goes through `scroll_by` below.
        .restrict_scroll_to_axis()
        .track_scroll(&scroll)
        .on_scroll_wheel({
            let scroll = scroll.clone();
            move |ev, window, cx| {
                let d = ev.delta.pixel_delta(window.line_height());
                if d.y.abs() > d.x.abs() && scroll_by(&scroll, d.y) {
                    cx.stop_propagation();
                    window.refresh();
                }
            }
        });
    let covers: Vec<Option<ImageSource>> = g.games.iter().map(|game| cover_for(&game.cover_key)).collect();
    // "Whole cover": the row's covers of a family share a height.
    let shelf = super::super::whole_cover::on()
        .then(|| super::super::whole_cover::Shelf::of(covers.iter().map(Option::as_ref), RELATED_COVER_W, RELATED_COVER_H));
    for (game, src) in g.games.iter().zip(covers) {
        let key = game.key.clone();
        let cb = on_select.clone();
        let (box_w, box_h) = shelf.map_or((RELATED_COVER_W, RELATED_COVER_H), |s| s.cover_box(src.as_ref()));
        row = row.child(
            div()
                .id(SharedString::from(format!("rel-{tab}-{key}")))
                .flex_none()
                .w(px(RELATED_COVER_W))
                .flex()
                .flex_col()
                .cursor_pointer()
                .on_click(move |_, w, cx| cb(key.clone(), w, cx))
                .child(
                    div().flex().items_center().justify_center().w(px(RELATED_COVER_W)).h(px(RELATED_COVER_H)).child(
                        div()
                            .w(px(box_w))
                            .h(px(box_h))
                            .rounded(px(6.))
                            .overflow_hidden()
                            .bg(theme::ink_a(0.06))
                            .shadow(vec![BoxShadow {
                                color: theme::shadow_a(0.45),
                                offset: point(px(0.), px(8.)),
                                blur_radius: px(20.),
                                spread_radius: px(0.),
                                inset: false,
                            }])
                            .children(src.map(|src| img(src).size_full().rounded(px(6.)).object_fit(ObjectFit::Cover))),
                    ),
                )
                .child(div().mt(px(7.)).text_size(px(12.)).text_color(theme::ink_a(0.88)).truncate().child(game.title.clone()))
                .child(
                    div()
                        .mt(px(2.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .min_w_0()
                        .text_size(px(11.))
                        .text_color(theme::ink_a(0.52))
                        .children(game.status_color.map(|c| div().size(px(6.)).flex_none().rounded_full().bg(c)))
                        .child(div().min_w_0().truncate().child(game.line.clone())),
                ),
        );
    }
    panel(false).child(title).child(row)
}

fn scroll_by(scroll: &ScrollHandle, delta: Pixels) -> bool {
    let (offset, max) = (scroll.offset(), scroll.max_offset().x);
    let x = (offset.x + delta).clamp(-max, px(0.));
    if x == offset.x {
        return false;
    }
    scroll.set_offset(point(x, offset.y));
    true
}

fn scroll_arrows(scroll: &ScrollHandle) -> Option<Div> {
    let max = scroll.max_offset().x;
    if max <= px(0.) {
        return None;
    }
    let x = scroll.offset().x;
    let arrow = |id: &'static str, ic: Icon, delta: f32, live: bool| {
        let scroll = scroll.clone();
        round_button(id, ic, 26., 0.35).when(!live, |d| d.opacity(0.35)).on_click(move |_, window, _| {
            if scroll_by(&scroll, px(delta)) {
                window.refresh();
            }
        })
    };
    Some(div().flex().gap(px(4.)).child(arrow("related-prev", Icon::ChevronLeft, RELATED_STEP, x < px(0.))).child(arrow(
        "related-next",
        Icon::ChevronRight,
        -RELATED_STEP,
        x > -max,
    )))
}

#[cfg(test)]
mod tests {
    use super::{chips_on_one_line, CHIP_GAP, CHIP_PAD_X};

    #[test]
    fn chips_keep_to_one_line_with_a_plus() {
        let chip = |w: f32| w + 2. * CHIP_PAD_X;
        let widths = [40., 40., 40., 40.];
        let plus = |_: usize| 10.;
        let all = 4. * chip(40.) + 3. * CHIP_GAP;
        assert_eq!(chips_on_one_line(&widths, all, plus), 4);
        assert_eq!(chips_on_one_line(&widths, all - 1., plus), 3);
        assert_eq!(chips_on_one_line(&widths, 2. * chip(40.) + 2. * CHIP_GAP + chip(10.), plus), 2);
        assert_eq!(chips_on_one_line(&widths, 5., plus), 1);
        assert_eq!(chips_on_one_line(&[], 100., plus), 0);
    }
}
