use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::hui::{Gap, HuiNode, Size, TabItem, Tone};
use heronite_i18n::tr;
use serde_json::{json, Value};

use super::markdown::{self, Block, Span, SpanKind};
use super::pictures::FramePictures;
use super::render_collections;
use super::render_inputs;
use super::render_layout;
use super::walk::Selections;
use super::{ext_icon, tone_colors};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button_sm, ButtonKind};
use crate::ui::icon;

/// A scale previews an option locally. Only a click sends the value to the extension.
#[derive(Clone, PartialEq)]
pub struct ScalePreview {
    pub name: String,
    pub index: usize,
    pub label: String,
    pub tone: Tone,
}

/// Callbacks emitted by interactive HUI nodes back to the surface host.
#[derive(Clone)]
pub struct HuiCallbacks {
    pub preview: Option<ScalePreview>,
    pub hover_scale: Rc<dyn Fn(&ScalePreview, bool, &mut App)>,
    /// Sends a structured JSON message to `onSurface(phase = "update")`.
    pub send: Rc<dyn Fn(Value, &mut Window, &mut App)>,
    /// Local tab selection change for a `HuiNode::Tabs` (node id, tab id).
    pub pick_tab: Rc<dyn Fn(String, String, &mut Window, &mut App)>,
    /// Opening a disclosure stays local to this surface.
    pub set_disclosure: Rc<dyn Fn(String, bool, &mut App)>,
    /// Toggles an inline `HuiNode::Select` popup (node id).
    pub toggle_select: Rc<dyn Fn(String, &mut Window, &mut App)>,
    pub pick_path: Rc<dyn Fn(PickRequest, &mut Window, &mut App)>,
    /// Requests confirmation before firing a `Button` with `confirm: Some(...)`.
    pub request_confirm: Rc<dyn Fn(String, String, String, &mut Window, &mut App)>,
}

/// A folder or file pick a node asks for.
#[derive(Clone, Debug)]
pub struct PickRequest {
    pub pick_id: String,
    pub directory: bool,
    pub filters: Vec<String>,
    pub on_pick: String,
}

/// Read-only view of retained local widget state owned by `HuiSurfaceView`.
pub struct RenderState<'a> {
    pub inputs: &'a HashMap<String, Entity<InputState>>,
    pub(super) selections: &'a Selections,
    pub open_selects: &'a HashSet<String>,
    pub busy: bool,
    pub cb: Option<HuiCallbacks>,
    /// The pictures of the frame that are ready (see `pictures::collect`).
    pub pictures: &'a FramePictures,
    /// The players of the frame's `video` nodes, by node id (the view that hosts the surface keeps them; none: a placeholder).
    pub videos: &'a HashMap<String, AnyView>,
}

/// Renders `nodes` inside a vertical flex column with semantic `gap`.
pub fn render_nodes(nodes: &[HuiNode], gap: Gap, st: &RenderState<'_>) -> AnyElement {
    div().flex().flex_col().min_w_0().w_full().gap(gap_px(gap)).children(nodes.iter().map(|n| render_node(n, st))).into_any_element()
}

pub(super) fn gap_px(g: Gap) -> Pixels {
    px(f32::from(g.pixels()))
}

pub(super) fn size_text_px(s: Size) -> f32 {
    match s {
        Size::Sm => 12.,
        Size::Md => 13.5,
        Size::Lg => 16.5,
    }
}

pub(super) fn size_icon_px(s: Size) -> Pixels {
    match s {
        Size::Sm => px(14.),
        Size::Md => px(18.),
        Size::Lg => px(24.),
    }
}

pub(super) fn size_image_px(s: Size) -> f32 {
    match s {
        Size::Sm => 48.,
        Size::Md => 96.,
        Size::Lg => 180.,
    }
}

