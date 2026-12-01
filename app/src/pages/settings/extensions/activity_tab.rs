//! Host-owned `UI & Activity` tab of [`ExtensionSettingsPanel`]:
//! - Every UI contribution declared by the extension with a toggle to show/hide
//!   persisted in `UiState.ext_slots`;
//! - Circuit-breaker / load error banner with Re-enable button;
//! - Live `ActivityStats` (status, last run, per-host HTTP request counts,
//!   recent error log lines);
//! - Persisted `Undo History` with working "Undo last batch" button.

use std::time::SystemTime;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::manifest::{Contributes, WidgetTarget};
use heronite_ext::supervisor::ExtStatus;
use heronite_i18n::{tr, trn};

use super::panel::ExtensionSettingsPanel;
use crate::icons::Icon;
use crate::pages::{status_pill, tag_pill};
use crate::services::extensions::InstalledExtSummary;
use crate::theme;
use crate::ui::controls::{action_button, caption, card, row, toggle_row, ButtonKind};
use crate::ui::fields::meta_text;
use crate::ui::icon;

/// One toggleable UI contribution entry.
struct UiContribItem {
    slot: String,
    item_id: String,
    kind_label: &'static str,
    title: String,
    detail: Option<String>,
}

fn widget_target_name(t: WidgetTarget) -> &'static str {
    match t {
        WidgetTarget::Focus => "focus",
        WidgetTarget::Drawer => "drawer",
        WidgetTarget::Shell => "shell",
        WidgetTarget::Console => "console",
    }
}

fn collect_contributions(ext_id: &str, c: &Contributes) -> Vec<UiContribItem> {
    let mut out = Vec::new();
    for cmd in &c.commands {
        out.push(UiContribItem {
            slot: "ext.contributions".into(),
            item_id: format!("ext:{ext_id}.command.{}", cmd.id),
            kind_label: tr!("Command palette"),
            title: cmd.label.clone(),
            detail: Some(cmd.id.clone()),
        });
    }
    for act in &c.header_actions {
        out.push(UiContribItem {
            slot: "ext.contributions".into(),
            item_id: format!("ext:{ext_id}.header.{}", act.id),
            kind_label: tr!("Header action"),
            title: act.label.clone(),
            detail: Some(act.command.clone()),
        });
    }
    for act in &c.sidebar {
        out.push(UiContribItem {
            slot: "ext.contributions".into(),
            item_id: format!("ext:{ext_id}.sidebar.{}", act.id),
            kind_label: tr!("Sidebar action"),
            title: act.label.clone(),
            detail: Some(act.command.clone()),
        });
    }
    for act in &c.library_add_menu {
        out.push(UiContribItem {
            slot: "ext.contributions".into(),
            item_id: format!("ext:{ext_id}.add_menu.{}", act.id),
            kind_label: tr!("Add-game menu"),
            title: act.label.clone(),
            detail: Some(act.command.clone()),
        });
    }
    for item in &c.game_menu {
        out.push(UiContribItem {
            slot: "ext.contributions".into(),
            item_id: format!("ext:{ext_id}.game_menu.{}", item.id),
            kind_label: tr!("Game menu"),
            title: item.label.clone(),
            detail: item.command.clone(),
        });
    }
    for w in &c.widgets {
        let anchor = w.default_anchor.as_deref().unwrap_or("default");
        let target = w.targets.first().copied().map(widget_target_name).unwrap_or("focus");
        let targets: Vec<&str> = w.targets.iter().copied().map(widget_target_name).collect();
        out.push(UiContribItem {
            slot: format!("{target}.{anchor}"),
            item_id: format!("ext:{ext_id}.{}", w.id),
            kind_label: tr!("Widget"),
            title: w.label.clone().unwrap_or_else(|| w.id.clone()),
            detail: Some(format!("{} \u{b7} {anchor}", targets.join(", "))),
        });
    }
    for p in &c.nav_pages {
        out.push(UiContribItem {
            slot: "ext.contributions".into(),
            item_id: format!("ext:{ext_id}.nav_page.{}", p.id),
            kind_label: tr!("Navigation page"),
            title: p.label.clone(),
            detail: Some(p.surface.clone()),
        });
    }
    for s in &c.console_shelves {
        out.push(UiContribItem {
            slot: "ext.contributions".into(),
            item_id: format!("ext:{ext_id}.console_shelf.{}", s.id),
            kind_label: tr!("Console shelf"),
            title: s.label.clone(),
            detail: Some(s.id.clone()),
        });
    }
    for b in &c.card_badges {
        out.push(UiContribItem {
            slot: "ext.contributions".into(),
            item_id: format!("ext:{ext_id}.card_badge.{}", b.from),
            kind_label: tr!("Card badge"),
            title: b.text.clone().unwrap_or_else(|| b.from.clone()),
            detail: Some(b.from.clone()),
        });
    }
    out
}

