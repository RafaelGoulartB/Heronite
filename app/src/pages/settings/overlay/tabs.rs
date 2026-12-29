//! What the overlay's panel shows: its tabs, turned on and off and put in order beside a sketch of the panel.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::overlay_prefs::PanelTab;
use heronite_data::status::status_label;
use heronite_i18n::tr;
use heronite_platform::{supported, Feature};

use super::super::metadata::DragGhost;
use super::super::{column_w, SettingsPage};
use super::update;
use crate::icons::Icon;
use crate::overlay::panel::Tab;
use crate::theme;
use crate::ui::controls::{button_sm, card_box, icon_button, toggle, ButtonKind};
use crate::ui::fields::meta_text;
use crate::ui::flip::{flip, Places};
use crate::ui::{find, icon};

/// Width of the sketch, and the narrowest list that still goes beside it.
const SKETCH_W: f32 = 268.;
const LIST_MIN_W: f32 = 400.;
/// Height of the sketch: the tab with the most rows, so it does not jump from one to another.
const SKETCH_H: f32 = 408.;
/// Rows of the sketch are this tall.
const LINE_H: f32 = 34.;

/// The panel's sketch and the rows that slide.
pub struct State {
    /// The tab the sketch shows.
    shown: Tab,
    places: Places,
    epoch: u64,
}

impl Default for State {
    fn default() -> Self {
        Self { shown: Tab::Home, places: Places::default(), epoch: 0 }
    }
}

#[derive(Clone)]
struct TabDrag {
    tab: PanelTab,
    from: usize,
}

/// The tabs this system has, in the user's order, each with whether it shows.
fn tabs(d: &SettingsPage) -> Vec<(PanelTab, bool)> {
    d.overlay.prefs.tabs.iter().filter(|(t, _)| Tab::from(*t).available()).collect()
}

/// What a tab is for, in a line.
fn about(tab: Tab) -> &'static str {
    match tab {
        Tab::Home => tr!("Volume, music, capture, frame rate and quitting the game. Always first."),
        Tab::Shots => tr!("Take a screenshot and look at the game's latest ones"),
        Tab::Notes => tr!("Mark moments and write in the game's journal"),
        Tab::Audio => tr!("The volume of each app, the output and the microphone"),
        Tab::Controller => tr!("Battery and connection of each controller"),
        Tab::Achievements => tr!("Your progress, in games that have achievements"),
        Tab::FrameGen => tr!("Change MAKO's settings while you play. Shows only in games running with MAKO."),
    }
}

/// Puts `tab` in the `to`-th place of the tabs listed.
fn move_tab(d: &mut SettingsPage, tab: PanelTab, to: usize, cx: &mut Context<SettingsPage>) {
    let Some((other, _)) = tabs(d).get(to).copied() else { return };
    d.overlay.panel.epoch += 1;
    update(d, cx, |p| p.tabs.move_to(tab, other));
}

fn show_tab(d: &mut SettingsPage, tab: PanelTab, on: bool, cx: &mut Context<SettingsPage>) {
    d.overlay.panel.shown = if on { tab.into() } else { Tab::Home };
    update(d, cx, |p| p.tabs.show(tab, on));
}

/// A tab in the list: its icon, name and what it is for; `end` are its controls.
fn line(id: String, tab: Tab, on: bool, picked: bool, handle: Icon, end: Div, cx: &mut Context<SettingsPage>) -> Stateful<Div> {
    let tint: Hsla = if on { theme::accent().into() } else { theme::text_dim().into() };
    let mark = div()
        .flex_none()
        .size(px(32.))
        .rounded(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .bg(if on { theme::accent_tint() } else { theme::ink_a(0.05) })
        .child(icon(tab.icon(), px(17.), tint));
    let name = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(1.))
        .child(
            div()
                .text_size(px(14.))
                .text_color(if on { theme::text_primary().into() } else { Hsla::from(theme::text_muted()) })
                .truncate()
                .child(tab.label()),
        )
        .child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_muted()).child(about(tab)));
    div()
        .id(SharedString::from(id))
        .relative()
        .children(find::flash(&tab.label(), 8.))
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(8.))
        .py(px(8.))
        .rounded(px(theme::r_item()))
        .when(picked, |d| d.bg(theme::ink_a(0.06)))
        .when(!picked, |d| d.hover(|s| s.bg(theme::ink_a(0.04))))
        .cursor_pointer()
        .on_click(cx.listener(move |d, _, _, cx| {
            d.overlay.panel.shown = tab;
            cx.notify();
        }))
        .child(icon(handle, px(16.), theme::ink_a(0.3)))
        .child(mark)
        .child(name)
        .child(end.flex().flex_none().items_center().gap(px(2.)))
}