pub(super) fn scale_color(tone: Tone) -> Hsla {
    match tone {
        Tone::Success => theme::scale_success().into(),
        Tone::Warning => theme::scale_warning().into(),
        Tone::Danger => theme::scale_danger().into(),
        _ => tone_colors(tone).0,
    }
}

/// Total renderer for a single [`HuiNode`] (never panics).
pub fn render_node(node: &HuiNode, st: &RenderState<'_>) -> AnyElement {
    match node {
        // -- Layout --
        HuiNode::Layout { id, style, background_image, children } => {
            render_layout::layout(id, style, background_image.as_ref(), children, st)
        }
        HuiNode::Disclosure { id, title, open, children } => render_layout::disclosure(id, title, *open, children, st),
        HuiNode::Stack { id, gap, children } => div()
            .id(SharedString::from(id.clone()))
            .flex()
            .flex_col()
            .min_w_0()
            .w_full()
            .gap(gap_px(*gap))
            .children(children.iter().map(|c| render_node(c, st)))
            .into_any_element(),
        HuiNode::Row { id, gap, wrap, children } => div()
            .id(SharedString::from(id.clone()))
            .flex()
            .flex_row()
            .items_center()
            .min_w_0()
            .w_full()
            .gap(gap_px(*gap))
            .when(*wrap, |d| d.flex_wrap())
            .children(children.iter().map(|c| render_node(c, st)))
            .into_any_element(),
        HuiNode::Section { id, title, description, children } => div()
            .id(SharedString::from(id.clone()))
            .flex()
            .flex_col()
            .min_w_0()
            .w_full()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_size(px(14.)).font_weight(theme::W_BOLD).text_color(theme::text_bright()).child(title.clone()))
                    .children(
                        description
                            .as_ref()
                            .map(|d| div().text_size(px(12.5)).line_height(px(17.)).text_color(theme::text_muted()).child(d.clone())),
                    ),
            )
            .children(children.iter().map(|c| render_node(c, st)))
            .into_any_element(),
        HuiNode::Card { id, title, tone, background_image, children } => {
            let (fg, bg, border) = tone_colors(*tone);
            let fill = if *tone == Tone::Neutral { theme::card_fill() } else { bg };
            let bdr = if *tone == Tone::Neutral { theme::card_border() } else { border };
            div()
                .id(SharedString::from(id.clone()))
                .flex()
                .flex_col()
                .min_w_0()
                .w_full()
                .gap(px(10.))
                .p(px(14.))
                .rounded(px(theme::r_card()))
                .bg(fill)
                .border_1()
                .border_color(bdr)
                .children(render_layout::background(background_image.as_ref(), theme::r_card() - 1., st))
                .children(title.as_ref().map(|t| div().text_size(px(14.)).font_weight(theme::W_BOLD).text_color(fg).child(t.clone())))
                .children(children.iter().map(|c| render_node(c, st)))
                .into_any_element()
        }
        HuiNode::Tabs { id, active, tabs } => render_tabs(id, active.as_deref(), tabs, st),
        HuiNode::Divider { .. } => div().w_full().h(px(1.)).bg(theme::row_separator()).into_any_element(),
        HuiNode::Spacer { size, .. } => {
            let h = match size {
                Size::Sm => 6.,
                Size::Md => 12.,
                Size::Lg => 24.,
            };
            div().h(px(h)).w(px(h)).flex_none().into_any_element()
        }

        // -- Content --
        HuiNode::Text { id, text, tone, size, bold } => {
            let (fg, _, _) = tone_colors(*tone);
            let px_size = size_text_px(*size);
            div()
                .id(SharedString::from(id.clone()))
                .min_w_0()
                .text_size(px(px_size))
                .line_height(px(px_size * 1.4))
                .text_color(fg)
                .when(*bold, |d| d.font_weight(theme::W_BOLD))
                .child(text.clone())
                .into_any_element()
        }
        HuiNode::Rich { id, markdown } => render_rich(id, markdown, st),
        HuiNode::Image { id, src, alt, size } => render_image(id, src, alt.as_deref(), *size, st),
        HuiNode::Video { id, size, .. } => render_video(id, *size, st),
        HuiNode::Icon { name, tone, size, .. } => {
            let (fg, _, _) = tone_colors(*tone);
            icon(ext_icon(name), size_icon_px(*size), fg).into_any_element()
        }
        HuiNode::Badge { text, tone, icon: ic, size, preview_for, .. } => {
            let preview = st.cb.as_ref().and_then(|cb| cb.preview.as_ref()).filter(|p| preview_for.as_ref() == Some(&p.name));
            let (text, tone, ic) = match preview {
                Some(p) => (p.label.as_str(), p.tone, None),
                None => (text.as_str(), *tone, ic.as_deref()),
            };
            if *size == Size::Lg {
                let fg = scale_color(tone);
                let (_, bg, border) = tone_colors(tone);
                let bg = match tone {
                    Tone::Success | Tone::Warning | Tone::Danger => Hsla { a: 0.18, ..fg },
                    _ => bg,
                };
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .min_w(px(60.))
                    .max_w_full()
                    .overflow_hidden()
                    .h(px(52.))
                    .px(px(8.))
                    .gap(px(4.))
                    .rounded(px(7.))
                    .bg(bg)
                    .when(matches!(tone, Tone::Neutral | Tone::Muted), |d| d.border_1().border_color(border))
                    .text_color(fg)
                    .font_weight(theme::W_BOLD)
                    .text_size(px(if text.chars().count() > 3 { 16. } else { 20. }))
                    .children(ic.map(|name| icon(ext_icon(name), px(20.), fg)))
                    .child(text.to_owned())
                    .into_any_element()
            } else {
                render_badge(text, tone, ic)
            }
        }
        HuiNode::Kv { id, items } => {
            let rows = items.iter().map(|kv| {
                let (fg, _, _) = tone_colors(kv.tone);
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .py(px(6.))
                    .border_b_1()
                    .border_color(theme::row_separator())
                    .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(kv.label.clone()))
                    .child(div().min_w_0().truncate().text_size(px(13.)).font_weight(theme::W_500).text_color(fg).child(kv.value.clone()))
            });
            div().id(SharedString::from(id.clone())).flex().flex_col().w_full().children(rows).into_any_element()
        }
        HuiNode::Stat { id, label, value, detail, tone } => {
            let (fg, _, _) = tone_colors(*tone);
            div()
                .id(SharedString::from(id.clone()))
                .flex()
                .flex_col()
                .gap(px(3.))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(theme::r_item()))
                .bg(theme::card_fill())
                .border_1()
                .border_color(theme::card_border())
                .child(div().text_size(px(11.5)).text_color(theme::text_muted()).child(label.clone()))
                .child(
                    div()
                        .font_family(theme::font_heading())
                        .text_size(px(20.))
                        .font_weight(theme::W_BOLD)
                        .text_color(fg)
                        .child(value.clone()),
                )
                .children(detail.as_ref().map(|d| div().text_size(px(11.5)).text_color(theme::text_dim()).child(d.clone())))
                .into_any_element()
        }
        HuiNode::Banner { id, title, text, tone, icon: ic } => {
            let (fg, bg, border) = tone_colors(*tone);
            let ic = ic.as_deref().map(ext_icon).unwrap_or(match tone {
                Tone::Danger | Tone::Warning => Icon::Warning,
                Tone::Success => Icon::Check,
                _ => Icon::InfoOutlined,
            });
            div()
                .id(SharedString::from(id.clone()))
                .flex()
                .items_start()
                .gap(px(10.))
                .w_full()
                .px(px(12.))
                .py(px(10.))
                .rounded(px(theme::r_item()))
                .bg(bg)
                .border_1()
                .border_color(border)
                .child(div().pt(px(1.)).child(icon(ic, px(16.), fg)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .children(
                            title.as_ref().map(|t| div().text_size(px(13.)).font_weight(theme::W_BOLD).text_color(fg).child(t.clone())),
                        )
                        .child(div().text_size(px(12.5)).line_height(px(17.)).text_color(theme::text_primary()).child(text.clone())),
                )
                .into_any_element()
        }
        HuiNode::Empty { id, title, detail, icon: ic, action_label, action } => {
            let ic = ic.as_deref().map(ext_icon).unwrap_or(Icon::Inbox);
            let btn = match (action_label, action) {
                (Some(lbl), Some(act)) => {
                    let act = act.clone();
                    let cb = st.cb.clone();
                    let busy = st.busy;
                    Some(button_sm(SharedString::from(format!("{id}-act")), ButtonKind::Primary, lbl.clone()).when(!busy, |b| {
                        b.on_click(move |_, w, cx| {
                            if let Some(cb) = &cb {
                                (cb.send)(json!({ "action": act }), w, cx);
                            }
                        })
                    }))
                }
                _ => None,
            };
            div()
                .id(SharedString::from(id.clone()))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .w_full()
                .py(px(24.))
                .px(px(16.))
                .rounded(px(theme::r_card()))
                .bg(theme::card_fill())
                .child(icon(ic, px(28.), theme::text_dim()))
                .child(div().text_size(px(14.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(title.clone()))
                .children(detail.as_ref().map(|d| div().text_center().text_size(px(12.5)).text_color(theme::text_muted()).child(d.clone())))
                .children(btn)
                .into_any_element()
        }
        HuiNode::Progress { id, label, value, indeterminate } => {
            let pct = if *indeterminate { 0.35 } else { value.unwrap_or(0.0).clamp(0.0, 1.0) as f32 };
            div()
                .id(SharedString::from(id.clone()))
                .flex()
                .flex_col()
                .w_full()
                .gap(px(6.))
                .children(label.as_ref().map(|l| {
                    div()
                        .flex()
                        .justify_between()
                        .text_size(px(12.5))
                        .text_color(theme::text_muted())
                        .child(l.clone())
                        .when(!indeterminate && value.is_some(), |d| d.child(format!("{}%", (pct * 100.0).round() as u32)))
                }))
                .child(
                    div()
                        .w_full()
                        .h(px(6.))
                        .rounded_full()
                        .bg(theme::ink_a(0.10))
                        .overflow_hidden()
                        .child(div().h_full().w(relative(pct)).rounded_full().bg(theme::accent())),
                )
                .into_any_element()
        }

        // -- Collections --
        HuiNode::List { id, items } => render_collections::render_list(id, items, st),
        HuiNode::Table { id, columns, rows } => render_collections::render_table(id, columns, rows, st),
        HuiNode::GameGrid { id, game_keys, on_select } => render_collections::render_game_grid(id, game_keys, on_select.as_deref(), st),
        HuiNode::ExternalGrid { id, items, on_select } => render_collections::render_external_grid(id, items, on_select.as_deref(), st),
        HuiNode::Chart { id, kind, title, series } => render_collections::render_chart(id, *kind, title.as_deref(), series),
        HuiNode::Diff { id, items } => render_collections::render_diff(id, items),

        // -- Inputs --
        HuiNode::TextInput { .. }
        | HuiNode::Search { .. }
        | HuiNode::Number { .. }
        | HuiNode::Switch { .. }
        | HuiNode::Select { .. }
        | HuiNode::Segmented { .. }
        | HuiNode::Checkbox { .. }
        | HuiNode::FolderPicker { .. }
        | HuiNode::FilePicker { .. }
        | HuiNode::Button { .. }
        | HuiNode::Link { .. } => render_inputs::render_input(node, st),

        // -- Forward-compatible unknown node --
        HuiNode::Unsupported { id, raw_type } => div()
            .id(SharedString::from(id.clone()))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(theme::r_item()))
            .bg(theme::ink_a(0.04))
            .border_1()
            .border_color(theme::ink_a(0.08))
            .text_size(px(12.))
            .text_color(theme::text_dim())
            .child(tr!("Unsupported component: {kind}", kind = raw_type))
            .into_any_element(),
    }
}

