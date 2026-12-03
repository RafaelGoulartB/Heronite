//! Face 1 (Installed tab) of [`ExtensionsManagerDialog`]:
//! header actions ("Install from file…", "Lists…"), empty state, and the list
//! of installed extensions with status pills, Enable/Disable toggle, Settings,
//! Update, and Remove (keep settings vs remove all data & secrets).

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::supervisor::ExtStatus;
use heronite_i18n::{tr, trn};

use super::{ExtensionsManagerDialog, ExtensionsModalTab, Face};
use crate::icons::Icon;
use crate::pages::settings::extensions::{origin_badge_text, risk_pill};
use crate::pages::{status_pill, tag_pill};
use crate::services::extensions::{InstalledExtSummary, OffExt, OffReason};
use crate::theme;
use crate::ui::controls::{action_button, button, button_sm, checkbox, icon_action_button, icon_button_sm, toggle, ButtonKind};
use crate::ui::fields::meta_text;
use crate::ui::icon;

impl ExtensionsManagerDialog {
    pub(super) fn render_installed(&self, height: f32, cx: &mut Context<Self>) -> Div {
        let (installed, updates, off, loading) = {
            let s = self.service.read(cx);
            let off = s.off_reason().map(|r| (r, s.off_list().to_vec()));
            (s.installed().to_vec(), s.updates().to_vec(), off, s.loading())
        };

        if let Some((reason, list)) = off {
            return self.render_off(reason, list, height, cx);
        }

        if loading && installed.is_empty() {
            return div()
                .h(px(height))
                .flex()
                .items_center()
                .justify_center()
                .child(meta_text(tr!("Loading installed extensions\u{2026}")));
        }

        if installed.is_empty() {
            return div()
                .h(px(height))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .px(px(40.))
                .child(div().size(px(52.)).rounded_full().bg(theme::ink_a(0.06)).flex().items_center().justify_center().child(icon(
                    Icon::Extension,
                    px(26.),
                    theme::text_muted(),
                )))
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(theme::W_500)
                        .text_color(theme::text_primary())
                        .child(tr!("No extensions installed yet")),
                )
                .child(div().max_w(px(440.)).text_center().child(meta_text(tr!(
                    "Extensions add new tools, integrations, widgets, and library automations while running in a strict sandbox."
                ))))
                .child(
                    div()
                        .mt(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(icon_action_button(
                            "ext-empty-browse",
                            ButtonKind::Primary,
                            Icon::TravelExplore,
                            tr!("Browse extensions"),
                            cx.listener(|this, _, _, cx| {
                                this.face = Face::Main(ExtensionsModalTab::Browse);
                                let need_fetch = {
                                    let s = this.service.read(cx);
                                    s.lists().read_at.is_none() && !s.lists().reading
                                };
                                if need_fetch {
                                    this.service.update(cx, |s, cx| s.fetch_lists(cx));
                                }
                                cx.notify();
                            }),
                        ))
                        .child(icon_action_button(
                            "ext-empty-file",
                            ButtonKind::Glass,
                            Icon::FolderOpen,
                            tr!("Install from file\u{2026}"),
                            cx.listener(|this, _, window, cx| this.pick_file(ExtensionsModalTab::Installed, window, cx)),
                        )),
                );
        }

        let mut list = div().id("ext-installed-list").h(px(height)).overflow_y_scroll().flex().flex_col().gap(px(10.)).pr(px(4.));

        if let Some(err) = &self.browse_error {
            list = list.child(
                div()
                    .p(px(10.))
                    .rounded(px(10.))
                    .bg(Hsla { a: 0.1, ..theme::danger().into() })
                    .text_size(px(12.5))
                    .text_color(theme::danger_text())
                    .child(err.clone()),
            );
        }

        for ext in &installed {
            let update = updates.iter().find(|u| u.id == ext.id);
            list = list.child(self.render_installed_row(ext, update, cx));
        }

        div().child(list)
    }

