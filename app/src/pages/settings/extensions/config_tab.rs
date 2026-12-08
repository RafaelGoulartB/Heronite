//! Author-defined `Configuration` tab of [`ExtensionSettingsPanel`] (Settings
//! Schema v2). Supports sub-tabs (`pages`), titled `sections`, all 17
//! `FieldKind` variants, host-side validation, Save and Reset to defaults.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::manifest::FileAccess;
use heronite_ext::schema::{ButtonVariant, FieldKind, SettingField, SettingsSchema, WellKnownFolder};
use heronite_ext::ExtSnapshot;
use heronite_i18n::tr;
use serde_json::{json, Value};

use super::panel::{extract_https_host, format_origin_valid, ExtensionSettingsPanel};
use super::sources::resolve_choices;
use super::validate::{self, format_num, is_enabled, is_visible};
use crate::icons::Icon;
use crate::pages::{status_pill, tag_pill};
use crate::services::extensions::InstalledExtSummary;
use crate::theme;
use crate::ui::controls::{action_button, button_sm, caption, card, checkbox, icon_button, icon_button_sm, row, tabs, toggle, ButtonKind};
use crate::ui::fields::{field_label, input_box, input_box_with, meta_text, select_field};
use crate::ui::icon;

impl ExtensionSettingsPanel {
    pub(super) fn render_configuration_tab(&self, ext: &InstalledExtSummary, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.loading && self.loaded.is_none() {
            return div().py(px(16.)).child(meta_text(tr!("Loading extension settings\u{2026}")));
        }

        if ext.error.is_some() {
            return card([meta_text(tr!("Settings are unavailable while this extension cannot be loaded."))
                .py(px(12.))
                .into_any_element()]);
        }

        if !ext.enabled() {
            let enable_btn =
                button_sm("ext-cfg-enable", ButtonKind::Primary, tr!("Enable extension")).on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_enabled(true, window, cx);
                }));
            return card([row(
                tr!("Extension is disabled"),
                Some(tr!("Enable this extension to view and edit its configuration.")),
                enable_btn,
            )
            .into_any_element()]);
        }

        let Some(loaded) = &self.loaded else {
            let msg = self.load_error.clone().unwrap_or_else(|| tr!("Settings could not be loaded.").into());
            return card([div().py(px(12.)).text_size(px(13.)).text_color(theme::danger_text()).child(msg).into_any_element()]);
        };

        let schema = &loaded.schema;
        if schema.is_empty() {
            return card([meta_text(tr!("This extension has no configurable settings.")).py(px(12.)).into_any_element()]);
        }

        let snapshot = self.service.read(cx).snapshot();
        let mut col = div().flex().flex_col().gap(px(12.));

        // Sub-tabs when `settings.pages` is non-empty.
        if !schema.pages.is_empty() {
            let active_idx = self.config_page.as_deref().and_then(|id| schema.pages.iter().position(|p| p.id == id)).unwrap_or(0);
            let items: Vec<(usize, String)> = schema.pages.iter().enumerate().map(|(i, p)| (i, p.label.clone())).collect();
            let page_ids: Vec<String> = schema.pages.iter().map(|p| p.id.clone()).collect();
            let entity = cx.entity().downgrade();
            col = col.child(tabs("ext-cfg-pages", &items, active_idx, move |idx, _, cx| {
                let next_id = page_ids.get(idx).cloned();
                entity
                    .update(cx, |panel, cx| {
                        panel.config_page = next_id;
                        panel.open_select = None;
                        cx.notify();
                    })
                    .ok();
            }));
        }

        let active_page = self.config_page.as_deref().or_else(|| schema.pages.first().map(|p| p.id.as_str()));
        col = self.render_page_fields(col, schema, active_page, &snapshot, cx);

        // Pending button confirmation prompt (if any).
        if let Some((action, prompt)) = &self.pending_confirm_action {
            let action = action.clone();
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .p(px(12.))
                    .rounded(px(12.))
                    .bg(Hsla { a: 0.1, ..theme::warning().into() })
                    .border_1()
                    .border_color(Hsla { a: 0.35, ..theme::warning().into() })
                    .child(div().flex_1().min_w_0().text_size(px(13.)).text_color(theme::text_primary()).child(prompt.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap(px(8.))
                            .child(button_sm("ext-act-cancel", ButtonKind::Glass, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                                this.pending_confirm_action = None;
                                cx.notify();
                            })))
                            .child(button_sm("ext-act-confirm", ButtonKind::Primary, tr!("Continue")).on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.run_action(action.clone(), window, cx);
                                },
                            ))),
                    ),
            );
        }

        if let Some((is_err, msg)) = &self.action_feedback {
            col = col.child(
                div()
                    .px(px(4.))
                    .text_size(px(12.5))
                    .text_color(if *is_err { theme::danger_text().into() } else { theme::readable(theme::success()) })
                    .child(msg.clone()),
            );
        }

        // Save / Reset footer bar.
        let has_value_fields = schema.fields.iter().any(|f| f.kind.has_value());
        if has_value_fields {
            col = col.child(self.render_save_footer(cx));
        }

        col
    }

    fn render_page_fields(
        &self,
        mut col: Div,
        schema: &SettingsSchema,
        active_page: Option<&str>,
        snapshot: &ExtSnapshot,
        cx: &mut Context<Self>,
    ) -> Div {
        let on_page = |f: &SettingField| match active_page {
            Some(p) => schema.page_of(f) == Some(p),
            None => true,
        };

        // Unsectioned fields first.
        let unsectioned: Vec<&SettingField> = schema
            .fields
            .iter()
            .filter(|f| f.section.is_none() && on_page(f) && is_visible(f, &self.ext_id, &self.values, snapshot))
            .collect();
        if !unsectioned.is_empty() {
            let rows: Vec<AnyElement> = unsectioned
                .into_iter()
                .map(|f| self.render_field(f, !is_enabled(f, &self.ext_id, &self.values, snapshot), snapshot, cx).into_any_element())
                .collect();
            col = col.child(card(rows));
        }

        // Sectioned fields grouped under each section's caption & card.
        for section in &schema.sections {
            let sec_fields: Vec<&SettingField> = schema
                .fields
                .iter()
                .filter(|f| {
                    f.section.as_deref() == Some(section.id.as_str()) && on_page(f) && is_visible(f, &self.ext_id, &self.values, snapshot)
                })
                .collect();
            if sec_fields.is_empty() {
                continue;
            }
            let mut rows: Vec<AnyElement> = Vec::new();
            if let Some(help) = &section.help {
                rows.push(meta_text(help.clone()).py(px(8.)).into_any_element());
            }
            for f in sec_fields {
                let disabled = !is_enabled(f, &self.ext_id, &self.values, snapshot);
                rows.push(self.render_field(f, disabled, snapshot, cx).into_any_element());
            }
            col = col.child(div().flex().flex_col().child(caption(section.label.clone())).child(card(rows)));
        }

        col
    }

    fn render_save_footer(&self, cx: &mut Context<Self>) -> Div {
        let reset_controls: AnyElement = if self.confirm_reset {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().text_size(px(12.5)).text_color(theme::text_muted()).child(tr!("Reset all settings and clear secrets?")))
                .child(button_sm("ext-reset-cancel", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                    this.confirm_reset = false;
                    cx.notify();
                })))
                .child(action_button(
                    "ext-reset-yes",
                    ButtonKind::Danger,
                    tr!("Reset"),
                    !self.save_busy,
                    cx.listener(|this, _, window, cx| this.reset_defaults(window, cx)),
                ))
                .into_any_element()
        } else {
            action_button(
                "ext-reset-ask",
                ButtonKind::Ghost,
                tr!("Reset to defaults"),
                !self.save_busy,
                cx.listener(|this, _, _, cx| {
                    this.confirm_reset = true;
                    cx.notify();
                }),
            )
            .into_any_element()
        };

        let feedback = self.save_feedback.as_ref().map(|(is_err, msg)| {
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.5))
                .text_color(if *is_err { theme::danger_text().into() } else { theme::readable(theme::success()) })
                .child(msg.clone())
        });

        div().mt(px(4.)).flex().flex_wrap().items_center().justify_between().gap(px(10.)).child(reset_controls).children(feedback).child(
            action_button(
                "ext-settings-save",
                ButtonKind::Primary,
                if self.save_busy { tr!("Saving\u{2026}") } else { tr!("Save") },
                !self.save_busy,
                cx.listener(|this, _, window, cx| this.save(window, cx)),
            ),
        )
    }

    fn render_field(&self, field: &SettingField, disabled: bool, snapshot: &ExtSnapshot, cx: &mut Context<Self>) -> Div {
        let label = field.label.clone().unwrap_or_else(|| field.key.clone());
        // A saved choice the options no longer have shows as invalid at once.
        let err = self.errors.get(&field.key).cloned().or_else(|| validate::stale_option(field, self.values.get(&field.key)));

        let body = match &field.kind {
            FieldKind::Text => {
                let mut wrap = div().flex().flex_col().py(px(10.)).child(field_label(label));
                if let Some(input) = self.inputs.get(&field.key) {
                    wrap = wrap.child(input_box(input, disabled));
                }
                wrap.when_some(field.help.as_ref(), |d, h| d.child(meta_text(h.clone()).mt(px(5.))))
            }
            FieldKind::Secret => self.render_secret_field(field, label, disabled, cx),
            FieldKind::Number { min, max, .. } => {
                let lo = min.or(field.validate.min);
                let hi = max.or(field.validate.max);
                let range_hint = match (lo, hi) {
                    (Some(a), Some(b)) => Some(tr!("Range: {min} to {max}", min = format_num(a), max = format_num(b))),
                    (Some(a), None) => Some(tr!("Minimum: {min}", min = format_num(a))),
                    (None, Some(b)) => Some(tr!("Maximum: {max}", max = format_num(b))),
                    (None, None) => None,
                };
                let mut wrap = div().flex().flex_col().py(px(10.)).child(field_label(label));
                if let Some(input) = self.inputs.get(&field.key) {
                    wrap = wrap.child(div().max_w(px(220.)).child(input_box(input, disabled)));
                }
                wrap.when_some(range_hint, |d, r| d.child(meta_text(r).mt(px(4.))))
                    .when_some(field.help.as_ref(), |d, h| d.child(meta_text(h.clone()).mt(px(4.))))
            }
            FieldKind::Switch => {
                let on = self.values.get(&field.key).and_then(Value::as_bool).unwrap_or(false);
                let key = field.key.clone();
                row(
                    label,
                    field.help.as_deref(),
                    toggle(SharedString::from(format!("ext-sw-{}", field.key)), on, disabled).when(!disabled, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.values.insert(key.clone(), Value::Bool(!on));
                            this.errors.remove(&key);
                            this.save_feedback = None;
                            cx.notify();
                        }))
                    }),
                )
            }
            FieldKind::Select { options, options_from } => {
                let choices = resolve_choices(options, options_from.as_ref(), &self.catalog, &self.values);
                let current = self.values.get(&field.key).and_then(Value::as_str).unwrap_or("");
                let shown =
                    choices.iter().find(|(v, _)| v == current).map(|(_, l)| l.clone()).unwrap_or_else(|| tr!("Choose\u{2026}").into());
                let sel_key = format!("sel:{}", field.key);
                let open = self.open_select.as_deref() == Some(sel_key.as_str());
                let opts = choices.iter().map(|(v, l)| (SharedString::from(l.clone()), v == current)).collect();
                let values: Vec<String> = choices.into_iter().map(|(v, _)| v).collect();
                let fkey = field.key.clone();
                let toggle_k = sel_key.clone();
                div()
                    .flex()
                    .flex_col()
                    .py(px(10.))
                    .child(select_field(
                        &sel_key,
                        Some(&label),
                        shown,
                        disabled,
                        open,
                        opts,
                        cx,
                        move |this: &mut Self, _, cx| {
                            let is_open = this.open_select.as_deref() == Some(toggle_k.as_str());
                            this.open_select = (!is_open).then(|| toggle_k.clone());
                            cx.notify();
                        },
                        move |this: &mut Self, i, _, cx| {
                            this.open_select = None;
                            if let Some(v) = values.get(i) {
                                this.values.insert(fkey.clone(), Value::String(v.clone()));
                                this.errors.remove(&fkey);
                                this.save_feedback = None;
                            }
                            cx.notify();
                        },
                    ))
                    .when_some(field.help.as_ref(), |d, h| d.child(meta_text(h.clone()).mt(px(5.))))
            }
            FieldKind::Multiselect { options, options_from } => {
                let choices = resolve_choices(options, options_from.as_ref(), &self.catalog, &self.values);
                let selected: Vec<String> = self
                    .values
                    .get(&field.key)
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
                    .unwrap_or_default();
                let mut chips = div().flex().flex_wrap().gap(px(6.));
                if choices.is_empty() {
                    chips = chips.child(meta_text(tr!("No options available.")));
                }
                for (ci, (opt_val, opt_label)) in choices.into_iter().enumerate() {
                    let on = selected.iter().any(|s| s == &opt_val);
                    let (fkey, ov, sel_now) = (field.key.clone(), opt_val.clone(), selected.clone());
                    chips = chips.child(multi_chip(
                        SharedString::from(format!("ext-ms-{}-{ci}", field.key)),
                        opt_label,
                        on,
                        disabled,
                        cx.listener(move |this, _, _, cx| {
                            let mut next = sel_now.clone();
                            if let Some(p) = next.iter().position(|x| x == &ov) {
                                next.remove(p);
                            } else {
                                next.push(ov.clone());
                            }
                            this.values.insert(fkey.clone(), Value::Array(next.into_iter().map(Value::String).collect()));
                            this.errors.remove(&fkey);
                            this.save_feedback = None;
                            cx.notify();
                        }),
                    ));
                }
                div()
                    .flex()
                    .flex_col()
                    .py(px(10.))
                    .child(field_label(label))
                    .child(chips)
                    .when_some(field.help.as_ref(), |d, h| d.child(meta_text(h.clone()).mt(px(5.))))
            }
            FieldKind::LocalOrigin => self.render_local_origin_field(field, label, disabled, cx),
            FieldKind::Url { grants_host } => self.render_url_field(field, label, *grants_host, disabled, cx),
            FieldKind::Folder { pick, access, suggested } => {
                self.render_path_pick_field(field, label, pick, *access, true, *suggested, disabled, cx)
            }
            FieldKind::File { pick, access, .. } => self.render_path_pick_field(field, label, pick, *access, false, None, disabled, cx),
            FieldKind::List { min, max, item } => self.render_list_field(field, *min, *max, item, disabled, cx),
            FieldKind::Table { rows_from, column } => self.render_table_field(field, rows_from, column, disabled, cx),
            FieldKind::Button { action, variant, confirm } => {
                let kind = match variant {
                    ButtonVariant::Primary => ButtonKind::Primary,
                    ButtonVariant::Danger => ButtonKind::Danger,
                    ButtonVariant::Default => ButtonKind::Glass,
                };
                let running = self.action_running.as_deref() == Some(action.as_str());
                let act = action.clone();
                let confirm = confirm.clone();
                row(
                    label.clone(),
                    field.help.as_deref(),
                    action_button(
                        SharedString::from(format!("ext-btn-{}", field.key)),
                        kind,
                        if running { tr!("Running\u{2026}").into() } else { label },
                        !disabled && self.action_running.is_none(),
                        cx.listener(move |this, _, window, cx| {
                            if let Some(prompt) = &confirm {
                                this.pending_confirm_action = Some((act.clone(), prompt.clone()));
                                cx.notify();
                            } else {
                                this.run_action(act.clone(), window, cx);
                            }
                        }),
                    ),
                )
            }
            FieldKind::Status { bind } => self.render_status_banner(bind, snapshot),
            FieldKind::Info => div()
                .flex()
                .items_start()
                .gap(px(10.))
                .py(px(10.))
                .child(div().pt(px(2.)).child(icon(Icon::InfoOutlined, px(15.), theme::text_muted())))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .when_some(field.label.as_ref(), |d, l| {
                            d.child(div().text_size(px(13.5)).text_color(theme::text_primary()).child(l.clone()))
                        })
                        .when_some(field.help.as_ref(), |d, h| d.child(meta_text(h.clone()))),
                ),
            FieldKind::Link { url } => {
                let target = url.clone();
                let tip = url.clone();
                div()
                    .py(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .id(SharedString::from(format!("ext-link-{}", field.key)))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(13.5))
                            .text_color(theme::readable(theme::accent()))
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.8))
                            .tooltip(crate::ui::tooltip(tip))
                            .on_click(move |_, _, _| crate::ui::open_external(&target))
                            .child(label)
                            .child(icon(Icon::OpenInNew, px(14.), theme::readable(theme::accent()))),
                    )
                    .when_some(field.help.as_ref(), |d, h| d.child(meta_text(h.clone())))
            }
            FieldKind::View { surface } => {
                let surface_id = surface.clone();
                let ext_id = self.ext_id.clone();
                row(
                    field.label.clone().unwrap_or_else(|| tr!("Embedded view").into()),
                    Some(field.help.as_deref().unwrap_or(tr!("Provided by extension surface."))),
                    button_sm(SharedString::from(format!("ext-view-{}", field.key)), ButtonKind::Glass, tr!("Open view")).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let res = this.service.update(cx, |s, cx| s.open_surface(&ext_id, &surface_id, json!({}), cx));
                            if let Err(e) = res {
                                this.action_feedback = Some((true, e));
                                cx.notify();
                            }
                        }),
                    ),
                )
            }
        };

        div()
            .flex()
            .flex_col()
            .child(body)
            .when_some(err, |d, e| d.child(div().pb(px(8.)).text_size(px(12.)).text_color(theme::danger_text()).child(e)))
    }

    fn render_secret_field(&self, field: &SettingField, label: String, disabled: bool, cx: &mut Context<Self>) -> Div {
        let is_set = self.secrets_set.get(&field.key).copied().unwrap_or(false);
        let pending_delete = matches!(self.secret_edits.get(&field.key), Some(None));
        let revealed = self.secret_revealed.contains(&field.key);
        let key_toggle = field.key.clone();
        let key_clear = field.key.clone();

        let badge = div()
            .flex()
            .items_center()
            .gap(px(5.))
            .text_size(px(11.5))
            .text_color(theme::text_dim())
            .child(icon(Icon::Lock, px(12.), theme::readable(theme::accent())))
            .child(tr!("Stored securely in OS keyring / DPAPI"));

        let status_tag = if pending_delete {
            status_pill(tr!("Will be cleared"), theme::warning())
        } else if is_set {
            status_pill(tr!("Saved"), theme::success())
        } else {
            tag_pill(tr!("Not set"))
        };

        let mut wrap = div().flex().flex_col().gap(px(6.)).py(px(10.)).child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(div().flex().items_center().gap(px(8.)).child(field_label(label).mb_0()).child(status_tag))
                .child(badge),
        );

        if let Some(input) = self.inputs.get(&field.key) {
            let input_clone = input.clone();
            let reveal_btn = icon_button(
                SharedString::from(format!("ext-sec-eye-{}", field.key)),
                if revealed { Icon::VisibilityOff } else { Icon::Visibility },
                16.,
                !disabled,
            )
            .tooltip(crate::ui::tooltip(if revealed { tr!("Hide secret") } else { tr!("Reveal secret") }))
            .on_click(cx.listener(move |this, _, window, cx| {
                let next_revealed = !this.secret_revealed.contains(&key_toggle);
                if next_revealed {
                    this.secret_revealed.insert(key_toggle.clone());
                } else {
                    this.secret_revealed.remove(&key_toggle);
                }
                input_clone.update(cx, |st, cx| st.set_masked(!next_revealed, window, cx));
                cx.notify();
            }));

            let clear_btn = (is_set && !pending_delete && !disabled).then(|| {
                let input_clr = input.clone();
                button_sm(SharedString::from(format!("ext-sec-clr-{}", field.key)), ButtonKind::Ghost, tr!("Clear")).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.secret_edits.insert(key_clear.clone(), None);
                        input_clr.update(cx, |st, cx| st.set_value("", window, cx));
                        this.save_feedback = None;
                        cx.notify();
                    },
                ))
            });

            wrap = wrap.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(input_box_with(input, reveal_btn.into_any_element())))
                    .children(clear_btn),
            );
        }
        wrap.when_some(field.help.as_ref(), |d, h| d.child(meta_text(h.clone())))
    }

    fn render_local_origin_field(&self, field: &SettingField, label: String, disabled: bool, cx: &mut Context<Self>) -> Div {
        let current = self.values.get(&field.key).and_then(Value::as_str).unwrap_or("").trim();
        let valid_origin = (!current.is_empty()).then(|| format_origin_valid(current)).flatten();
        let grants = self.service.read(cx).grants(&self.ext_id);
        let pin_info = valid_origin.as_deref().and_then(|o| grants.iter().find(|g| g.id == format!("origin:{o}")));

        let mut wrap = div().flex().flex_col().gap(px(6.)).py(px(10.)).child(field_label(label));
        if let Some(input) = self.inputs.get(&field.key) {
            wrap = wrap.child(input_box(input, disabled));
        }
        let status = match (&valid_origin, pin_info) {
            (Some(_), Some(grant)) => div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(theme::text_muted())
                .child(icon(Icon::Lock, px(13.), theme::readable(theme::success())))
                .child(grant.detail.clone()),
            (Some(origin), None) => div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(theme::text_dim())
                .child(icon(Icon::InfoOutlined, px(13.), theme::text_dim()))
                .child(tr!("Valid local origin ({origin}) · TLS certificate not pinned yet", origin = origin.clone())),
            (None, _) if !current.is_empty() => div()
                .text_size(px(12.))
                .text_color(theme::readable(theme::warning()))
                .child(tr!("Enter a valid http:// or https:// address.")),
            _ => div(),
        };
        wrap.child(status).when_some(field.help.as_ref(), |d, h| d.child(meta_text(h.clone())))
    }

    fn render_url_field(&self, field: &SettingField, label: String, grants_host: bool, disabled: bool, cx: &mut Context<Self>) -> Div {
        let current = self.values.get(&field.key).and_then(Value::as_str).unwrap_or("").trim();
        let host = extract_https_host(current);
        let confirmed = self.url_host_confirmed.contains(&field.key);
        let fkey = field.key.clone();

        let mut wrap = div().flex().flex_col().gap(px(6.)).py(px(10.)).child(field_label(label));
        if let Some(input) = self.inputs.get(&field.key) {
            wrap = wrap.child(input_box(input, disabled));
        }
        if grants_host {
            if let Some(host) = host {
                wrap = wrap.child(
                    checkbox(
                        SharedString::from(format!("ext-url-grant-{}", field.key)),
                        confirmed,
                        tr!("Allow this extension to connect to {host}", host = host),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.url_host_confirmed.contains(&fkey) {
                            this.url_host_confirmed.remove(&fkey);
                        } else {
                            this.url_host_confirmed.insert(fkey.clone());
                        }
                        this.errors.remove(&fkey);
                        cx.notify();
                    })),
                );
            } else {
                wrap = wrap.child(meta_text(tr!("Saving an https:// URL here will grant this extension access to its host.")));
            }
        }
        wrap.when_some(field.help.as_ref(), |d, h| d.child(meta_text(h.clone())))
    }

    fn render_path_pick_field(
        &self,
        field: &SettingField,
        label: String,
        pick: &str,
        access: FileAccess,
        is_dir: bool,
        suggested: Option<WellKnownFolder>,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = self.values.get(&field.key).and_then(Value::as_str).unwrap_or("").to_owned();
        // Granted only when the user clicks it, as a pick would be.
        let suggestion =
            suggested.filter(|_| current.is_empty() && !disabled).and_then(|f| Some((f, self.suggested_dirs.get(&f)?.clone())));
        let shown = self.display_handle_value(&current, cx);
        let (pick, setting_key) = (pick.to_owned(), field.key.clone());
        let (suggest_pick, suggest_key) = (pick.clone(), setting_key.clone());
        let clear_key = field.key.clone();
        let access_label = match access {
            FileAccess::Read => tr!("Read only"),
            FileAccess::ReadWrite => tr!("Read & write"),
            FileAccess::ReadTrash => tr!("Read & move to trash"),
        };

        let controls = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(tag_pill(access_label))
            .when(!current.is_empty() && !disabled, |d| {
                d.child(button_sm(SharedString::from(format!("ext-pick-clr-{}", field.key)), ButtonKind::Ghost, tr!("Clear")).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.values.remove(&clear_key);
                        this.errors.remove(&clear_key);
                        this.save_feedback = None;
                        cx.notify();
                    }),
                ))
            })
            .when_some(suggestion, |d, (folder, path)| {
                d.child(
                    button_sm(
                        SharedString::from(format!("ext-pick-suggest-{}", field.key)),
                        ButtonKind::Glass,
                        tr!("Use {folder}", folder = well_known_label(folder)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.grant_path(suggest_pick.clone(), access, suggest_key.clone(), None, path.clone(), cx);
                    })),
                )
            })
            .child(icon_button_sm(
                SharedString::from(format!("ext-pick-{}", field.key)),
                ButtonKind::Glass,
                Icon::FolderOpen,
                if is_dir { tr!("Choose folder\u{2026}") } else { tr!("Choose file\u{2026}") },
                !disabled,
                cx.listener(move |this, _, window, cx| {
                    this.pick_folder_or_file(pick.clone(), access, is_dir, setting_key.clone(), None, window, cx);
                }),
            ));

        let desc = match &field.help {
            Some(h) if !current.is_empty() => format!("{shown} \u{b7} {h}"),
            Some(h) => h.clone(),
            None => shown,
        };
        row(label, Some(&desc), controls)
    }

    pub(super) fn display_handle_value(&self, handle_or_path: &str, cx: &App) -> String {
        if handle_or_path.is_empty() {
            return tr!("Not selected").into();
        }
        let target = format!("handle:{handle_or_path}");
        if let Some(grant) = self.service.read(cx).grants(&self.ext_id).into_iter().find(|g| g.id == target) {
            return grant.title;
        }
        handle_or_path.to_owned()
    }

    fn render_status_banner(&self, bind: &str, snapshot: &ExtSnapshot) -> Div {
        let key = bind.strip_prefix("data:").unwrap_or(bind);
        let val = snapshot.get_global(&self.ext_id, key);
        let (tone, text) = match val {
            Some(Value::Object(map)) => {
                let t = map.get("tone").and_then(Value::as_str).unwrap_or("info");
                let msg = map.get("text").and_then(Value::as_str).unwrap_or("").to_owned();
                (t, msg)
            }
            Some(Value::String(s)) => ("info", s.clone()),
            _ => ("muted", tr!("Waiting for status\u{2026}").into()),
        };
        let (ic, accent): (Icon, Hsla) = match tone {
            "success" => (Icon::Check, theme::readable(theme::success())),
            "warning" => (Icon::Warning, theme::readable(theme::warning())),
            "danger" => (Icon::Warning, theme::danger_text().into()),
            "accent" | "info" => (Icon::InfoOutlined, theme::readable(theme::accent())),
            _ => (Icon::InfoOutlined, theme::text_muted().into()),
        };
        div()
            .my(px(8.))
            .p(px(12.))
            .rounded(px(10.))
            .bg(theme::ink_a(0.04))
            .border_1()
            .border_color(theme::ink_a(0.1))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon(ic, px(15.), accent))
            .child(div().flex_1().min_w_0().text_size(px(13.)).text_color(theme::text_primary()).child(text))
    }
}

