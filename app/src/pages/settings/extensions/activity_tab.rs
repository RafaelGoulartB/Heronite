use std::time::SystemTime;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::manifest::{Contributes, GameFieldTarget, WidgetTarget};
use heronite_ext::supervisor::ExtStatus;
use heronite_i18n::{tr, trn};

use super::panel::ExtensionSettingsPanel;
use crate::icons::Icon;
use crate::pages::{status_pill, tag_pill};
use crate::services::extensions::InstalledExtSummary;
use crate::theme;
use crate::ui::controls::{action_button, caption, card, icon_button, row, toggle, toggle_row, ButtonKind};
use crate::ui::fields::meta_text;
use crate::ui::hui::{contribution_slot, widget_slots, Contribution};
use crate::ui::icon;

struct UiContribItem {
    slots: Vec<(&'static str, String)>,
    kind_label: &'static str,
    title: String,
    detail: Option<String>,
}

fn collect_contributions(ext_id: &str, c: &Contributes) -> Vec<UiContribItem> {
    let one = |kind: Contribution, local: &str| vec![contribution_slot(kind, ext_id, local)];
    let mut out = Vec::new();
    for cmd in &c.commands {
        out.push(UiContribItem {
            slots: one(Contribution::Command, &cmd.id),
            kind_label: tr!("Command palette"),
            title: cmd.label.clone(),
            detail: Some(cmd.id.clone()),
        });
        if let Some(action) = cmd.replaced() {
            if let (Some((id, _)), Some(title)) = (action.workflow(), crate::collection::desktop_actions::label(action)) {
                out.push(UiContribItem {
                    slots: one(Contribution::Workflow, id),
                    kind_label: tr!("Replaces a library action"),
                    title: title.to_owned(),
                    detail: Some(format!("{id} · {}", cmd.label)),
                });
            }
        }
    }
    for act in &c.header_actions {
        out.push(UiContribItem {
            slots: one(Contribution::HeaderAction, &act.id),
            kind_label: tr!("Header action"),
            title: act.label.clone(),
            detail: Some(act.command.clone()),
        });
    }
    for act in &c.sidebar {
        out.push(UiContribItem {
            slots: one(Contribution::Sidebar, &act.id),
            kind_label: tr!("Sidebar action"),
            title: act.label.clone(),
            detail: Some(act.command.clone()),
        });
    }
    for act in &c.library_add_menu {
        out.push(UiContribItem {
            slots: one(Contribution::AddMenu, &act.id),
            kind_label: tr!("Add-game menu"),
            title: act.label.clone(),
            detail: Some(act.command.clone()),
        });
    }
    for item in &c.game_menu {
        out.push(UiContribItem {
            slots: one(Contribution::GameMenu, &item.id),
            kind_label: tr!("Game menu"),
            title: item.label.clone(),
            detail: item.command.clone(),
        });
    }
    for w in &c.widgets {
        if let Some(panel) = w.replaced() {
            for &target in &w.targets {
                let view = if target == WidgetTarget::Focus { tr!("Focus") } else { tr!("Grid") };
                out.push(UiContribItem {
                    slots: one(Contribution::Widget(target), &w.id),
                    kind_label: tr!("Replaces a game panel"),
                    title: w.label.clone().unwrap_or_else(|| w.id.clone()),
                    detail: Some(format!("{view} · {}", crate::ui::hidden_parts::label(panel))),
                });
            }
            continue;
        }
        // Each desktop bar is independently switchable. The user can keep
        // the game's widget without giving up room across desktop pages.
        let mut others = Vec::new();
        for &target in &w.targets {
            let label = match target {
                WidgetTarget::Toolbar => tr!("Desktop toolbar"),
                WidgetTarget::Footer => tr!("Desktop footer"),
                _ => {
                    others.push(target);
                    continue;
                }
            };
            out.push(UiContribItem {
                slots: one(Contribution::Widget(target), &w.id),
                kind_label: label,
                title: w.label.clone().unwrap_or_else(|| w.id.clone()),
                detail: None,
            });
        }
        if others.is_empty() {
            continue;
        }
        let anchor = w.default_anchor.as_deref().unwrap_or("default");
        let targets: Vec<&str> = others.iter().copied().map(WidgetTarget::text).collect();
        out.push(UiContribItem {
            slots: widget_slots(ext_id, &w.id, &others),
            kind_label: tr!("Widget"),
            title: w.label.clone().unwrap_or_else(|| w.id.clone()),
            detail: Some(format!("{} \u{b7} {anchor}", targets.join(", "))),
        });
    }
    for p in &c.nav_pages {
        out.push(UiContribItem {
            slots: one(Contribution::NavPage, &p.id),
            kind_label: tr!("Navigation page"),
            title: p.label.clone(),
            detail: Some(p.surface.clone()),
        });
    }
    for t in &c.nav_tabs {
        let title = match (&t.label, t.route()) {
            (Some(label), _) => label.clone(),
            (None, Some(route)) => crate::pages::Page::of_route(route).title().to_owned(),
            (None, None) => t.id.clone(),
        };
        out.push(UiContribItem {
            slots: one(Contribution::NavTab, &t.id),
            kind_label: tr!("Header tab"),
            title,
            detail: Some(match &t.when {
                Some(when) => format!("{} \u{b7} when {when}", t.route),
                None => t.route.clone(),
            }),
        });
    }
    for k in &c.keybindings {
        let title = c.commands.iter().find(|cmd| cmd.id == k.command).map_or_else(|| k.command.clone(), |cmd| cmd.label.clone());
        let key = heronite_ext::keybinding::label(&k.key);
        out.push(UiContribItem {
            slots: one(Contribution::KeyBinding, &k.key),
            kind_label: tr!("Keyboard shortcut"),
            title,
            detail: Some(match &k.when {
                Some(when) => format!("{key} \u{b7} {} \u{b7} when {when}", k.command),
                None => format!("{key} \u{b7} {}", k.command),
            }),
        });
    }
    for s in &c.search {
        out.push(UiContribItem {
            slots: one(Contribution::Search, &s.id),
            kind_label: tr!("Command palette search"),
            title: s.label.clone(),
            detail: Some(match &s.when {
                Some(when) => format!("{} \u{b7} when {when}", s.keyword),
                None => s.keyword.clone(),
            }),
        });
    }
    let with_when = |detail: String, when: &Option<String>| match when {
        Some(when) => format!("{detail} \u{b7} when {when}"),
        None => detail,
    };
    for col in &c.collections {
        out.push(UiContribItem {
            slots: one(Contribution::Collection, &col.id),
            kind_label: tr!("Collection in the library's filters"),
            title: col.label.clone(),
            detail: Some(with_when(format!("list {}", col.from), &col.when)),
        });
    }
    for f in &c.filters {
        out.push(UiContribItem {
            slots: one(Contribution::Filter, &f.id),
            kind_label: tr!("Filter of the library"),
            title: f.label.clone(),
            detail: Some(with_when(f.from.clone(), &f.when)),
        });
    }
    for o in &c.sorts {
        out.push(UiContribItem {
            slots: one(Contribution::Sort, &o.id),
            kind_label: tr!("Sort order of the library"),
            title: o.label.clone(),
            detail: Some(with_when(o.from.clone(), &o.when)),
        });
    }
    for s in &c.console_shelves {
        out.push(UiContribItem {
            slots: one(Contribution::ConsoleShelf, &s.id),
            kind_label: tr!("Console shelf"),
            title: s.label.clone(),
            detail: Some(s.id.clone()),
        });
    }
    for b in &c.card_badges {
        out.push(UiContribItem {
            slots: one(Contribution::CardBadge, &b.from),
            kind_label: tr!("Card badge"),
            title: b.text.clone().unwrap_or_else(|| b.from.clone()),
            detail: Some(b.from.clone()),
        });
    }
    for field in &c.game_fields {
        let command = field.command.as_ref().and_then(|id| c.commands.iter().find(|cmd| cmd.id == *id));
        out.push(UiContribItem {
            slots: one(Contribution::GameField, &field.id),
            kind_label: match field.target {
                GameFieldTarget::QuickFacts => tr!("Quick facts"),
                GameFieldTarget::Details => tr!("Details"),
            },
            title: field.label.clone(),
            detail: Some(command.map_or_else(|| field.from.clone(), |cmd| format!("{} \u{b7} {}", field.from, cmd.label.trim()))),
        });
    }
    // On: the part is hidden; off, the user shows it again.
    for h in &c.hide {
        let Some(part) = h.part() else { continue };
        out.push(UiContribItem {
            slots: one(Contribution::Hide, &h.target),
            kind_label: tr!("Hides this part of Heronite"),
            title: crate::ui::hidden_parts::label(part).to_owned(),
            detail: Some(match &h.when {
                Some(when) => format!("{} \u{b7} when {when}", h.target),
                None => h.target.clone(),
            }),
        });
    }
    // On: the extension's page is shown in the page's place; off, Heronite's
    // own page is back and the extension's is an ordinary page.
    for p in &c.nav_pages {
        let Some(route) = p.replaced() else { continue };
        out.push(UiContribItem {
            slots: one(Contribution::Replace, route.id()),
            kind_label: tr!("Takes the place of this page of Heronite"),
            title: crate::pages::Page::of_route(route).title().to_owned(),
            detail: Some(format!("{} \u{b7} {}", route.id(), p.label)),
        });
    }
    out
}

fn format_timestamp(at: SystemTime) -> String {
    heronite_data::text::DateLocale::current().date_time_seconds(at.into())
}

fn format_unix_secs(secs: u64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(secs as i64, 0)
        .map(|dt| heronite_data::text::DateLocale::current().date_time_seconds(dt.with_timezone(&chrono::Local)))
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
    /// Only competing replacements need priority controls. A switch for a
    /// single provider behaves just like any other contribution.
    fn panel_priority(&self, i: usize, slots: &[(&str, String)], cx: &mut Context<Self>) -> Option<(String, Div)> {
        let [(slot @ ("focus.panels" | "drawer.panels"), id)] = slots else { return None };
        let providers = crate::ui::hui::cached_manifests();
        let (peers, index) = crate::ui::hui::slots::competing_panels(&providers, slot, id, self.ext_slots.get(*slot))?;
        let arrow = |name: &str, icon, to: Option<usize>, tip: &'static str, cx: &mut Context<Self>| {
            let (slot, peers) = ((*slot).to_owned(), peers.clone());
            icon_button(SharedString::from(format!("priority-{i}-{name}")), icon, 16., to.is_some())
                .role(Role::Button)
                .aria_label(tip)
                .when_some(to, |b, to| {
                    b.tooltip(crate::ui::tooltip(tip)).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let prefs = this.ext_slots.entry(slot.clone()).or_default();
                        crate::ui::hui::slots::move_panel(&mut prefs.order, &peers, index, to);
                        this.save_slot_preferences(cx);
                    }))
                })
        };
        let up = arrow("up", Icon::ArrowUpward, index.checked_sub(1), tr!("Move up"), cx);
        let down = arrow("down", Icon::ArrowDownward, (index + 1 < peers.len()).then_some(index + 1), tr!("Move down"), cx);
        let position = format!("{} / {}", index + 1, peers.len());
        Some((position, div().flex().flex_none().items_center().gap(px(4.)).child(up).child(down)))
    }

    pub(super) fn render_activity_tab(&self, ext: &InstalledExtSummary, cx: &mut Context<Self>) -> Div {
        let mut col = div().flex().flex_col().gap(px(14.));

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

        let contribs = ext.manifest.as_ref().map(|m| collect_contributions(&ext.id, &m.contributes)).unwrap_or_default();
        let ui_card = if contribs.is_empty() {
            card([meta_text(tr!("This extension adds no visible items to the interface.")).py(px(12.)).into_any_element()])
        } else {
            let rows: Vec<AnyElement> = contribs
                .into_iter()
                .enumerate()
                .map(|(i, item)| {
                    let visible = item.slots.iter().all(|(slot, id)| !self.is_slot_hidden(slot, id));
                    let desc = match item.detail {
                        Some(d) => format!("{} \u{b7} {d}", item.kind_label),
                        None => item.kind_label.to_owned(),
                    };
                    let slots: Vec<(String, String)> = item.slots.iter().map(|(s, id)| ((*s).to_owned(), id.clone())).collect();
                    if let Some((position, controls)) = self.panel_priority(i, &item.slots, cx) {
                        let switch = toggle(SharedString::from(format!("ext-slot-vis-{i}")), visible, false)
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_slots_visibility(&slots, cx)));
                        return row(item.title, Some(&format!("{desc} · {position}")), controls.child(switch)).into_any_element();
                    }
                    toggle_row(SharedString::from(format!("ext-slot-vis-{i}")), item.title, Some(&desc), visible)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_slots_visibility(&slots, cx);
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

            if !stats.errors.is_empty() {
                let scroll = crate::ui::scroll_of("ext-error-log", cx);
                let mut log_box = div()
                    .id("ext-error-log")
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .py(px(10.))
                    .pr(px(8.));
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
                let log_box =
                    crate::ui::with_scrollbar(div().child(log_box), "ext-error-log-scrollbar", &scroll, -8., 0.).into_any_element();
                col = col.child(div().flex().flex_col().child(caption(tr!("Recent errors"))).child(card([log_box])));
            }
        }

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

#[cfg(test)]
mod tests {
    use super::collect_contributions;
    use crate::ui::hui::{contribution_slot, Contribution};

    #[test]
    fn replacement_panels_have_one_switch_for_each_view() {
        let text = "api = 1\nid = \"info\"\nname = \"Info\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
            [[contributes.widgets]]\nid = \"book\"\nlabel = \"Game guide\"\nsurface = \"guide\"\n\
            targets = [\"focus\", \"drawer\"]\nreplaces = \"game.overview\"\n";
        let m = heronite_ext::manifest::parse(text).unwrap();
        let rows = collect_contributions(&m.id, &m.contributes);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.title == "Game guide" && row.kind_label == "Replaces a game panel"));
        assert_eq!(rows[0].slots, [("focus.panels", "ext:info.book".to_owned())]);
        assert_eq!(rows[1].slots, [("drawer.panels", "ext:info.book".to_owned())]);
        assert_eq!(rows[0].detail.as_deref(), Some("Focus · Overview"));
        assert_eq!(rows[1].detail.as_deref(), Some("Grid · Overview"));
    }

    #[test]
    fn desktop_bars_can_be_hidden_independently_of_each_other_and_the_game_widget() {
        let text = "api = 1\nid = \"tools\"\nname = \"Tools\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
                    [[contributes.widgets]]\nid = \"extra\"\nlabel = \"My tools\"\nsurface = \"tools\"\n\
                    targets = [\"focus\", \"toolbar\", \"footer\", \"drawer\"]\n";
        let m = heronite_ext::manifest::parse(text).unwrap();
        let rows = collect_contributions(&m.id, &m.contributes);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|row| row.title == "My tools"));
        assert_eq!(rows[0].slots, [("shell.toolbar", "ext:tools.extra".to_owned())]);
        assert_eq!(rows[1].slots, [("shell.footer", "ext:tools.extra".to_owned())]);
        assert_eq!(rows[2].slots.iter().map(|s| s.0).collect::<Vec<_>>(), ["focus.panels", "drawer.panels"]);
    }

    #[test]
    fn each_keyboard_shortcut_is_listed_with_its_command_and_key_and_a_switch_of_its_own() {
        let text = "api = 1\nid = \"keys\"\nname = \"Keys\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
                    [[contributes.commands]]\nid = \"export\"\nlabel = \"Export the list\"\n\
                    [[contributes.keybindings]]\ncommand = \"export\"\nkey = \"shift+ctrl+e\"\n\
                    [[contributes.keybindings]]\ncommand = \"export\"\nkey = \"alt+e\"\nwhen = \"data.ready\"\n";
        let m = heronite_ext::manifest::parse(text).unwrap();
        let items = collect_contributions(&m.id, &m.contributes);
        let keys: Vec<_> = items.iter().filter(|i| i.slots[0].0 == "keybindings").collect();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].title, "Export the list");
        assert_eq!(keys[0].detail.as_deref(), Some("Ctrl Shift E \u{b7} export"));
        assert_eq!(keys[0].slots, [contribution_slot(Contribution::KeyBinding, "keys", "ctrl+shift+e")]);
        assert_eq!(keys[1].detail.as_deref(), Some("Alt E \u{b7} export \u{b7} when data.ready"));
    }

    #[test]
    fn each_replaced_page_is_listed_with_heronites_title_and_a_switch_of_its_own() {
        let text = "api = 1\nid = \"capability-pages\"\nname = \"Pages\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
                    [[contributes.nav_pages]]\nid = \"stats\"\nlabel = \"Capability statistics\"\nsurface = \"stats\"\nreplaces = \"stats\"\n\
                    [[contributes.nav_pages]]\nid = \"notes\"\nlabel = \"Notes\"\nsurface = \"notes\"\n";
        let m = heronite_ext::manifest::parse(text).unwrap();
        let items = collect_contributions(&m.id, &m.contributes);
        let replaced: Vec<_> = items.iter().filter(|i| i.slots[0].0 == "nav.replace").collect();
        assert_eq!(replaced.len(), 1);
        assert_eq!((replaced[0].title.as_str(), replaced[0].kind_label), ("Statistics", "Takes the place of this page of Heronite"));
        assert_eq!(replaced[0].detail.as_deref(), Some("stats \u{b7} Capability statistics"));
        assert_eq!(replaced[0].slots, [contribution_slot(Contribution::Replace, "capability-pages", "stats")]);
        assert_eq!(items.iter().filter(|i| i.slots[0].0 == "nav.pages").count(), 2, "both pages keep their own switch");
    }

    #[test]
    fn each_search_is_listed_with_its_label_and_keyword_and_a_switch_of_its_own() {
        let text = "api = 1\nid = \"wiki\"\nname = \"Wiki\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
                    [[contributes.search]]\nid = \"pages\"\nlabel = \"Search the wiki\"\nkeyword = \"wiki\"\n\
                    [[contributes.search]]\nid = \"notes\"\nlabel = \"Notes\"\nkeyword = \"notes\"\nwhen = \"data.ready\"\n";
        let m = heronite_ext::manifest::parse(text).unwrap();
        let items = collect_contributions(&m.id, &m.contributes);
        let searches: Vec<_> = items.iter().filter(|i| i.slots[0].0 == "palette.search").collect();
        assert_eq!(searches.len(), 2);
        assert_eq!((searches[0].title.as_str(), searches[0].kind_label), ("Search the wiki", "Command palette search"));
        assert_eq!(searches[0].detail.as_deref(), Some("wiki"));
        assert_eq!(searches[0].slots, [contribution_slot(Contribution::Search, "wiki", "pages")]);
        assert_eq!(searches[1].detail.as_deref(), Some("notes \u{b7} when data.ready"));
    }

    #[test]
    fn each_library_contribution_is_listed_with_a_switch_of_its_own() {
        let text = "api = 1\nid = \"views\"\nname = \"Views\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
                    [[data]]\nkey = \"coop\"\nscope = \"game\"\ntype = \"bool\"\n\
                    [[data]]\nkey = \"hours\"\nscope = \"game\"\ntype = \"number\"\n\
                    [[contributes.commands]]\nid = \"inspect\"\nlabel = \"Inspect co-op\"\n\
                    [[contributes.collections]]\nid = \"plan\"\nlabel = \"Backlog plan\"\nfrom = \"plan\"\nwhen = \"data.ready\"\n\
                    [[contributes.filters]]\nid = \"coop\"\nlabel = \"Co-op\"\nfrom = \"coop\"\n\
                    [[contributes.sorts]]\nid = \"hours\"\nlabel = \"Hours to beat\"\nfrom = \"hours\"\n\
                    [[contributes.game_fields]]\nid = \"hours\"\nlabel = \"Estimate\"\ntarget = \"game.details\"\nfrom = \"hours\"\n\
                    [[contributes.game_fields]]\nid = \"coop\"\nlabel = \"Co-op\"\ntarget = \"game.quick_facts\"\nfrom = \"coop\"\ncommand = \"inspect\"\n";
        let m = heronite_ext::manifest::parse(text).unwrap();
        let items = collect_contributions(&m.id, &m.contributes);
        let of = |slot: &str| items.iter().find(|i| i.slots[0].0 == slot).unwrap();
        let plan = of("collection.collections");
        assert_eq!((plan.title.as_str(), plan.kind_label), ("Backlog plan", "Collection in the library's filters"));
        assert_eq!(plan.detail.as_deref(), Some("list plan \u{b7} when data.ready"));
        assert_eq!(plan.slots, [contribution_slot(Contribution::Collection, "views", "plan")]);
        let coop = of("collection.filters");
        assert_eq!((coop.title.as_str(), coop.detail.as_deref()), ("Co-op", Some("coop")));
        assert_eq!(coop.slots, [contribution_slot(Contribution::Filter, "views", "coop")]);
        let hours = of("collection.sorts");
        assert_eq!((hours.title.as_str(), hours.kind_label), ("Hours to beat", "Sort order of the library"));
        assert_eq!(hours.slots, [contribution_slot(Contribution::Sort, "views", "hours")]);
        let estimate = of("game.fields");
        assert_eq!((estimate.title.as_str(), estimate.kind_label, estimate.detail.as_deref()), ("Estimate", "Details", Some("hours")));
        assert_eq!(estimate.slots, [contribution_slot(Contribution::GameField, "views", "hours")]);
        let coop = items.iter().find(|i| i.slots[0] == contribution_slot(Contribution::GameField, "views", "coop")).unwrap();
        assert_eq!((coop.kind_label, coop.detail.as_deref()), ("Quick facts", Some("coop · Inspect co-op")));
        assert_eq!(of("palette.commands").slots, [contribution_slot(Contribution::Command, "views", "inspect")]);
    }
}