    /// Off for this run: why, and what is installed, each with its switch
    /// for the next start (nothing starts now).
    fn render_off(&self, reason: OffReason, list: Vec<OffExt>, height: f32, cx: &mut Context<Self>) -> Div {
        let head = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .py(px(18.))
            .px(px(40.))
            .child(icon(Icon::Extension, px(30.), theme::text_dim()))
            .child(div().text_size(px(15.)).text_color(theme::text_primary()).text_center().child(reason.text()))
            .when(!list.is_empty(), |d| {
                d.child(
                    div()
                        .max_w(px(460.))
                        .text_center()
                        .child(meta_text(tr!("They stay installed. What you turn on or off here applies from the next start."))),
                )
            });
        let error = self.browse_error.clone().map(|err| {
            div()
                .mb(px(8.))
                .p(px(10.))
                .rounded(px(10.))
                .bg(Hsla { a: 0.1, ..theme::danger().into() })
                .text_size(px(12.5))
                .text_color(theme::danger_text())
                .child(err)
        });
        if list.is_empty() {
            return div().h(px(height)).flex().flex_col().justify_center().child(head);
        }
        let mut rows = div().id("ext-off-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(8.)).pr(px(4.));
        for ext in list {
            let (id, on) = (ext.id.clone(), ext.enabled);
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .p(px(12.))
                    .rounded(px(14.))
                    .bg(theme::ink_a(0.03))
                    .border_1()
                    .border_color(theme::ink_a(0.08))
                    .child(icon(Icon::Extension, px(20.), if on { theme::accent() } else { theme::text_muted() }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(theme::W_500)
                                    .text_color(theme::text_primary())
                                    .truncate()
                                    .child(ext.name),
                            )
                            .when(!ext.version.is_empty(), |d| {
                                d.child(div().text_size(px(12.)).text_color(theme::text_dim()).child(format!("v{}", ext.version)))
                            }),
                    )
                    .child(toggle(SharedString::from(format!("ext-off-toggle-{}", ext.id)), on, false).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.toggle_enabled(id.clone(), !on, cx);
                        },
                    ))),
            );
        }
        div().h(px(height)).flex().flex_col().child(head).children(error).child(rows)
    }

    fn render_installed_row(
        &self,
        ext: &InstalledExtSummary,
        update: Option<&heronite_ext::lists::Available>,
        cx: &mut Context<Self>,
    ) -> Div {
        let version = ext
            .manifest
            .as_ref()
            .map(|m| m.version.to_string())
            .or_else(|| ext.record.as_ref().map(|r| r.version.clone()))
            .unwrap_or_default();
        let author =
            ext.manifest.as_ref().map(|m| m.author.clone()).or_else(|| ext.record.as_ref().map(|r| r.author.clone())).unwrap_or_default();
        let desc = ext.manifest.as_ref().and_then(|m| m.description.clone());
        let origin = ext.record.as_ref().map(|r| origin_badge_text(&r.origin)).unwrap_or_default();
        let enabled = ext.enabled();
        let asking_remove = self.remove_target.as_deref() == Some(ext.id.as_str());

        let status_badge = if ext.error.is_some() {
            status_pill(tr!("Could not be loaded"), theme::danger())
        } else if ext.stopped().is_some() {
            status_pill(tr!("Stopped after errors"), theme::danger())
        } else if !enabled {
            tag_pill(tr!("Disabled"))
        } else {
            match ext.status {
                ExtStatus::Running => status_pill(tr!("Running"), theme::success()),
                ExtStatus::Starting => status_pill(tr!("Starting"), theme::accent()),
                ExtStatus::Backoff { .. } => status_pill(tr!("Retrying"), theme::warning()),
                ExtStatus::Stopped { .. } => status_pill(tr!("Stopped after errors"), theme::danger()),
                ExtStatus::Idle => status_pill(tr!("Active"), theme::accent()),
            }
        };

        let id_toggle = ext.id.clone();
        let id_settings = ext.id.clone();
        let id_remove_ask = ext.id.clone();

        let update_btn = update.map(|u| {
            let list_key = u.list.clone();
            let ext_id = u.id.clone();
            let ver = u.entry.version.to_string();
            let busy = self.downloading.as_deref() == Some(u.id.as_str());
            icon_button_sm(
                SharedString::from(format!("ext-row-update-{}", ext.id)),
                ButtonKind::Primary,
                Icon::Update,
                if busy { tr!("Downloading\u{2026}").into() } else { tr!("Update to {version}", version = ver) },
                self.downloading.is_none(),
                cx.listener(move |this, _, _, cx| {
                    this.download_entry(list_key.clone(), ext_id.clone(), ExtensionsModalTab::Installed, cx);
                }),
            )
        });

        let main_row = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .flex_none()
                    .size(px(40.))
                    .rounded(px(11.))
                    .bg(if enabled { theme::accent_tint() } else { theme::ink_a(0.06) })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::Extension, px(20.), if enabled { theme::accent() } else { theme::text_muted() })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(theme::W_500)
                                    .text_color(theme::text_primary())
                                    .truncate()
                                    .child(ext.name().to_owned()),
                            )
                            .child(status_badge)
                            .children(risk_pill(ext.risk_level)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(theme::text_dim())
                            .child(format!("v{version}"))
                            .when(!author.is_empty(), |d| d.child("\u{b7}").child(author))
                            .when(!origin.is_empty(), |d| d.child("\u{b7}").child(origin)),
                    )
                    .when_some(desc, |d, text| d.child(div().text_size(px(12.5)).text_color(theme::text_muted()).truncate().child(text)))
                    .when_some(ext.stopped(), |d, reason| {
                        d.child(div().text_size(px(12.)).text_color(theme::danger_text()).child(reason.to_owned()))
                    })
                    .when_some(ext.error.as_ref(), |d, err| {
                        d.child(div().text_size(px(12.)).text_color(theme::danger_text()).child(err.clone()))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .children(update_btn)
                    .child(icon_button_sm(
                        SharedString::from(format!("ext-row-settings-{}", ext.id)),
                        ButtonKind::Glass,
                        Icon::Settings,
                        tr!("Settings"),
                        true,
                        cx.listener(move |this, _, window, cx| {
                            this.open_settings(id_settings.clone(), window, cx);
                        }),
                    ))
                    .child(button_sm(SharedString::from(format!("ext-row-rm-{}", ext.id)), ButtonKind::Ghost, tr!("Remove")).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if this.remove_target.as_deref() == Some(id_remove_ask.as_str()) {
                                this.remove_target = None;
                            } else {
                                this.remove_target = Some(id_remove_ask.clone());
                                this.remove_keep_settings = true;
                            }
                            cx.notify();
                        }),
                    ))
                    .child(toggle(SharedString::from(format!("ext-row-toggle-{}", ext.id)), enabled, ext.error.is_some()).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.toggle_enabled(id_toggle.clone(), !enabled, cx);
                        }),
                    )),
            );

        let remove_confirm = asking_remove.then(|| self.render_remove_confirm(&ext.id, cx));

        div()
            .flex()
            .flex_col()
            .p(px(14.))
            .rounded(px(14.))
            .bg(theme::ink_a(0.03))
            .border_1()
            .border_color(theme::ink_a(0.08))
            .child(main_row)
            .children(remove_confirm)
    }

    /// What removing `ext_id` asks first (keep its settings, or wipe
    /// everything), under its row here and under the store's detail.
    pub(super) fn render_remove_confirm(&self, ext_id: &str, cx: &mut Context<Self>) -> Div {
        let keep = self.remove_keep_settings;
        let rm_id = ext_id.to_owned();
        div()
            .mt(px(10.))
            .pt(px(10.))
            .border_t_1()
            .border_color(theme::row_separator())
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                checkbox(
                    SharedString::from(format!("ext-row-rm-keep-{}", ext_id)),
                    keep,
                    tr!("Keep settings and data for a later reinstall"),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.remove_keep_settings = !this.remove_keep_settings;
                    cx.notify();
                })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(div().flex_1().min_w_0().text_size(px(12.)).text_color(theme::text_dim()).child(if keep {
                        tr!("Settings and data stay on disk; uninstalling deletes the extension's scripts.")
                    } else {
                        tr!("All settings, saved secrets, login cookies, grants, and undo history will be permanently deleted.")
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap(px(8.))
                            .child(
                                button_sm(SharedString::from(format!("ext-row-rm-no-{}", ext_id)), ButtonKind::Glass, tr!("Cancel"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.remove_target = None;
                                        cx.notify();
                                    })),
                            )
                            .child(action_button(
                                SharedString::from(format!("ext-row-rm-yes-{}", ext_id)),
                                ButtonKind::Danger,
                                if self.remove_busy {
                                    tr!("Removing\u{2026}")
                                } else if keep {
                                    tr!("Remove (keep settings)")
                                } else {
                                    tr!("Remove all data & secrets")
                                },
                                !self.remove_busy,
                                cx.listener(move |this, _, _, cx| this.remove_ext(rm_id.clone(), keep, cx)),
                            )),
                    ),
            )
    }

    pub(super) fn render_installed_footer(&self, cx: &mut Context<Self>) -> Div {
        let (total, active, off) = {
            let s = self.service.read(cx);
            if s.disabled() {
                // Off for this run: installed, none running.
                (s.off_list().len(), 0, true)
            } else {
                let total = s.installed().len();
                let active = s.installed().iter().filter(|e| e.enabled() && e.error.is_none() && e.stopped().is_none()).count();
                (total, active, false)
            }
        };
        let summary = if total == 0 {
            tr!("No extensions installed").into()
        } else {
            format!("{} \u{b7} {}", trn!(total, "{n} extension", "{n} extensions"), trn!(active, "{n} active", "{n} active"))
        };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .child(div().flex_none().text_size(px(12.)).text_color(theme::text_dim()).child(summary))
            .child(div().flex_none().w(px(10.)))
            .child(super::stability_note())
            // Off for this run: nothing can be installed or added.
            .when(!off, |d| {
                d.child(icon_action_button(
                    "ext-inst-from-file",
                    ButtonKind::Ghost,
                    Icon::FolderOpen,
                    tr!("Install from file\u{2026}"),
                    cx.listener(|this, _, window, cx| this.pick_file(ExtensionsModalTab::Installed, window, cx)),
                ))
                .child(icon_action_button(
                    "ext-inst-lists",
                    ButtonKind::Ghost,
                    Icon::Link,
                    tr!("Lists\u{2026}"),
                    cx.listener(|this, _, _, cx| {
                        this.face = Face::Lists { return_to: ExtensionsModalTab::Installed };
                        cx.notify();
                    }),
                ))
            })
            .child(button("ext-inst-done", ButtonKind::Glass, tr!("Done")).on_click(cx.listener(|this, _, _, cx| this.close(cx))))
    }
}
