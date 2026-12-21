//! The Look tab: where the HUD sits, its direction, its text and background, and its colours.

use gpui_kit::component::slider::Slider;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::mangohud::{params, Conf};

use super::catalog::{position_label, COLOURS};
use super::{edit, set_on, SettingsPage};
use crate::theme;
use crate::ui::colour_picker::{ColourPicker, PickerEvent};
use crate::ui::controls::{button_sm, caption, card, row, tabs, toggle_row, ButtonKind};
use crate::ui::fields::meta_text;

/// The settings of this tab the search finds (`super::reveal`).
pub(super) const LABELS: &[&str] = &[
    "Position",
    "Move it right",
    "Move it down",
    "Direction",
    "Columns",
    "Stretch across the screen",
    "Compact",
    "Text size",
    "Background opacity",
    "Rounded corners",
    "Text outline",
    "Temperatures in Fahrenheit",
    "Colours",
];

/// A slider moved: its value goes into the settings (unless it is the one they hold).
pub(super) fn slider_moved(d: &mut SettingsPage, key: &'static str, v: f32, cx: &mut Context<SettingsPage>) {
    let Some(conf) = d.mangohud.conf.as_ref() else { return };
    if (super::slider_value(key, conf) - v).abs() < 0.001 {
        return;
    }
    let text = match key {
        "background_alpha" => format!("{}", v.round() / 100.),
        _ => format!("{}", v.round() as i64),
    };
    edit(d, cx, |c| c.set(key, &text));
}

fn slider_row(d: &SettingsPage, key: &str, label: &'static str, shown: String) -> AnyElement {
    let Some((_, state)) = d.mangohud.sliders.iter().find(|(k, _)| *k == key) else { return div().into_any_element() };
    let slider = Slider::new(state).bg(theme::accent()).text_color(theme::accent());
    let control = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(div().w(px(220.)).child(slider))
        .child(div().w(px(44.)).text_size(px(13.)).text_color(theme::text_muted()).child(shown));
    row(label, None, control).into_any_element()
}

fn number(conf: &Conf, key: &str) -> f32 {
    conf.value_or_default(key).and_then(|v| v.parse().ok()).unwrap_or(0.)
}

/// The eight places MangoHud can put the HUD, as a small screen of 3 × 3 cells.
fn position_picker(conf: &Conf, cx: &mut Context<SettingsPage>) -> Div {
    let current = conf.value_or_default("position").unwrap_or("top-left").to_string();
    let mut grid =
        div().flex().flex_col().gap(px(4.)).p(px(6.)).rounded(px(10.)).bg(theme::recess_a(0.25)).border_1().border_color(theme::ink_a(0.1));
    for line in
        [["top-left", "top-center", "top-right"], ["middle-left", "", "middle-right"], ["bottom-left", "bottom-center", "bottom-right"]]
    {
        let mut r = div().flex().gap(px(4.));
        for p in line {
            let cell = div().w(px(34.)).h(px(20.)).rounded(px(5.));
            if p.is_empty() {
                r = r.child(cell);
                continue;
            }
            let on = current == p;
            r = r.child(
                cell.id(SharedString::from(format!("mh-pos-{p}")))
                    .cursor_pointer()
                    .bg(if on { theme::accent().into() } else { theme::ink_a(0.1) })
                    .hover(|s| s.bg(theme::ink_a(0.22)))
                    .tooltip(crate::ui::tooltip(position_label(p)))
                    .on_click(cx.listener(move |d, _, _, cx| {
                        edit(d, cx, |c| if p == "top-left" { c.remove("position") } else { c.set("position", p) })
                    })),
            );
        }
        grid = grid.child(r);
    }
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(position_label(&current)))
        .child(grid)
}

fn switch(key: &'static str, label: &str, note: Option<&str>, conf: &Conf, cx: &mut Context<SettingsPage>) -> AnyElement {
    let on = conf.is_on(key);
    toggle_row(SharedString::from(format!("mh-{key}")), label.to_string(), note, on)
        .on_click(cx.listener(move |d, _, _, cx| set_on(d, key, !on, cx)))
        .into_any_element()
}

/// Opens the picker of the colour `key` (or closes it when it is open).
pub(super) fn open_picker(d: &mut SettingsPage, key: &str, window: &mut Window, cx: &mut Context<SettingsPage>) {
    let Some(&(key, _)) = COLOURS.iter().find(|(k, _)| *k == key) else { return };
    if d.mangohud.picker.as_ref().is_some_and(|(k, _)| *k == key) {
        d.mangohud.picker = None;
        return cx.notify();
    }
    let start = d.mangohud.conf.as_ref().and_then(|c| c.value_or_default(key)).and_then(params::colour).unwrap_or((255, 255, 255));
    let picker = cx.new(|cx| ColourPicker::new(start, window, cx));
    cx.subscribe_in(&picker, window, move |d: &mut SettingsPage, _, ev: &PickerEvent, _, cx| {
        let (PickerEvent::Change(c) | PickerEvent::Commit(c)) = *ev;
        edit(d, cx, |conf| conf.set(key, &params::colour_text(c)));
    })
    .detach();
    d.mangohud.picker = Some((key, picker));
    cx.notify();
}

