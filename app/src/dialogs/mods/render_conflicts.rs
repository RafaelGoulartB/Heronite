use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_mods::conflicts::ModConflicts;

use super::{format, name_of, ConflictRow, ModsPanel};
use crate::pages::status_pill;
use crate::services::mods::GameMods;
use crate::theme;

pub(super) fn title_with_conflicts(title: impl IntoElement, badges: Vec<AnyElement>) -> Div {
    div().flex().items_center().min_w_0().gap(px(6.)).child(title).when(!badges.is_empty(), |row| {
        row.child(
            div()
                .id("inline-conflict-badges")
                .flex_none()
                .max_w(relative(0.72))
                .overflow_x_scroll()
                .child(div().flex().gap(px(5.)).children(badges)),
        )
    })
}

fn conflict_badge_labels<Id>(c: &ModConflicts<Id>, show_both: bool) -> impl Iterator<Item = (&'static str, String, Rgba)> {
    let warning = if c.fully_overridden {
        Some(tr!("Fully overridden").to_string())
    } else if !c.overridden_by.is_empty() {
        Some(tr!("Overridden by {n}", n = c.overridden_by.len()))
    } else {
        None
    };
    let wins = (!c.overrides.is_empty() && (show_both || warning.is_none()))
        .then(|| ("wins", tr!("Overrides {n}", n = c.overrides.len()), theme::accent()));
    let loses = warning.map(|text| ("loses", text, theme::warning()));
    wins.into_iter().chain(loses)
}

impl ModsPanel {
    pub(super) fn conflict_badges<Id>(
        &self,
        id: &str,
        row: &ConflictRow,
        c: &ModConflicts<Id>,
        show_both: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let expanded = self.expanded.contains(row);
        conflict_badge_labels(c, show_both)
            .map(|(direction, text, color)| {
                let row = row.clone();
                div()
                    .id(format!("mods-conf-{direction}-{id}"))
                    .flex_none()
                    .cursor_pointer()
                    .opacity(if expanded { 1. } else { 0.92 })
                    .hover(|s| s.opacity(1.))
                    .child(status_pill(text, color))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded.remove(&row) {
                            this.expanded.insert(row.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

pub(super) fn mod_conflict_list(g: &GameMods, c: &ModConflicts) -> Div {
    conflict_list(c, false, |id| Some(name_of(g, id).to_owned()))
}

pub(super) fn conflict_list<Id, Label: IntoElement>(c: &ModConflicts<Id>, layers: bool, label: impl Fn(&Id) -> Option<Label>) -> Div {
    let section = |title: String, color: Rgba, rows: &[(Id, usize)]| {
        div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(div().text_size(px(12.)).font_weight(theme::W_500).text_color(color).child(title))
            .children(rows.iter().filter_map(|(id, n)| {
                let label = label(id)?;
                Some(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .text_size(px(12.5))
                        .child(div().min_w_0().truncate().text_color(theme::text_primary()).child(label))
                        .child(div().flex_none().text_color(theme::text_dim()).child(format::files(*n as u64))),
                )
            }))
    };
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .mx(px(36.))
        .mb(px(8.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(12.))
        .bg(theme::white_a(0.04))
        .border_1()
        .border_color(theme::white_a(0.07));
    if !c.pak_files.is_empty() {
        let files = c.pak_files.iter().map(String::as_str).collect::<Vec<_>>().join(", ");
        col = col.child(div().text_size(px(12.5)).text_color(theme::text_muted()).child(tr!("Shared assets in {files}", files)));
    }
    if !c.overrides.is_empty() {
        let n = c.overrides.len();
        let title = if layers { tr!("Overrides {n}", n = n) } else { trn!(n, "Wins files from {n} mod", "Wins files from {n} mods") };
        col = col.child(section(title, theme::accent(), &c.overrides));
    }
    if !c.overridden_by.is_empty() {
        let n = c.overridden_by.len();
        let title = if layers { tr!("Overridden by {n}", n = n) } else { trn!(n, "Loses files to {n} mod", "Loses files to {n} mods") };
        col = col.child(section(title, theme::warning(), &c.overridden_by));
    }
    col
}