pub(super) fn render_badge(text: &str, tone: Tone, ic: Option<&str>) -> AnyElement {
    let (fg, bg, border) = tone_colors(tone);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(px(11.5))
        .font_weight(theme::W_500)
        .text_color(fg)
        .children(ic.map(|name| icon(ext_icon(name), px(12.), fg)))
        .child(text.to_owned())
        .into_any_element()
}

fn render_tabs(id: &str, active: Option<&str>, tabs: &[TabItem], st: &RenderState<'_>) -> AnyElement {
    let Some(current) = st.selections.selected_tab(id, active, tabs) else { return div().into_any_element() };
    let mut bar = div().flex().flex_wrap().items_center().gap(px(2.)).p(px(3.)).rounded(px(14.)).bg(theme::seg_track());
    for tab in tabs {
        let on = tab.id == current.id;
        let node_id = id.to_owned();
        let tab_id = tab.id.clone();
        let cb = st.cb.clone();
        bar = bar.child(
            div()
                .id(SharedString::from(format!("{id}-tab-{}", tab.id)))
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(12.))
                .py(px(5.))
                .rounded(px(11.))
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(if on { theme::W_BOLD } else { theme::W_500 })
                .text_color(if on { theme::text_bright() } else { Hsla::from(theme::seg_text()) })
                .when(on, |d| d.bg(theme::seg_active()))
                .when(!on, |d| d.hover(|s| s.text_color(theme::text_bright())))
                .on_click(move |_, w, cx| {
                    if let Some(cb) = &cb {
                        (cb.pick_tab)(node_id.clone(), tab_id.clone(), w, cx);
                    }
                })
                .children(
                    tab.icon
                        .as_deref()
                        .map(|ic| icon(ext_icon(ic), px(14.), if on { theme::text_bright() } else { theme::text_muted().into() })),
                )
                .child(tab.label.clone()),
        );
    }
    div()
        .id(SharedString::from(id.to_owned()))
        .flex()
        .flex_col()
        .gap(px(10.))
        .w_full()
        .min_w_0()
        .child(div().flex().child(bar))
        .child(render_nodes(&current.body, Gap::Normal, st))
        .into_any_element()
}

