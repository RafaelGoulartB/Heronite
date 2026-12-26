use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::hui::{ButtonVariant, HuiNode, SegmentVariant};
use heronite_i18n::tr;
use serde_json::json;

use super::ext_icon;
use super::render::{PickRequest, RenderState, ScalePreview};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, button_sm, checkbox, icon_action_button, toggle, ButtonKind};
use crate::ui::dropdown::{menu_item, menu_panel};
use crate::ui::fields::{field_label, input_box, search_box};
use crate::ui::{icon, open_external};

pub(super) fn render_input(node: &HuiNode, st: &RenderState<'_>) -> AnyElement {
    match node {
        HuiNode::TextInput { id, label, disabled, .. } => {
            let input_el = match st.inputs.get(id) {
                Some(entity) => input_box(entity, *disabled),
                None => div().text_size(px(13.)).text_color(theme::text_dim()).child(tr!("Loading…")),
            };
            div()
                .id(SharedString::from(id.clone()))
                .flex()
                .flex_col()
                .w_full()
                .children(label.as_ref().map(|l| field_label(l.clone())))
                .child(input_el)
                .into_any_element()
        }
        HuiNode::Search { id, .. } => {
            let input_el = match st.inputs.get(id) {
                Some(entity) => search_box(entity),
                None => div().text_size(px(13.)).text_color(theme::text_dim()).child(tr!("Loading…")),
            };
            div().id(SharedString::from(id.clone())).flex().w_full().child(input_el).into_any_element()
        }
        HuiNode::Number { id, name, label, value, min, max, step, disabled, on_change } => {
            let step = step.unwrap_or(1.0);
            let can_act = !disabled;
            let dec_val = min.map_or(value - step, |lo| (value - step).max(lo));
            let inc_val = max.map_or(value + step, |hi| (value + step).min(hi));
            let act = on_change.clone().unwrap_or_else(|| name.clone());
            let name_dec = name.clone();
            let name_inc = name.clone();
            let act_dec = act.clone();
            let act_inc = act;
            let cb_dec = st.cb.clone();
            let cb_inc = st.cb.clone();
            let val_text = if (value.fract()).abs() < 1e-6 { format!("{:.0}", value) } else { format!("{:.2}", value) };
            let controls = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(button_sm(SharedString::from(format!("{id}-dec")), ButtonKind::Glass, "\u{2212}").when(can_act, |b| {
                    b.on_click(move |_, w, cx| {
                        if let Some(cb) = &cb_dec {
                            (cb.send)(json!({ "action": act_dec, "name": name_dec, "value": dec_val }), w, cx);
                        }
                    })
                }))
                .child(
                    div()
                        .min_w(px(64.))
                        .px(px(10.))
                        .py(px(5.))
                        .rounded(px(theme::r_item()))
                        .bg(theme::input_fill())
                        .border_1()
                        .border_color(theme::input_border())
                        .text_center()
                        .text_size(px(13.5))
                        .text_color(theme::text_primary())
                        .child(val_text),
                )
                .child(button_sm(SharedString::from(format!("{id}-inc")), ButtonKind::Glass, "+").when(can_act, |b| {
                    b.on_click(move |_, w, cx| {
                        if let Some(cb) = &cb_inc {
                            (cb.send)(json!({ "action": act_inc, "name": name_inc, "value": inc_val }), w, cx);
                        }
                    })
                }));
            div()
                .id(SharedString::from(id.clone()))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .w_full()
                .children(label.as_ref().map(|l| div().text_size(px(13.5)).text_color(theme::text_primary()).child(l.clone())))
                .child(controls)
                .into_any_element()
        }
        HuiNode::Switch { id, name, label, checked, disabled, on_change } => {
            let next = !*checked;
            let act = on_change.clone().unwrap_or_else(|| name.clone());
            let name = name.clone();
            let cb = st.cb.clone();
            let off = *disabled;
            div()
                .id(SharedString::from(id.clone()))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .w_full()
                .py(px(4.))
                .when(!off, |d| {
                    d.cursor_pointer().on_click(move |_, w, cx| {
                        if let Some(cb) = &cb {
                            (cb.send)(json!({ "action": act, "name": name, "value": next }), w, cx);
                        }
                    })
                })
                .child(div().text_size(px(13.5)).text_color(theme::text_primary()).child(label.clone()))
                .child(toggle(SharedString::from(format!("{id}-sw")), *checked, off))
                .into_any_element()
        }
        HuiNode::Checkbox { id, name, label, checked, disabled, on_change } => {
            let next = !*checked;
            let act = on_change.clone().unwrap_or_else(|| name.clone());
            let name = name.clone();
            let cb = st.cb.clone();
            let off = *disabled;
            checkbox(SharedString::from(id.clone()), *checked, label.clone())
                .when(off, |d| d.opacity(0.45))
                .when(!off, |d| {
                    d.on_click(move |_, w, cx| {
                        if let Some(cb) = &cb {
                            (cb.send)(json!({ "action": act, "name": name, "value": next }), w, cx);
                        }
                    })
                })
                .into_any_element()
        }
        HuiNode::Select { id, name, label, value, options, disabled, on_change } => {
            let open = st.open_selects.contains(id);
            let off = *disabled;
            let shown = value
                .as_deref()
                .and_then(|v| options.iter().find(|o| o.value == v).map(|o| o.label.as_str()))
                .or(value.as_deref())
                .unwrap_or_else(|| tr!("Select…"));
            let toggle_cb = st.cb.clone();
            let nid = id.clone();
            let trigger = div()
                .id(SharedString::from(format!("{id}-trigger")))
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .h(px(theme::INPUT_H))
                .px(px(14.))
                .rounded(px(theme::R_INPUT))
                .bg(theme::input_fill())
                .border_1()
                .border_color(if open { theme::input_border_focus() } else { theme::input_border() })
                .text_size(px(13.5))
                .text_color(theme::text_primary())
                .when(off, |d| d.opacity(0.5))
                .when(!off, |d| {
                    d.cursor_pointer().on_click(move |_, w, cx| {
                        if let Some(cb) = &toggle_cb {
                            (cb.toggle_select)(nid.clone(), w, cx);
                        }
                    })
                })
                .child(div().min_w_0().truncate().child(shown.to_owned()))
                .child(icon(if open { Icon::ExpandLess } else { Icon::ExpandMore }, px(18.), theme::text_muted()));
            let menu = open.then(|| {
                let mut panel = menu_panel(200.).id(SharedString::from(format!("{id}-menu"))).w_full().max_h(px(240.)).overflow_y_scroll();
                for (i, opt) in options.iter().enumerate() {
                    let active = value.as_deref() == Some(opt.value.as_str());
                    let val = opt.value.clone();
                    let act = on_change.clone().unwrap_or_else(|| name.clone());
                    let name = name.clone();
                    let nid = id.clone();
                    let cb = st.cb.clone();
                    panel = panel.child(
                        menu_item(SharedString::from(format!("{id}-opt-{i}")), active)
                            .child(div().flex_1().min_w_0().truncate().child(opt.label.clone()))
                            .when(active, |d| d.child(icon(Icon::Check, px(16.), theme::accent())))
                            .on_click(move |_, w, cx| {
                                if let Some(cb) = &cb {
                                    (cb.toggle_select)(nid.clone(), w, cx);
                                    (cb.send)(json!({ "action": act, "name": name, "value": val }), w, cx);
                                }
                            }),
                    );
                }
                panel
            });
            div()
                .id(SharedString::from(id.clone()))
                .flex()
                .flex_col()
                .w_full()
                .gap(px(4.))
                .children(label.as_ref().map(|l| field_label(l.clone())))
                .child(trigger)
                .children(menu)
                .into_any_element()
        }
        HuiNode::Segmented { id, name, value, options, disabled, on_change, variant, .. } => {
            let off = *disabled;
            let compact = *variant == SegmentVariant::Compact;
            let scale = *variant == SegmentVariant::Scale;
            let preview = st.cb.as_ref().and_then(|cb| cb.preview.as_ref()).filter(|p| p.name == *name && !off);
            let end = preview.map(|p| p.index).or_else(|| options.iter().position(|o| Some(&o.value) == value.as_ref()));
            let mut track = div()
                .id(SharedString::from(format!("{id}-seg")))
                .flex()
                .items_center()
                .when(scale, |d| d.w_full().gap(px(3.)))
                .when(!scale, |d| {
                    d.flex_wrap()
                        .gap(px(2.))
                        .p(px(if compact { 2. } else { 4. }))
                        .rounded(px(if compact { 14. } else { 18. }))
                        .bg(theme::seg_track())
                })
                .when(off, |d| d.opacity(0.45));
            for (i, opt) in options.iter().enumerate() {
                let active = value.as_deref() == Some(opt.value.as_str());
                let val = opt.value.clone();
                let act = on_change.clone().unwrap_or_else(|| name.clone());
                let name = name.clone();
                let cb = st.cb.clone();
                let item = div().id(SharedString::from(format!("{id}-s-{i}"))).when(!off, |d| {
                    let field = name.clone();
                    d.cursor_pointer().on_click(move |_, w, cx| {
                        if let Some(cb) = &cb {
                            (cb.send)(json!({ "action": act, "name": field, "value": val }), w, cx);
                        }
                    })
                });
                if scale {
                    let color = super::render::scale_color(opt.tone);
                    let lit = end.is_some_and(|n| i <= n);
                    let option = ScalePreview { name, index: i, label: opt.label.clone(), tone: opt.tone };
                    let cb = st.cb.clone();
                    track = track.child(
                        item.flex_1()
                            .py(px(5.))
                            .when(!off, |d| {
                                d.on_hover(move |over, _, cx| {
                                    if let Some(cb) = &cb {
                                        (cb.hover_scale)(&option, *over, cx);
                                    }
                                })
                            })
                            .child(div().w_full().h(px(12.)).rounded(px(4.)).bg(if lit { color } else { Hsla { a: 0.38, ..color } })),
                    );
                } else {
                    let fg = if active { theme::text_bright() } else { Hsla::from(theme::seg_text()) };
                    track = track.child(
                        item.flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(if compact { 10. } else { 12. }))
                            .py(px(if compact { 3. } else { 6. }))
                            .rounded_full()
                            .text_size(px(if compact { 12. } else { 13. }))
                            .whitespace_nowrap()
                            .text_color(fg)
                            .when(active, |d| d.bg(theme::seg_active()))
                            .children(opt.icon.as_deref().map(|ic| icon(ext_icon(ic), px(14.), fg)))
                            .child(opt.label.clone()),
                    );
                }
            }
            div()
                .flex()
                .min_w_0()
                .when(scale, |d| d.w_full())
                .when(compact, |d| d.flex_none().max_w(relative(0.65)))
                .child(track)
                .into_any_element()
        }
        HuiNode::FolderPicker { id, name, label, pick_id, display, on_pick, .. } => {
            render_picker(id, label.as_deref(), display.as_deref(), true, &[], pick_id, on_pick.as_deref().unwrap_or(name), st)
        }
        HuiNode::FilePicker { id, name, label, pick_id, display, filters, on_pick, .. } => {
            render_picker(id, label.as_deref(), display.as_deref(), false, filters, pick_id, on_pick.as_deref().unwrap_or(name), st)
        }
        HuiNode::Button { id, label, variant, icon: ic, disabled, action, confirm } => {
            let kind = match variant {
                ButtonVariant::Primary => ButtonKind::Primary,
                ButtonVariant::Secondary => ButtonKind::Glass,
                ButtonVariant::Danger => ButtonKind::Danger,
                ButtonVariant::Ghost => ButtonKind::Ghost,
            };
            let enabled = !disabled;
            let act = action.clone();
            let confirm = confirm.clone();
            let lbl = label.clone();
            let cb = st.cb.clone();
            let click = move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                let Some(cb) = &cb else { return };
                if let Some(prompt) = &confirm {
                    (cb.request_confirm)(lbl.clone(), prompt.clone(), act.clone(), w, cx);
                } else {
                    (cb.send)(json!({ "action": act }), w, cx);
                }
            };
            match ic.as_deref() {
                Some(name) if enabled => {
                    icon_action_button(SharedString::from(id.clone()), kind, ext_icon(name), label.clone(), click).into_any_element()
                }
                _ => action_button(SharedString::from(id.clone()), kind, label.clone(), enabled, click).into_any_element(),
            }
        }
        HuiNode::Link { id, label, url, icon: ic } => {
            let target = url.clone();
            let fg = theme::readable(theme::accent());
            let ic = ic.as_deref().map(ext_icon).unwrap_or(Icon::OpenInNew);
            div()
                .id(SharedString::from(id.clone()))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(13.))
                .text_color(fg)
                .cursor_pointer()
                .hover(|s| s.opacity(0.8))
                .on_click(move |_, _, _| open_external(&target))
                .child(icon(ic, px(14.), fg))
                .child(label.clone())
                .into_any_element()
        }
        _ => div().into_any_element(),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_picker(
    id: &str,
    label: Option<&str>,
    display: Option<&str>,
    directory: bool,
    filters: &[String],
    pick_id: &str,
    on_pick: &str,
    st: &RenderState<'_>,
) -> AnyElement {
    let filters = filters.to_vec();
    let pick_id = pick_id.to_owned();
    let on_pick = on_pick.to_owned();
    let cb = st.cb.clone();
    let shown =
        display.filter(|s| !s.is_empty()).unwrap_or_else(|| if directory { tr!("No folder selected") } else { tr!("No file selected") });
    let btn_label = tr!("Browse");
    div()
        .id(SharedString::from(id.to_owned()))
        .flex()
        .flex_col()
        .w_full()
        .children(label.map(|l| field_label(l.to_owned())))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .w_full()
                .h(px(theme::INPUT_H))
                .px(px(12.))
                .rounded(px(theme::R_INPUT))
                .bg(theme::input_fill())
                .border_1()
                .border_color(theme::input_border())
                .child(icon(if directory { Icon::Folder } else { Icon::Description }, px(16.), theme::text_muted()))
                .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).text_color(theme::text_primary()).child(shown.to_owned()))
                .child(button_sm(SharedString::from(format!("{id}-pick")), ButtonKind::Glass, btn_label).on_click(move |_, w, cx| {
                    if let Some(cb) = &cb {
                        (cb.pick_path)(
                            PickRequest { pick_id: pick_id.clone(), directory, filters: filters.clone(), on_pick: on_pick.clone() },
                            w,
                            cx,
                        );
                    }
                })),
        )
        .into_any_element()
}
