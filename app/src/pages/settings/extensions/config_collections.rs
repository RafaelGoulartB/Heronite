//! `List` and `Table` field renderers for the `Configuration` tab of
//! [`ExtensionSettingsPanel`].

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::schema::{FieldKind, OptionsSource, SettingField};
use heronite_i18n::tr;
use serde_json::{Map, Value};

use super::panel::{list_input_key, table_input_key, ExtensionSettingsPanel};
use super::sources::{resolve_choices, resolve_source};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button_sm, icon_button_sm, row, toggle, ButtonKind};
use crate::ui::fields::{field_label, input_box, meta_text, select_field};

impl ExtensionSettingsPanel {
    pub(super) fn render_list_field(
        &self,
        field: &SettingField,
        min: u32,
        max: u32,
        item_fields: &[SettingField],
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let items = self.values.get(&field.key).and_then(Value::as_array).cloned().unwrap_or_default();
        let can_add = !disabled && (items.len() as u32) < max;
        let can_remove = !disabled && (items.len() as u32) > min;
        let list_key = field.key.clone();
        let subfields_add = item_fields.to_vec();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(field_label(field.label.clone().unwrap_or_else(|| field.key.clone())))
                    .when_some(field.help.as_ref(), |d, h| d.child(meta_text(h.clone()))),
            )
            .child(icon_button_sm(
                SharedString::from(format!("ext-list-add-{}", field.key)),
                ButtonKind::Glass,
                Icon::Add,
                tr!("Add item"),
                can_add,
                cx.listener(move |this, _, window, cx| {
                    let mut blank = Map::new();
                    for sub in &subfields_add {
                        if let Some(def) = &sub.default {
                            blank.insert(sub.key.clone(), def.clone());
                        }
                    }
                    let entry = this.values.entry(list_key.clone()).or_insert_with(|| Value::Array(Vec::new()));
                    if let Value::Array(arr) = entry {
                        arr.push(Value::Object(blank));
                    }
                    this.rebuild_list_inputs(&list_key, &subfields_add, window, cx);
                    this.errors.remove(&list_key);
                    this.save_feedback = None;
                    cx.notify();
                }),
            ));