fn code_block(text: &str) -> Div {
    div()
        .w_full()
        .p(px(10.))
        .rounded(px(theme::r_item()))
        .bg(theme::recess_a(0.32))
        .font_family(theme::FONT_MONO)
        .text_size(px(12.))
        .text_color(theme::code_text())
        .child(text.to_owned())
}

/// The text of `spans` with its marks (bold, italic, code, links); the links open in the browser (only `https` ones are links, see `markdown`).
fn spans_text(id: SharedString, spans: &[Span]) -> AnyElement {
    let mut text = String::new();
    let mut highlights = Vec::new();
    let mut links: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    for s in spans {
        let start = text.len();
        text.push_str(&s.text);
        let range = start..text.len();
        match &s.kind {
            SpanKind::Plain => {}
            SpanKind::Bold => highlights.push((range, HighlightStyle { font_weight: Some(theme::W_BOLD), ..Default::default() })),
            SpanKind::Italic => highlights.push((range, HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() })),
            SpanKind::Code => highlights.push((
                range,
                HighlightStyle {
                    color: Some(theme::code_text().into()),
                    background_color: Some(theme::recess_a(0.32)),
                    ..Default::default()
                },
            )),
            SpanKind::Link(url) => {
                highlights.push((
                    range.clone(),
                    HighlightStyle {
                        color: Some(theme::readable(theme::accent())),
                        underline: Some(UnderlineStyle { thickness: px(1.), color: None, wavy: false }),
                        ..Default::default()
                    },
                ));
                links.push((range, url.clone()));
            }
        }
    }
    let styled = StyledText::new(text).with_highlights(highlights);
    if links.is_empty() {
        return styled.into_any_element();
    }
    let ranges: Vec<_> = links.iter().map(|(r, _)| r.clone()).collect();
    let urls: Vec<String> = links.into_iter().map(|(_, u)| u).collect();
    InteractiveText::new(id, styled)
        .on_click(ranges, move |i, _, _| {
            if let Some(url) = urls.get(i) {
                crate::ui::open_external(url);
            }
        })
        .into_any_element()
}