fn colours_card(d: &SettingsPage, conf: &Conf, cx: &mut Context<SettingsPage>) -> Div {
    let mut grid = div().flex().flex_wrap().gap(px(8.)).py(px(12.));
    for &(key, label) in COLOURS {
        let (r, g, b) = conf.value_or_default(key).and_then(params::colour).unwrap_or((255, 255, 255));
        let open = d.mangohud.picker.as_ref().is_some_and(|(k, _)| *k == key);
        grid = grid.child(
            div()
                .id(SharedString::from(format!("mh-colour-{key}")))
                .flex()
                .items_center()
                .gap(px(8.))
                .pl(px(6.))
                .pr(px(12.))
                .py(px(5.))
                .rounded_full()
                .border_1()
                .border_color(if open { theme::accent().into() } else { theme::ink_a(0.1) })
                .bg(theme::ink_a(0.04))
                .cursor_pointer()
                .hover(|s| s.bg(theme::ink_a(0.09)))
                .child(div().size(px(20.)).rounded_full().border_1().border_color(theme::ink_a(0.25)).bg(theme::rgb_a(r, g, b, 1.)))
                .child(div().text_size(px(13.)).text_color(theme::text_primary()).child(heronite_i18n::tr(label).to_string()))
                .on_click(cx.listener(move |d, _, window, cx| open_picker(d, key, window, cx))),
        );
    }
    let picker = d.mangohud.picker.as_ref().map(|(_, p)| {
        let done = button_sm("mh-picker-done", ButtonKind::Glass, tr!("Done")).on_click(cx.listener(|d, _, _, cx| {
            d.mangohud.picker = None;
            cx.notify();
        }));
        div().flex().items_end().gap(px(12.)).pb(px(12.)).child(div().w(px(300.)).flex_none().child(p.clone())).child(done)
    });
    let customised = COLOURS.iter().any(|(k, _)| conf.get(k).is_some());
    let reset = button_sm("mh-colours-reset", ButtonKind::Ghost, tr!("Back to MangoHud's colours")).on_click(cx.listener(|d, _, _, cx| {
        d.mangohud.picker = None;
        edit(d, cx, |c| {
            for (k, _) in COLOURS {
                c.remove(k);
            }
        });
    }));
    crate::ui::controls::card_box().child(grid).children(picker).child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .pb(px(10.))
            .child(meta_text(tr!("Click a colour to change it.")))
            .when(customised, |d| d.child(reset)),
    )
}

pub(super) fn render(d: &SettingsPage, conf: &Conf, _window: &mut Window, cx: &mut Context<SettingsPage>) -> AnyElement {
    let horizontal = conf.is_on("horizontal");
    let entity = cx.entity().downgrade();
    let direction = tabs("mh-direction", &[(false, tr!("Vertical")), (true, tr!("Horizontal"))], horizontal, {
        let entity = entity.clone();
        move |h, _, cx| {
            entity.update(cx, |d, cx| set_on(d, "horizontal", h, cx)).ok();
        }
    });
    let columns = number(conf, "table_columns").clamp(1., 6.) as u32;
    let column_items: Vec<(u32, String)> = (1..=6).map(|n| (n, n.to_string())).collect();
    let columns_tabs = tabs("mh-columns", &column_items, columns, move |n, _, cx| {
        entity
            .update(cx, |d, cx| edit(d, cx, |c| if n == 3 { c.remove("table_columns") } else { c.set("table_columns", &n.to_string()) }))
            .ok();
    });
    let mut layout = vec![row(tr!("Direction"), Some(tr!("A column of rows, or a single line")), direction).into_any_element()];
    if horizontal {
        layout.push(switch(
            "horizontal_stretch",
            tr!("Stretch across the screen"),
            Some(tr!("The bar's background goes from edge to edge")),
            conf,
            cx,
        ));
    } else {
        layout.push(
            row(tr!("Columns"), Some(tr!("Cells in a row, its label included: more values go on the next line")), columns_tabs)
                .into_any_element(),
        );
    }
    layout.push(switch("hud_compact", tr!("Compact"), Some(tr!("Less space around the text")), conf, cx));

    let place = vec![
        row(tr!("Position"), None, position_picker(conf, cx)).into_any_element(),
        slider_row(d, "offset_x", tr!("Move it right"), format!("{} px", number(conf, "offset_x") as i64)),
        slider_row(d, "offset_y", tr!("Move it down"), format!("{} px", number(conf, "offset_y") as i64)),
    ];
    let text = vec![
        slider_row(d, "font_size", tr!("Text size"), format!("{}", number(conf, "font_size") as i64)),
        slider_row(
            d,
            "background_alpha",
            tr!("Background opacity"),
            format!("{}%", (number(conf, "background_alpha") * 100.).round() as i64),
        ),
        slider_row(d, "round_corners", tr!("Rounded corners"), format!("{} px", number(conf, "round_corners") as i64)),
        switch("text_outline", tr!("Text outline"), Some(tr!("A dark edge around the text, easier to read on bright scenes")), conf, cx),
        switch("temp_fahrenheit", tr!("Temperatures in Fahrenheit"), None, conf, cx),
    ];
    div()
        .flex()
        .flex_col()
        .child(caption(tr!("Where")))
        .child(card(place))
        .child(caption(tr!("Layout")))
        .child(card(layout))
        .child(caption(tr!("Text and background")))
        .child(card(text))
        .child(caption(tr!("Colours")))
        .child(colours_card(d, conf, cx))
        .into_any_element()
}