pub(super) fn multi_chip(
    id: SharedString,
    label: String,
    selected: bool,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(10.))
        .py(px(4.))
        .rounded_full()
        .border_1()
        .text_size(px(12.5))
        .when(selected, |d| {
            d.bg(theme::accent_alpha(0.14)).border_color(theme::accent_alpha(0.4)).text_color(theme::text_primary()).child(icon(
                Icon::Check,
                px(12.),
                theme::readable(theme::accent()),
            ))
        })
        .when(!selected, |d| d.bg(theme::ink_a(0.04)).border_color(theme::ink_a(0.12)).text_color(theme::text_muted()))
        .when(disabled, |d| d.opacity(0.45))
        .when(!disabled, |d| d.cursor_pointer().hover(|s| s.bg(theme::ink_a(0.08))).on_click(on_click))
        .child(label)
}

/// A well-known folder's name on its one-click button.
fn well_known_label(folder: WellKnownFolder) -> &'static str {
    match folder {
        WellKnownFolder::Downloads => tr!("Downloads"),
        WellKnownFolder::Documents => tr!("Documents"),
        WellKnownFolder::Desktop => tr!("Desktop"),
        WellKnownFolder::Pictures => tr!("Pictures"),
        WellKnownFolder::Home => tr!("Home folder"),
    }
}