fn list(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> Div {
    let all = tabs(d);
    let shown = d.overlay.panel.shown;
    let home = line("overlay-tab-home".into(), Tab::Home, true, shown == Tab::Home, Icon::Lock, div(), cx);
    let mut col = div().flex().flex_col().gap(px(2.)).child(home);
    for (i, (tab, on)) in all.iter().copied().enumerate() {
        let id = tab.as_str();
        let arrow = |dir: &str, ic: Icon, to: Option<usize>, tip: &'static str, cx: &mut Context<SettingsPage>| {
            icon_button(SharedString::from(format!("overlay-tab-{id}-{dir}")), ic, 17., to.is_some()).when_some(to, |b, to| {
                b.tooltip(crate::ui::tooltip(tip)).on_click(cx.listener(move |d, _, _, cx| {
                    cx.stop_propagation();
                    move_tab(d, tab, to, cx);
                }))
            })
        };
        let up = arrow("up", Icon::ArrowUpward, i.checked_sub(1), tr!("Move up"), cx);
        let down = arrow("down", Icon::ArrowDownward, (i + 1 < all.len()).then_some(i + 1), tr!("Move down"), cx);
        let switch =
            toggle(SharedString::from(format!("overlay-tab-{id}-on")), on, false).ml(px(6.)).on_click(cx.listener(move |d, _, _, cx| {
                cx.stop_propagation();
                show_tab(d, tab, !on, cx);
            }));
        let row = line(
            format!("overlay-tab-{id}"),
            tab.into(),
            on,
            shown == tab.into(),
            Icon::DragIndicator,
            div().child(up).child(down).child(switch),
            cx,
        )
        .on_drag(TabDrag { tab, from: i }, |drag, _, _, cx| cx.new(|_| DragGhost(Tab::from(drag.tab).label().into())));
        let slot = div()
            .id(SharedString::from(format!("overlay-tab-{id}-slot")))
            .rounded(px(theme::r_item()))
            .border_1()
            .border_color(transparent_black())
            .drag_over::<TabDrag>(move |s, drag, _, _| if drag.from == i { s } else { s.border_color(theme::accent()) })
            .on_drop(cx.listener(move |d, drag: &TabDrag, _, cx| {
                if drag.from != i {
                    move_tab(d, drag.tab, i, cx);
                }
            }))
            .child(row);
        col = col.child(flip(format!("overlay-tab-{id}-slide"), d.overlay.panel.epoch, &d.overlay.panel.places, slot));
    }
    col
}

/// The end of a row of the sketch.
enum End {
    Level(f32),
    Switch(bool),
    Value(String),
    More,
}

fn sketch_line(ic: Icon, label: &str, end: End, focused: bool) -> Div {
    let ink: Hsla = if focused { theme::console_on_focus().into() } else { white().opacity(0.92) };
    let end = match end {
        End::Level(at) => div()
            .w(px(64.))
            .h(px(4.))
            .rounded_full()
            .bg(Hsla { a: 0.2, ..ink })
            .child(div().h_full().w(relative(at)).rounded_full().bg(if focused { ink } else { theme::accent().into() }))
            .into_any_element(),
        End::Switch(on) => div()
            .w(px(24.))
            .h(px(14.))
            .p(px(2.))
            .rounded_full()
            .flex()
            .when(on, |d| d.justify_end().bg(theme::accent()))
            .when(!on, |d| d.bg(Hsla { a: 0.25, ..ink }))
            .child(div().size(px(10.)).rounded_full().bg(white()))
            .into_any_element(),
        End::Value(text) => div().text_size(px(11.)).text_color(Hsla { a: 0.7, ..ink }).child(text).into_any_element(),
        End::More => icon(Icon::ChevronRight, px(13.), Hsla { a: 0.5, ..ink }).into_any_element(),
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(LINE_H))
        .px(px(10.))
        .rounded(px(9.))
        .when(focused, |d| d.bg(theme::console_focus()))
        .child(icon(ic, px(14.), ink))
        .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(ink).child(label.to_string()))
        .child(div().flex_none().child(end))
}

