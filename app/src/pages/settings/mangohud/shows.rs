//! The "What it shows" tab: the HUD's rows by card, each with what it can add under it, and the
//! presets that set them all at once.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::mangohud::params::{self, Kind};
use heronite_launch::mangohud::Conf;

use super::catalog::{Preset, CARDS, FPS_METRICS, PRESETS};
use super::{edit, set_on, SettingsPage};
use crate::ui::controls::{caption, card, toggle_row, with_sub_rows};

/// The switches that change rows and are on (not `frametime`, which presets set apart).
fn details_on(conf: &Conf) -> Vec<&'static str> {
    params::ALL
        .iter()
        .filter(|p| p.kind == Kind::Switch && p.group.is_element() && p.key != "frametime" && conf.is_on(p.key))
        .map(|p| p.key)
        .collect()
}

fn same<'a>(a: &[&'a str], b: &[&'a str]) -> bool {
    a.len() == b.len() && a.iter().all(|k| b.contains(k))
}

/// The preset the settings are, if any.
pub(super) fn current_preset(conf: &Conf) -> Option<&'static str> {
    let shown = conf.shown();
    let details = details_on(conf);
    PRESETS
        .iter()
        .find(|p| {
            same(&shown, p.rows)
                && same(&details, p.details)
                && conf.is_on("horizontal") == p.horizontal
                && conf.is_on("frametime") == p.frametime
        })
        .map(|p| p.id)
}

pub(super) fn apply_preset(d: &mut SettingsPage, p: &'static Preset, cx: &mut Context<SettingsPage>) {
    edit(d, cx, |c| {
        c.set_rows(p.rows, p.details);
        if p.rows.contains(&"fps_metrics") {
            c.set("fps_metrics", FPS_METRICS);
        }
        c.set_on("frametime", p.frametime);
        c.set_on("horizontal", p.horizontal);
    });
}

fn switch_row(key: &'static str, label: &str, note: Option<&str>, on: bool, cx: &mut Context<SettingsPage>) -> Stateful<Div> {
    toggle_row(SharedString::from(format!("mh-{key}")), label.to_string(), note, on).on_click(cx.listener(move |d, _, _, cx| {
        let on = d.mangohud.conf.as_ref().is_some_and(|c| c.is_on(key));
        set_on(d, key, !on, cx);
    }))
}

pub(super) fn render(_d: &SettingsPage, conf: &Conf, cx: &mut Context<SettingsPage>) -> AnyElement {
    let mut col = div().flex().flex_col();
    for c in CARDS {
        let rows: Vec<AnyElement> = c
            .items
            .iter()
            .map(|item| {
                let on = conf.is_on(item.key);
                let parent =
                    switch_row(item.key, heronite_i18n::tr(item.label), item.note.map(heronite_i18n::tr), on, cx).into_any_element();
                let subs = if on {
                    item.subs
                        .iter()
                        .map(|(key, label)| {
                            switch_row(key, heronite_i18n::tr(label), None, conf.is_on(key), cx).py(px(8.)).into_any_element()
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                with_sub_rows(parent, subs)
            })
            .collect();
        col = col.child(caption(heronite_i18n::tr(c.title).to_string())).child(card(rows));
    }
    let empty = conf.shown().is_empty();
    col.when(empty, |d| {
        d.child(
            div()
                .mt(px(10.))
                .px(px(6.))
                .text_size(px(12.5))
                .text_color(crate::theme::warning())
                .child(tr!("Nothing is on: MangoHud draws an empty box. Turn something on, or pick a preset.")),
        )
    })
    .into_any_element()
}