        let mut col = div().flex().flex_col().gap(px(10.)).py(px(10.)).child(header);
        if items.is_empty() {
            col = col.child(meta_text(tr!("No items added yet.")));
        }
        for (idx, item) in items.iter().enumerate() {
            let obj = item.as_object();
            let list_key_rm = field.key.clone();
            let subfields_rm = item_fields.to_vec();
            let mut item_box = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(12.))
                .rounded(px(12.))
                .bg(theme::ink_a(0.03))
                .border_1()
                .border_color(theme::ink_a(0.08))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(theme::W_500)
                                .text_color(theme::text_muted())
                                .child(tr!("Item {n}", n = idx + 1)),
                        )
                        .when(can_remove, |d| {
                            d.child(
                                button_sm(SharedString::from(format!("ext-list-rm-{}-{idx}", field.key)), ButtonKind::Ghost, tr!("Remove"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(Value::Array(arr)) = this.values.get_mut(&list_key_rm) {
                                            if idx < arr.len() {
                                                arr.remove(idx);
                                            }
                                        }
                                        this.rebuild_list_inputs(&list_key_rm, &subfields_rm, window, cx);
                                        this.errors.remove(&list_key_rm);
                                        this.save_feedback = None;
                                        cx.notify();
                                    })),
                            )
                        }),
                );

            for sub in item_fields {
                let sub_val = obj.and_then(|m| m.get(&sub.key));
                item_box = item_box.child(self.render_list_subfield(&field.key, idx, sub, sub_val, disabled, cx));
            }
            col = col.child(item_box);
        }
        col
    }

    fn render_list_subfield(
        &self,
        list_key: &str,
        idx: usize,
        sub: &SettingField,
        val: Option<&Value>,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let label = sub.label.clone().unwrap_or_else(|| sub.key.clone());
        match &sub.kind {
            FieldKind::Text | FieldKind::Number { .. } | FieldKind::Url { .. } => {
                let key = list_input_key(list_key, idx, &sub.key);
                let mut wrap = div().flex().flex_col().child(field_label(label));
                if let Some(input) = self.inputs.get(&key) {
                    wrap = wrap.child(input_box(input, disabled));
                }
                wrap
            }
            FieldKind::Switch => {
                let on = val.and_then(Value::as_bool).unwrap_or(false);
                let (lk, sk) = (list_key.to_owned(), sub.key.clone());
                row(
                    label,
                    sub.help.as_deref(),
                    toggle(SharedString::from(format!("ext-lsw-{list_key}-{idx}-{}", sub.key)), on, disabled).when(!disabled, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.set_list_cell(&lk, idx, &sk, Value::Bool(!on));
                            cx.notify();
                        }))
                    }),
                )
            }
            FieldKind::Select { options, options_from } => {
                let choices = resolve_choices(options, options_from.as_ref(), &self.catalog, &self.values);
                let current = val.and_then(Value::as_str).unwrap_or("");
                let shown =
                    choices.iter().find(|(v, _)| v == current).map(|(_, l)| l.clone()).unwrap_or_else(|| tr!("Choose\u{2026}").into());
                let sel_key = format!("list-sel:{list_key}:{idx}:{}", sub.key);
                let open = self.open_select.as_deref() == Some(sel_key.as_str());
                let opts = choices.iter().map(|(v, l)| (SharedString::from(l.clone()), v == current)).collect();
                let values: Vec<String> = choices.into_iter().map(|(v, _)| v).collect();
                let (lk, sk, toggle_k) = (list_key.to_owned(), sub.key.clone(), sel_key.clone());
                select_field(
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
                            this.set_list_cell(&lk, idx, &sk, Value::String(v.clone()));
                        }
                        cx.notify();
                    },
                )
            }
            FieldKind::Multiselect { options, options_from } => {
                let choices = resolve_choices(options, options_from.as_ref(), &self.catalog, &self.values);
                let selected: Vec<String> = val
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
                    .unwrap_or_default();
                let mut chips = div().flex().flex_wrap().gap(px(6.));
                for (ci, (opt_val, opt_label)) in choices.into_iter().enumerate() {
                    let on = selected.iter().any(|s| s == &opt_val);
                    let (lk, sk, ov, sel_now) = (list_key.to_owned(), sub.key.clone(), opt_val.clone(), selected.clone());
                    chips = chips.child(super::config_tab::multi_chip(
                        SharedString::from(format!("ext-lms-{list_key}-{idx}-{}-{ci}", sub.key)),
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
                            this.set_list_cell(&lk, idx, &sk, Value::Array(next.into_iter().map(Value::String).collect()));
                            cx.notify();
                        }),
                    ));
                }
                div().flex().flex_col().child(field_label(label)).child(chips)
            }
            FieldKind::Folder { pick, access, .. } | FieldKind::File { pick, access, .. } => {
                let is_dir = matches!(sub.kind, FieldKind::Folder { .. });
                let current = val.and_then(Value::as_str).unwrap_or("").to_owned();
                let (pick, access, lk, sk) = (pick.clone(), *access, list_key.to_owned(), sub.key.clone());
                let shown = self.display_handle_value(&current, cx);
                row(
                    label,
                    Some(&shown),
                    icon_button_sm(
                        SharedString::from(format!("ext-lpick-{list_key}-{idx}-{}", sub.key)),
                        ButtonKind::Glass,
                        Icon::FolderOpen,
                        if is_dir { tr!("Choose folder\u{2026}") } else { tr!("Choose file\u{2026}") },
                        !disabled,
                        cx.listener(move |this, _, window, cx| {
                            this.pick_folder_or_file(
                                pick.clone(),
                                access,
                                is_dir,
                                format!("{lk}.{sk}"),
                                Some((lk.clone(), idx, sk.clone())),
                                window,
                                cx,
                            );
                        }),
                    ),
                )
            }
            _ => div(),
        }
    }

    pub(super) fn render_table_field(
        &self,
        field: &SettingField,
        rows_from: &OptionsSource,
        columns: &[SettingField],
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let rows = resolve_source(rows_from, &self.catalog, &self.values);
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .py(px(10.))
            .child(field_label(field.label.clone().unwrap_or_else(|| field.key.clone())))
            .when_some(field.help.as_ref(), |d, h| d.child(meta_text(h.clone())));

        if rows.is_empty() {
            return col.child(meta_text(tr!("No rows available for this table yet.")));
        }

        let table_obj = self.values.get(&field.key).and_then(Value::as_object);
        for (row_id, row_label) in rows {
            let row_obj = table_obj.and_then(|m| m.get(&row_id)).and_then(Value::as_object);
            let mut row_line = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.))
                .p(px(10.))
                .rounded(px(10.))
                .bg(theme::ink_a(0.03))
                .border_1()
                .border_color(theme::ink_a(0.08))
                .child(
                    div()
                        .w(px(150.))
                        .flex_none()
                        .text_size(px(13.))
                        .font_weight(theme::W_500)
                        .text_color(theme::text_primary())
                        .truncate()
                        .child(row_label),
                );
            for c in columns {
                let c_val = row_obj.and_then(|r| r.get(&c.key));
                let c_label = c.label.clone().unwrap_or_else(|| c.key.clone());
                let cell = match &c.kind {
                    FieldKind::Text | FieldKind::Number { .. } => {
                        let ikey = table_input_key(&field.key, &row_id, &c.key);
                        let mut cell = div().flex_1().min_w(px(120.)).flex().flex_col().child(field_label(c_label));
                        if let Some(input) = self.inputs.get(&ikey) {
                            cell = cell.child(input_box(input, disabled));
                        }
                        cell
                    }
                    FieldKind::Switch => {
                        let on = c_val.and_then(Value::as_bool).unwrap_or(false);
                        let (tk, rid, ck) = (field.key.clone(), row_id.clone(), c.key.clone());
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().text_size(px(12.5)).text_color(theme::text_muted()).child(c_label))
                            .child(toggle(SharedString::from(format!("ext-tsw-{}-{row_id}-{}", field.key, c.key)), on, disabled).when(
                                !disabled,
                                |d| {
                                    d.on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_table_cell(&tk, &rid, &ck, Value::Bool(!on));
                                        cx.notify();
                                    }))
                                },
                            ))
                    }
                    FieldKind::Select { options, options_from } => {
                        let choices = resolve_choices(options, options_from.as_ref(), &self.catalog, &self.values);
                        let current = c_val.and_then(Value::as_str).unwrap_or("");
                        let shown = choices
                            .iter()
                            .find(|(v, _)| v == current)
                            .map(|(_, l)| l.clone())
                            .unwrap_or_else(|| tr!("Choose\u{2026}").into());
                        let sel_key = format!("tbl-sel:{}:{row_id}:{}", field.key, c.key);
                        let open = self.open_select.as_deref() == Some(sel_key.as_str());
                        let opts = choices.iter().map(|(v, l)| (SharedString::from(l.clone()), v == current)).collect();
                        let values: Vec<String> = choices.into_iter().map(|(v, _)| v).collect();
                        let (tk, rid, ck, toggle_k) = (field.key.clone(), row_id.clone(), c.key.clone(), sel_key.clone());
                        div().flex_1().min_w(px(140.)).child(select_field(
                            &sel_key,
                            Some(&c_label),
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
                                    this.set_table_cell(&tk, &rid, &ck, Value::String(v.clone()));
                                }
                                cx.notify();
                            },
                        ))
                    }
                    _ => div(),
                };
                row_line = row_line.child(cell);
            }
            col = col.child(row_line);
        }
        col
    }
}