fn render_rich(id: &str, source: &str, _st: &RenderState<'_>) -> AnyElement {
    let mut out = div().id(SharedString::from(id.to_owned())).flex().flex_col().gap(px(6.)).w_full().min_w_0();
    for (i, block) in markdown::parse(source).iter().enumerate() {
        let sid = SharedString::from(format!("{id}-b{i}"));
        out = out.child(match block {
            Block::Heading(level, spans) => {
                let size = match level {
                    1 => 18.,
                    2 => 15.5,
                    _ => 14.,
                };
                div()
                    .text_size(px(size))
                    .font_weight(theme::W_BOLD)
                    .text_color(theme::text_bright())
                    .child(spans_text(sid, spans))
                    .into_any_element()
            }
            Block::Paragraph(spans) => div()
                .text_size(px(13.))
                .line_height(px(18.5))
                .text_color(theme::text_primary())
                .child(spans_text(sid, spans))
                .into_any_element(),
            Block::Bullet(spans) => list_row("\u{2022}".to_owned(), sid, spans),
            Block::Numbered(n, spans) => list_row(format!("{n}."), sid, spans),
            Block::Code(text) => code_block(text).into_any_element(),
        });
    }
    out.into_any_element()
}

fn list_row(marker: String, id: SharedString, spans: &[Span]) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .pl(px(4.))
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(theme::text_primary())
        .child(div().flex_none().min_w(px(14.)).text_color(theme::text_muted()).child(marker))
        .child(div().flex_1().min_w_0().child(spans_text(id, spans)))
        .into_any_element()
}