fn format_timestamp(at: SystemTime) -> String {
    let dt: chrono::DateTime<chrono::Local> = at.into();
    dt.format("%Y-%m-%d %H:%M:%S").to_string()
}

fn format_unix_secs(secs: u64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(secs as i64, 0)
        .map(|dt| dt.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| secs.to_string())
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

impl ExtensionSettingsPanel {
    pub(super) fn render_activity_tab(&self, ext: &InstalledExtSummary, cx: &mut Context<Self>) -> Div {
        let mut col = div().flex().flex_col().gap(px(14.));

        // 1. Circuit-breaker or load error banner.
        if let Some(reason) = ext.stopped() {
            let banner = div()
                .flex()
                .items_start()
                .gap(px(10.))
                .p(px(14.))
                .rounded(px(theme::r_card()))
                .bg(Hsla { a: 0.1, ..theme::danger().into() })
                .border_1()
                .border_color(Hsla { a: 0.35, ..theme::danger().into() })
                .child(div().pt(px(2.)).child(icon(Icon::Warning, px(18.), theme::danger_text())))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(theme::W_500)
                                .text_color(theme::danger_text())
                                .child(tr!("Stopped automatically after repeated errors")),
                        )
                        .child(div().text_size(px(12.)).text_color(theme::text_primary()).child(reason.to_owned())),
                )
                .child(action_button(
                    "ext-reenable",
                    ButtonKind::Primary,
                    if self.reenable_busy { tr!("Re-enabling\u{2026}") } else { tr!("Re-enable") },
                    !self.reenable_busy,
                    cx.listener(|this, _, window, cx| this.reenable_ext(window, cx)),
                ));
            col = col.child(banner);
        } else if let Some(err) = &ext.error {
            col = col.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .p(px(14.))
                    .rounded(px(theme::r_card()))
                    .bg(Hsla { a: 0.1, ..theme::danger().into() })
                    .border_1()
                    .border_color(Hsla { a: 0.35, ..theme::danger().into() })
                    .child(div().pt(px(2.)).child(icon(Icon::Warning, px(18.), theme::danger_text())))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(theme::W_500)
                                    .text_color(theme::danger_text())
                                    .child(tr!("Could not be loaded")),
                            )
                            .child(div().text_size(px(12.)).text_color(theme::text_primary()).child(err.clone())),
                    ),
            );
        }

        // 2. UI contributions & slot visibility toggles.
        let contribs = ext.manifest.as_ref().map(|m| collect_contributions(&ext.id, &m.contributes)).unwrap_or_default();
        let ui_card = if contribs.is_empty() {
            card([meta_text(tr!("This extension adds no visible items to the interface.")).py(px(12.)).into_any_element()])
        } else {
            let rows: Vec<AnyElement> = contribs
                .into_iter()
                .enumerate()
                .map(|(i, item)| {
                    let visible = !self.is_slot_hidden(&item.slot, &item.item_id);
                    let desc = match item.detail {
                        Some(d) => format!("{} \u{b7} {d}", item.kind_label),
                        None => item.kind_label.to_owned(),
                    };
                    let slot = item.slot.clone();
                    let item_id = item.item_id.clone();
                    toggle_row(SharedString::from(format!("ext-slot-vis-{i}")), item.title, Some(&desc), visible)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_slot_visibility(slot.clone(), item_id.clone(), cx);
                        }))
                        .into_any_element()
                })
                .collect();
            card(rows)
        };
        col = col.child(div().flex().flex_col().child(caption(tr!("UI contributions"))).child(ui_card));

        // 3. Live ActivityStats (status, last run, per-host HTTP requests, recent errors).
        let mut stats_rows: Vec<AnyElement> = Vec::new();
        let status_el = match &ext.status {
            ExtStatus::Idle => tag_pill(tr!("Idle")),
            ExtStatus::Starting => status_pill(tr!("Starting"), theme::accent()),
            ExtStatus::Running => status_pill(tr!("Running"), theme::success()),
            ExtStatus::Backoff { .. } => status_pill(tr!("Retrying"), theme::warning()),
            ExtStatus::Stopped { .. } => status_pill(tr!("Stopped after errors"), theme::danger()),
        };
        stats_rows.push(row(tr!("Process status"), None, status_el).into_any_element());

        if let Some(stats) = &ext.stats {
            let last_run = stats.last_run.map(format_timestamp).unwrap_or_else(|| tr!("Never").into());
            stats_rows.push(
                row(tr!("Last run"), None, div().text_size(px(13.)).text_color(theme::text_muted()).child(last_run)).into_any_element(),
            );
            let counts =
                tr!("{inv} invocations · {ev} events · {sp} starts", inv = stats.invocations, ev = stats.events, sp = stats.spawns);
            stats_rows.push(
                row(tr!("Session activity"), None, div().text_size(px(13.)).text_color(theme::text_muted()).child(counts))
                    .into_any_element(),
            );
            if let Some(rss) = stats.rss_bytes {
                stats_rows.push(
                    row(tr!("Memory usage"), None, div().text_size(px(13.)).text_color(theme::text_muted()).child(format_bytes(rss)))
                        .into_any_element(),
                );
            }
        } else {
            stats_rows.push(meta_text(tr!("This extension has not run in this session yet.")).py(px(10.)).into_any_element());
        }
        col = col.child(div().flex().flex_col().child(caption(tr!("Activity"))).child(card(stats_rows)));

        // Per-host HTTP request counts.
        if let Some(stats) = &ext.stats {
            if !stats.requests_by_host.is_empty() {
                let host_rows: Vec<AnyElement> = stats
                    .requests_by_host
                    .iter()
                    .map(|(host, count)| {
                        row(host.clone(), None, tag_pill(trn!(*count as usize, "{n} request", "{n} requests"))).into_any_element()
                    })
                    .collect();
                col = col.child(div().flex().flex_col().child(caption(tr!("Network requests by host"))).child(card(host_rows)));
            }

            // Recent error log lines.
            if !stats.errors.is_empty() {
                let mut log_box = div().id("ext-error-log").flex().flex_col().gap(px(4.)).max_h(px(200.)).overflow_y_scroll().py(px(10.));
                for entry in stats.errors.iter().rev() {
                    log_box = log_box.child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .font_family(theme::FONT_MONO)
                            .text_size(px(11.5))
                            .line_height(px(16.))
                            .child(div().flex_none().text_color(theme::text_dim()).child(format_timestamp(entry.at)))
                            .child(div().flex_1().min_w_0().text_color(theme::danger_text()).child(entry.message.clone())),
                    );
                }
                col = col.child(div().flex().flex_col().child(caption(tr!("Recent errors"))).child(card([log_box.into_any_element()])));
            }
        }

        // 4. Undo History + Undo last batch button.
        let undo_entries = self.service.read(cx).undo_entries(&ext.id);
        let mut undo_rows: Vec<AnyElement> = Vec::new();
        if undo_entries.is_empty() {
            undo_rows.push(meta_text(tr!("No library changes recorded by this extension.")).py(px(12.)).into_any_element());
        } else {
            undo_rows.push(
                row(
                    tr!("Revert last change batch"),
                    Some(tr!("Restores every game field modified by the most recent batch.")),
                    action_button(
                        "ext-undo-last",
                        ButtonKind::Glass,
                        if self.undo_busy { tr!("Undoing\u{2026}") } else { tr!("Undo last batch") },
                        !self.undo_busy,
                        cx.listener(|this, _, _, cx| this.undo_last_batch(cx)),
                    ),
                )
                .into_any_element(),
            );
            for entry in undo_entries.iter().rev() {
                let when = format_unix_secs(entry.created_at);
                let count = trn!(entry.changes.len(), "{n} change", "{n} changes");
                undo_rows.push(row(entry.label.clone(), Some(&when), tag_pill(count)).into_any_element());
            }
        }
        if let Some((is_err, msg)) = &self.undo_feedback {
            undo_rows.push(
                div()
                    .py(px(8.))
                    .text_size(px(12.5))
                    .text_color(if *is_err { theme::danger_text().into() } else { theme::readable(theme::success()) })
                    .child(msg.clone())
                    .into_any_element(),
            );
        }
        col = col.child(div().flex().flex_col().child(caption(tr!("Undo history"))).child(card(undo_rows)));

        col
    }
}