/// Made-up rows of `tab`, as the panel has them.
fn sketch_rows(tab: Tab) -> Vec<(Icon, &'static str, End)> {
    let value = |t: &str| End::Value(t.to_string());
    match tab {
        Tab::Home => {
            let mut rows = vec![
                (Icon::VolumeUp, tr!("System"), End::Level(0.65)),
                (Icon::SportsEsports, tr!("Game"), End::Level(0.9)),
                (Icon::PhotoCamera, tr!("Capture"), End::More),
            ];
            if supported(Feature::Wrappers) {
                rows.push((Icon::Tune, tr!("FPS limit"), value("60 FPS")));
            }
            rows.extend([
                (Icon::Flag, tr!("Status"), value(status_label("Playing"))),
                (Icon::Home, tr!("Back to Heronite"), End::More),
                (Icon::PowerSettingsNew, tr!("Quit game"), End::More),
            ]);
            rows
        }
        Tab::Shots => vec![(Icon::PhotoCamera, tr!("Take screenshot"), End::More)],
        Tab::Notes => vec![
            (Icon::Flag, tr!("Mark this moment"), End::More),
            (Icon::Edit, tr!("Write a note"), End::More),
            (Icon::Bookmark, tr!("Where I left off"), End::More),
        ],
        Tab::Audio => vec![
            (Icon::VolumeUp, tr!("System"), End::Level(0.65)),
            (Icon::SportsEsports, tr!("Game"), End::Level(0.9)),
            (Icon::MusicNote, "Spotify", End::Level(0.4)),
            (Icon::Headphones, tr!("Output"), value(tr!("Headphones"))),
            (Icon::Mic, tr!("Microphone on"), End::Switch(true)),
        ],
        Tab::Controller => vec![
            (Icon::BatteryFull, tr!("Battery"), value("80%")),
            (Icon::SportsEsports, tr!("Connection"), value(tr!("Bluetooth"))),
            (Icon::Bluetooth, tr!("Turn off controller"), End::More),
        ],
        Tab::Achievements => vec![(Icon::Trophy, tr!("Achievements"), End::Level(0.45))],
        Tab::FrameGen => vec![
            (Icon::PlayArrow, tr!("Frame generation"), End::Switch(true)),
            (Icon::Tune, tr!("Mode"), value(tr!("Fixed"))),
            (Icon::BarChart, tr!("Multiplier"), value("2×")),
            (Icon::Star, tr!("Quality"), value(tr!("Balanced"))),
            (Icon::GridView, tr!("Flow scale"), value("80%")),
            (Icon::Visibility, tr!("MAKO overlay"), End::Switch(false)),
        ],
    }
}

/// What goes under the rows: the latest captures, the achievements.
fn sketch_extra(tab: Tab) -> Option<Div> {
    let bar = |w: f32, a: f32| div().h(px(5.)).w(px(w)).rounded_full().bg(white().opacity(a));
    match tab {
        Tab::Shots => {
            let shot = |i: usize| {
                let k = 0.10 + 0.03 * (i % 3) as f32;
                div()
                    .h(px(58.))
                    .flex_basis(relative(0.46))
                    .flex_grow(1.)
                    .rounded(px(7.))
                    .bg(white().opacity(k))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::Image, px(16.), white().opacity(0.3)))
            };
            Some(div().px(px(10.)).pt(px(4.)).flex().flex_wrap().gap(px(6.)).children((0..4).map(shot)))
        }
        Tab::Achievements => Some(div().px(px(10.)).pt(px(4.)).flex().flex_col().gap(px(10.)).children((0..4).map(|i| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .flex_none()
                        .size(px(30.))
                        .rounded(px(8.))
                        .bg(white().opacity(0.1))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(Icon::Trophy, px(14.), white().opacity(if i < 2 { 0.7 } else { 0.3 }))),
                )
                .child(div().flex().flex_col().gap(px(6.)).child(bar(110. - 14. * i as f32, 0.45)).child(bar(130., 0.18)))
        }))),
        _ => None,
    }
}