fn render_image(id: &str, src: &str, alt: Option<&str>, size: Size, st: &RenderState<'_>) -> AnyElement {
    let h = size_image_px(size);
    let w = h * 1.4;
    let frame = div()
        .id(SharedString::from(id.to_owned()))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .w(px(w))
        .h(px(h))
        .rounded(px(theme::r_item()))
        .bg(theme::ink_a(0.06))
        .border_1()
        .border_color(theme::card_border())
        .overflow_hidden();
    match st.pictures.picture(src, w, h) {
        Some(tex) => frame.child(img(tex).size_full().object_fit(ObjectFit::Cover)).into_any_element(),
        // While it loads (or when it cannot): the description, never the address.
        None => frame
            .px(px(8.))
            .child(icon(Icon::Image, px(18.), theme::text_muted()))
            .children(
                alt.filter(|a| !a.is_empty())
                    .map(|a| div().min_w_0().truncate().text_size(px(11.5)).text_color(theme::text_muted()).child(a.to_owned())),
            )
            .into_any_element(),
    }
}

/// A `video` node in a 16:9 box of `size` (a full-window one is the overlay's, see `dialog.rs`): its player, else black while it starts.
fn render_video(id: &str, size: Size, st: &RenderState<'_>) -> AnyElement {
    let w = match size {
        Size::Sm => 320.,
        Size::Md => 560.,
        Size::Lg => 840.,
    };
    div()
        .id(SharedString::from(format!("hui-video-{id}")))
        .w(px(w))
        .max_w_full()
        .h(px(w * 9. / 16.))
        .rounded(px(theme::r_item()))
        .overflow_hidden()
        .bg(gpui_kit::black())
        .children(st.videos.get(id).cloned())
        .into_any_element()
}