/// The panel with the tabs chosen; a click on one shows what it has.
fn sketch(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> Div {
    let shown = d.overlay.panel.shown;
    let on = std::iter::once(Tab::Home).chain(tabs(d).into_iter().filter(|(_, on)| *on).map(|(t, _)| t.into()));
    let off = shown != Tab::Home && !tabs(d).iter().any(|(t, on)| *on && Tab::from(*t) == shown);
    let strip = div().flex().gap(px(2.)).p(px(3.)).rounded(px(11.)).bg(black().opacity(0.3)).children(on.map(|t| {
        let picked = t == shown;
        div()
            .id(SharedString::from(format!("overlay-sketch-{t:?}")))
            .flex_1()
            .h(px(28.))
            .rounded(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(picked, |d| d.bg(white().opacity(0.14)))
            .when(!picked, |d| d.hover(|s| s.bg(white().opacity(0.07))))
            .tooltip(crate::ui::tooltip(t.label()))
            .child(icon(t.icon(), px(15.), white().opacity(if picked { 0.95 } else { 0.55 })))
            .on_click(cx.listener(move |d, _, _, cx| {
                d.overlay.panel.shown = t;
                cx.notify();
            }))
    }));
    let title = div()
        .px(px(10.))
        .pt(px(4.))
        .pb(px(10.))
        .border_b_1()
        .border_color(white().opacity(0.08))
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_size(px(14.))
                .font_family(theme::font_heading())
                .font_weight(theme::W_BOLD)
                .text_color(white())
                .truncate()
                .child(shown.label()),
        )
        .child(div().h(px(5.)).w(px(56.)).rounded_full().bg(white().opacity(0.18)));
    let rows = sketch_rows(shown).into_iter().enumerate().map(|(i, (ic, label, end))| sketch_line(ic, label, end, i == 0));
    let panel = div()
        .size_full()
        .p(px(8.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .rounded(px(16.))
        .bg(theme::rgba_hsla(18, 22, 30, 0.94))
        .border_1()
        .border_color(white().opacity(0.1))
        .overflow_hidden()
        .child(strip)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .when(off, |d| d.opacity(0.45))
                .child(title)
                .child(div().flex().flex_col().gap(px(2.)).children(rows))
                .children(sketch_extra(shown)),
        );
    // The game behind it.
    div()
        .flex_none()
        .w(px(SKETCH_W))
        .h(px(SKETCH_H))
        .p(px(12.))
        .rounded(px(14.))
        .overflow_hidden()
        .bg(linear_gradient(
            160.,
            linear_color_stop(theme::rgba_hsla(0x2c, 0x4a, 0x6b, 1.), 0.),
            linear_color_stop(theme::rgba_hsla(0x1a, 0x16, 0x30, 1.), 1.),
        ))
        .child(panel)
}

/// The card of the tabs: the list, and the sketch beside it where there is room.
pub(super) fn content(d: &SettingsPage, window: &Window, cx: &mut Context<SettingsPage>) -> Div {
    let beside = column_w(window) >= SKETCH_W + LIST_MIN_W + 50.;
    let list = list(d, cx);
    let changed = d.overlay.prefs.tabs != Default::default();
    let reset = changed.then(|| {
        button_sm("overlay-tabs-reset", ButtonKind::Ghost, tr!("Reset")).flex_none().on_click(cx.listener(|d, _, _, cx| {
            d.overlay.panel.epoch += 1;
            update(d, cx, |p| p.tabs = Default::default());
        }))
    });
    let hint = meta_text(tr!("Drag a tab to put it in another place. A tab with nothing to show for a game stays out."));
    let list = list.child(
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .min_h(px(36.))
            .pl(px(8.))
            .pt(px(6.))
            .child(div().flex_1().min_w_0().child(hint))
            .children(reset),
    );
    // Dark over any theme, like the panel.
    let sketch = beside.then(|| theme::drawn_as(theme::Scheme::Dark, || sketch(d, cx).into_any_element()));
    card_box().py(px(12.)).px(px(12.)).child(div().flex().items_start().gap(px(16.)).child(list.flex_1().min_w_0()).children(sketch))
}

/// Console mode's rows: each tab's switch, and its place under it.
pub(super) fn console_rows(d: &SettingsPage) -> Vec<crate::console::list::Row> {
    use crate::console::list::Row;
    let all = tabs(d);
    let places: Vec<SharedString> = (1..=all.len()).map(|n| n.to_string().into()).collect();
    let mut rows = vec![Row::header(tr!("Tabs of the panel"))];
    for (i, (tab, on)) in all.into_iter().enumerate() {
        let id = tab.as_str();
        let show = Tab::from(tab);
        rows.push(Row::toggle(format!("tab-{id}"), show.label(), on).icon(show.icon()).desc(about(show)).always_folds());
        rows.push(Row::choice(format!("place-{id}"), tr!("Place"), places.clone(), i).child_of(format!("tab-{id}")));
    }
    rows
}

/// Applies a change of [`console_rows`]: the row that keeps the focus, or `None` when it is not one of them.
pub(super) fn console_apply(
    d: &mut SettingsPage,
    outcome: &crate::console::list::Outcome,
    cx: &mut Context<SettingsPage>,
) -> Option<SharedString> {
    use crate::console::list::{Outcome, Value};
    let Outcome::Changed(id, value) = outcome else { return None };
    match value {
        Value::Toggle(on) => show_tab(d, PanelTab::parse(id.strip_prefix("tab-")?)?, *on, cx),
        Value::Choice { index, .. } => move_tab(d, PanelTab::parse(id.strip_prefix("place-")?)?, *index, cx),
        _ => return None,
    }
    Some(id.clone())
}
