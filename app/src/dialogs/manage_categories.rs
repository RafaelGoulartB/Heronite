use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::{self, Rgb};
use heronite_data::categories::{self, Categories};
use heronite_data::ui_state::CategoryLook;
use heronite_i18n::{tr, trn};

use super::{DialogCtx, DialogEvent};
use crate::collection::category_badges::colour_of;
use crate::icons::Icon;
use crate::theme;
use crate::ui::colour_picker::{ColourPicker, PickerEvent};
use crate::ui::controls::{button, button_sm, caption, card_box, error_box, ButtonKind};
use crate::ui::dialog::{dialog_scrolled, DialogProps};
use crate::ui::fields::input_box;
use crate::ui::{icon, tooltip};

struct Row {
    name: String,
    games: usize,
    input: Entity<InputState>,
}

/// A smart category as the manager lists it.
#[derive(Clone, Debug)]
pub struct SmartRow {
    pub id: String,
    pub name: String,
    pub colour: Rgba,
    pub pinned: bool,
    /// Games of the library in it.
    pub games: usize,
}

/// What the manager shows besides the manual categories themselves.
#[derive(Clone, Debug, Default)]
pub struct Looks {
    /// Colour and pin of the manual categories, by name.
    pub manual: BTreeMap<String, CategoryLook>,
    pub smart: Vec<SmartRow>,
}

/// A change the Collection makes for the dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CategoryAction {
    Colour { name: String, colour: Option<String> },
    Pin { smart: bool, key: String, pinned: bool },
    EditSmart(Option<String>),
    Removed(String),
}

impl EventEmitter<CategoryAction> for ManageCategoriesDialog {}

pub struct ManageCategoriesDialog {
    ctx: DialogCtx,
    rows: Vec<Row>,
    looks: Looks,
    picking: Option<String>,
    custom_picker: Option<Entity<ColourPicker>>,
    /// Unsaved `(category_name, #rrggbb)` while dragging in `custom_picker`.
    preview: Option<(String, String)>,
    picker_bounds: Rc<Cell<Bounds<Pixels>>>,
    reveal_picker: bool,
    new_name: Entity<InputState>,
    error: Option<SharedString>,
    confirm: Option<String>,
    merge: Option<(String, String)>,
    scroll: ScrollHandle,
}

impl EventEmitter<DialogEvent> for ManageCategoriesDialog {}

/// A category was renamed (or merged into another): the Collection follows
/// it in the filters and saved views that name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryRenamed {
    pub from: String,
    pub to: String,
}

impl EventEmitter<CategoryRenamed> for ManageCategoriesDialog {}

fn bounds_probe(cell: Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
    canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().size_full()
}

fn rgba_to_rgb(c: Rgba) -> Rgb {
    let ch = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    (ch(c.r), ch(c.g), ch(c.b))
}

fn text_input(window: &mut Window, cx: &mut App, value: &str, placeholder: &str) -> Entity<InputState> {
    let value = value.to_string();
    let placeholder = placeholder.to_string();
    cx.new(|cx| {
        let mut s = InputState::new(window, cx);
        s.set_placeholder(placeholder, window, cx);
        s.set_value(value, window, cx);
        s
    })
}

impl ManageCategoriesDialog {
    pub fn new(ctx: DialogCtx, looks: Looks, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let new_name = text_input(window, cx, "", tr!("New category"));
        cx.subscribe_in(&new_name, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.add(window, cx);
            }
        })
        .detach();
        let mut this = Self {
            ctx,
            rows: Vec::new(),
            looks,
            picking: None,
            custom_picker: None,
            preview: None,
            picker_bounds: Rc::new(Cell::new(Bounds::default())),
            reveal_picker: false,
            new_name,
            error: None,
            confirm: None,
            merge: None,
            scroll: ScrollHandle::new(),
        };
        this.load(window, cx);
        // With none yet, the name of the first is what there is to type.
        if this.rows.is_empty() && this.looks.smart.is_empty() {
            this.new_name.update(cx, |s, cx| s.focus(window, cx));
        }
        this
    }

    /// Opens a category's colour swatches (and optionally the custom picker) for debug captures.
    pub fn debug_open_picker(&mut self, name: Option<&str>, custom: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = name
            .and_then(|wanted| self.rows.iter().find(|r| r.name == wanted).map(|r| r.name.clone()))
            .or_else(|| self.rows.first().map(|r| r.name.clone()))
        else {
            return;
        };
        if custom {
            self.toggle_custom_picker(target, window, cx);
        } else {
            self.toggle_picking(target, cx);
        }
    }

    fn start_rgb(&self, idx: usize, name: &str) -> Rgb {
        self.row_custom_colour(name).as_deref().and_then(appearance::parse_hex).unwrap_or_else(|| rgba_to_rgb(colour_of(idx)))
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cats = Categories::load(&self.ctx.data_paths);
        let lib = self.ctx.lib.clone();
        self.rows = cats
            .names()
            .map(|name| {
                let games = lib.games.iter().filter(|g| cats.contains(name, &g.runner, &g.app_name)).count();
                let input = text_input(window, cx, name, "");
                let old = name.to_string();
                cx.subscribe_in(&input, window, move |this, state, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        let new = state.read(cx).value().trim().to_string();
                        this.rename(&old, new, window, cx);
                    }
                })
                .detach();
                Row { name: name.to_string(), games, input }
            })
            .collect();
        if let Some(picking) = self.picking.clone() {
            if let Some(idx) = self.rows.iter().position(|r| r.name == picking) {
                if let Some(picker) = self.custom_picker.clone() {
                    let c = self.start_rgb(idx, &picking);
                    picker.update(cx, |p, cx| p.set(c, window, cx));
                }
            } else {
                self.picking = None;
                self.custom_picker = None;
                self.preview = None;
            }
        }
    }

    fn apply(&mut self, result: anyhow::Result<()>, window: &mut Window, cx: &mut Context<Self>) {
        match result {
            Ok(()) => {
                self.error = None;
                self.load(window, cx);
                cx.emit(DialogEvent::Changed);
            }
            Err(err) => self.error = Some(format!("{err:#}").into()),
        }
        cx.notify();
    }

    fn rename(&mut self, old: &str, new: String, window: &mut Window, cx: &mut Context<Self>) {
        if new.is_empty() || new == old {
            return;
        }
        self.flush_pending_colour(cx);
        // Another category has that name: the two would become one. Ask.
        if self.rows.iter().any(|r| r.name == new) {
            self.confirm = None;
            self.merge = Some((old.to_owned(), new));
            cx.notify();
            return;
        }
        self.do_rename(old, new, window, cx);
    }

    fn do_rename(&mut self, old: &str, new: String, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_colour(cx);
        self.merge = None;
        let res = categories::rename_category(&self.ctx.data_paths, old, &new);
        if res.is_ok() {
            if self.picking.as_deref() == Some(old) {
                self.picking = None;
                self.custom_picker = None;
            }
            if let Some(look) = self.looks.manual.remove(old) {
                match self.looks.manual.get_mut(&new) {
                    Some(into) => {
                        into.pinned |= look.pinned;
                        if into.colour.is_none() {
                            into.colour = look.colour;
                        }
                    }
                    None => {
                        self.looks.manual.insert(new.clone(), look);
                    }
                }
            }
            cx.emit(CategoryRenamed { from: old.to_owned(), to: new });
        }
        self.apply(res, window, cx);
    }

    /// Esc, offered by the host before it closes the dialog: answers the
    /// question about removing or merging a category (no), or closes an open colour picker.
    pub fn on_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.merge.is_some() {
            self.cancel_merge(window, cx);
            return true;
        }
        if self.confirm.take().is_some() {
            cx.notify();
            return true;
        }
        if let Some(picker) = self.custom_picker.take() {
            self.flush_pending_colour(cx);
            if picker.read(cx).is_focused(window, cx) {
                window.blur(cx);
            }
            cx.notify();
            return true;
        }
        if self.picking.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }

    fn cancel_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((from, _)) = self.merge.take() else { return };
        if let Some(row) = self.rows.iter().find(|r| r.name == from) {
            row.input.update(cx, |s, cx| s.set_value(from.clone(), window, cx));
        }
        cx.notify();
    }

    fn delete(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_colour(cx);
        self.confirm = None;
        if self.picking.as_ref() == Some(&name) {
            self.picking = None;
            self.custom_picker = None;
        }
        let res = categories::remove_category(&self.ctx.data_paths, &name);
        if res.is_ok() {
            self.looks.manual.remove(&name);
            cx.emit(CategoryAction::Removed(name.clone()));
        }
        self.apply(res, window, cx);
    }

    fn set_colour(&mut self, name: String, colour: Option<String>, close: bool, cx: &mut Context<Self>) {
        self.preview = None;
        if close {
            self.picking = None;
            self.custom_picker = None;
        }
        let mut look = self.looks.manual.remove(&name).unwrap_or_default();
        look.colour = colour.clone();
        if !look.is_plain() {
            self.looks.manual.insert(name.clone(), look);
        }
        cx.emit(CategoryAction::Colour { name, colour });
        cx.notify();
    }

    fn preview_custom_colour(&mut self, name: &str, c: Rgb, cx: &mut Context<Self>) {
        self.preview = Some((name.to_owned(), appearance::hex(c)));
        cx.notify();
    }

    fn flush_pending_colour(&mut self, cx: &mut Context<Self>) {
        let Some((name, hex)) = self.preview.take() else { return };
        self.set_colour(name, Some(hex), false, cx);
    }

    fn toggle_picking(&mut self, name: String, cx: &mut Context<Self>) {
        self.flush_pending_colour(cx);
        self.custom_picker = None;
        if self.picking.as_ref() == Some(&name) {
            self.picking = None;
        } else {
            self.picking = Some(name);
            self.reveal_picker = true;
        }
        cx.notify();
    }

    fn toggle_custom_picker(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_colour(cx);
        if self.picking.as_ref() == Some(&name) && self.custom_picker.is_some() {
            self.custom_picker = None;
            cx.notify();
            return;
        }
        self.picking = Some(name.clone());
        let idx = self.rows.iter().position(|r| r.name == name).unwrap_or(0);
        let start = self.start_rgb(idx, &name);
        let picker = cx.new(|cx| ColourPicker::new(start, window, cx));
        let target_name = name;
        cx.subscribe(&picker, move |this, _, ev: &PickerEvent, cx| match *ev {
            PickerEvent::Change(c) => this.preview_custom_colour(&target_name, c, cx),
            PickerEvent::Commit(c) => this.set_colour(target_name.clone(), Some(appearance::hex(c)), false, cx),
        })
        .detach();
        self.custom_picker = Some(picker);
        self.reveal_picker = true;
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.flush_pending_colour(cx);
        cx.emit(DialogEvent::Close);
    }

    fn set_manual_pinned(&mut self, name: String, pinned: bool, cx: &mut Context<Self>) {
        let mut look = self.looks.manual.remove(&name).unwrap_or_default();
        look.pinned = pinned;
        if !look.is_plain() {
            self.looks.manual.insert(name.clone(), look);
        }
        cx.emit(CategoryAction::Pin { smart: false, key: name, pinned });
        cx.notify();
    }

    fn set_smart_pinned(&mut self, id: String, pinned: bool, cx: &mut Context<Self>) {
        if let Some(row) = self.looks.smart.iter_mut().find(|r| r.id == id) {
            row.pinned = pinned;
        }
        cx.emit(CategoryAction::Pin { smart: true, key: id, pinned });
        cx.notify();
    }

    fn row_custom_colour(&self, name: &str) -> Option<String> {
        if let Some((preview_name, hex)) = &self.preview {
            if preview_name == name {
                return Some(hex.clone());
            }
        }
        self.looks.manual.get(name).and_then(|l| l.colour.clone())
    }

    fn colour_of(&self, i: usize, name: &str) -> Rgba {
        self.row_custom_colour(name).as_deref().and_then(theme::parse_hex).unwrap_or_else(|| colour_of(i))
    }

    fn scroll_picker_into_view(&mut self, cx: &mut Context<Self>) {
        let vp = self.scroll.bounds();
        let panel = self.picker_bounds.get();
        if vp.size.height <= px(0.) || panel.size.height <= px(0.) {
            cx.notify();
            return;
        }
        self.reveal_picker = false;
        let pad = px(8.);
        let at = self.scroll.offset();
        let next_y = if panel.bottom() + pad > vp.bottom() {
            at.y - (panel.bottom() + pad - vp.bottom())
        } else if panel.top() - pad < vp.top() {
            at.y + (vp.top() - (panel.top() - pad))
        } else {
            return;
        };
        self.scroll.set_offset(point(at.x, next_y.min(px(0.))));
        cx.notify();
    }

    fn render_swatches(&self, i: usize, name: &str, cx: &mut Context<Self>) -> Div {
        let current = self.row_custom_colour(name);
        let swatch = |id: SharedString, fill: Rgba, colour: Option<String>, on: bool| {
            let name = name.to_owned();
            div()
                .id(id)
                .flex_none()
                .size(px(20.))
                .rounded_full()
                .bg(fill)
                .cursor_pointer()
                .when(on, |d| d.border_2().border_color(theme::text_bright()))
                .when(!on, |d| d.border_1().border_color(theme::ink_a(0.18)))
                .on_click(cx.listener(move |this, _, _, cx| this.set_colour(name.clone(), colour.clone(), true, cx)))
        };
        let own_fill =
            current.as_deref().filter(|cur| !theme::GROUP_COLOURS.iter().any(|p| p.eq_ignore_ascii_case(cur))).and_then(theme::parse_hex);
        let custom_open = self.custom_picker.is_some();
        let custom_name = name.to_owned();
        let custom_btn = div()
            .id(SharedString::from(format!("cat-colour-{i}-custom")))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(20.))
            .rounded_full()
            .bg(own_fill.map(Hsla::from).unwrap_or_else(|| theme::ink_a(if custom_open { 0.16 } else { 0.1 })))
            .cursor_pointer()
            .when(own_fill.is_some(), |d| d.border_2().border_color(theme::text_bright()))
            .when(own_fill.is_none() && custom_open, |d| d.border_2().border_color(theme::accent()))
            .when(own_fill.is_none() && !custom_open, |d| d.border_1().border_color(theme::ink_a(0.18)))
            .when(own_fill.is_none(), |d| d.hover(|s| s.bg(theme::ink_a(0.16))).child(icon(Icon::Palette, px(12.), theme::text_primary())))
            .tooltip(tooltip(tr!("Your own colour")))
            .on_click(cx.listener(move |this, _, w, cx| this.toggle_custom_picker(custom_name.clone(), w, cx)));

        let strip = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .pl(px(34.))
            .pb(px(4.))
            .child(
                swatch(format!("cat-colour-{i}-default").into(), colour_of(i), None, current.is_none())
                    .tooltip(tooltip(tr!("Default colour"))),
            )
            .children(theme::GROUP_COLOURS.iter().enumerate().map(|(k, c)| {
                let fill = theme::parse_hex(c).unwrap_or_else(theme::accent);
                swatch(
                    format!("cat-colour-{i}-{k}").into(),
                    fill,
                    Some((*c).to_owned()),
                    current.as_deref().is_some_and(|cur| cur.eq_ignore_ascii_case(c)),
                )
            }))
            .child(div().w(px(1.)).h(px(16.)).mx(px(2.)).bg(theme::ink_a(0.12)))
            .child(custom_btn);

        let mut panel = div().relative().flex().flex_col().gap(px(4.)).child(bounds_probe(self.picker_bounds.clone())).child(strip);
        if let Some(picker) = &self.custom_picker {
            let close_picker = button_sm(SharedString::from(format!("cat-colour-{i}-done")), ButtonKind::Glass, tr!("Done")).on_click(
                cx.listener(|this, _, _, cx| {
                    this.flush_pending_colour(cx);
                    this.custom_picker = None;
                    cx.notify();
                }),
            );
            panel = panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap(px(10.))
                    .pl(px(34.))
                    .pt(px(4.))
                    .pb(px(6.))
                    .child(div().flex_1().min_w(px(220.)).max_w(px(300.)).child(picker.clone()))
                    .child(close_picker),
            );
        }
        panel
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_colour(cx);
        let name = self.new_name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let res = categories::add_category(&self.ctx.data_paths, &name);
        self.new_name.update(cx, |s, cx| s.set_value("", window, cx));
        self.apply(res, window, cx);
    }
}

impl Render for ManageCategoriesDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap(px(6.));
        if self.rows.is_empty() {
            list = list.child(div().text_size(px(13.)).text_color(theme::text_muted()).child(tr!("No categories yet.")));
        }
        for (i, row) in self.rows.iter().enumerate() {
            let name = row.name.clone();
            if let Some((from, into)) = self.merge.clone().filter(|(from, _)| *from == name) {
                let question = if row.games == 0 {
                    tr!("“{into}” already exists. Merge “{from}” into it?", into = into.as_str(), from = from.as_str())
                } else {
                    trn!(
                        row.games,
                        "“{into}” already exists. Merge “{from}” into it? Its {n} game joins “{into}”.",
                        "“{into}” already exists. Merge “{from}” into it? Its {n} games join “{into}”.",
                        into = into.as_str(),
                        from = from.as_str()
                    )
                };
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_h(px(40.))
                        .child(div().flex_1().min_w_0().text_size(px(13.5)).child(question))
                        .child(
                            button_sm(SharedString::from(format!("cat-merge-no-{i}")), ButtonKind::Ghost, tr!("Cancel"))
                                .on_click(cx.listener(|this, _, w, cx| this.cancel_merge(w, cx))),
                        )
                        .child(
                            button_sm(SharedString::from(format!("cat-merge-yes-{i}")), ButtonKind::Danger, tr!("Merge"))
                                .on_click(cx.listener(move |this, _, w, cx| this.do_rename(&from, into.clone(), w, cx))),
                        ),
                );
                continue;
            }
            if self.confirm.as_ref() == Some(&name) {
                let question = if row.games == 0 {
                    tr!("Remove the category “{name}”?", name = name.as_str())
                } else {
                    trn!(
                        row.games,
                        "Remove the category “{name}”? Its {n} game stays in your library.",
                        "Remove the category “{name}”? Its {n} games stay in your library.",
                        name = name.as_str()
                    )
                };
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_h(px(40.))
                        .child(div().flex_1().min_w_0().text_size(px(13.5)).child(question))
                        .child(button_sm(SharedString::from(format!("cat-del-no-{i}")), ButtonKind::Ghost, tr!("Cancel")).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.confirm = None;
                                cx.notify();
                            }),
                        ))
                        .child(
                            button_sm(SharedString::from(format!("cat-del-yes-{i}")), ButtonKind::Danger, tr!("Remove"))
                                .on_click(cx.listener(move |this, _, w, cx| this.delete(name.clone(), w, cx))),
                        ),
                );
                continue;
            }
            let pinned = self.looks.manual.get(&name).is_some_and(|l| l.pinned);
            let picking = self.picking.as_ref() == Some(&name);
            let (pick_name, pin_name) = (name.clone(), name.clone());
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id(SharedString::from(format!("cat-colour-{i}")))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(26.))
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::ink_a(0.1)))
                            .when(picking, |s| s.bg(theme::ink_a(0.1)))
                            .child(
                                div().size(px(12.)).rounded_full().bg(self.colour_of(i, &name)).border_1().border_color(theme::ink_a(0.18)),
                            )
                            .tooltip(tooltip(tr!("Colour")))
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_picking(pick_name.clone(), cx))),
                    )
                    .child(div().flex_1().min_w_0().child(input_box(&row.input, false)))
                    .child(games_label(row.games))
                    .child(
                        pin_button(SharedString::from(format!("cat-pin-{i}")), pinned)
                            .on_click(cx.listener(move |this, _, _, cx| this.set_manual_pinned(pin_name.clone(), !pinned, cx))),
                    )
                    .child(crate::pages::icon_action(SharedString::from(format!("cat-del-{i}")), Icon::DeleteOutline, true).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.flush_pending_colour(cx);
                            if this.picking.as_ref() == Some(&name) {
                                this.picking = None;
                                this.custom_picker = None;
                            }
                            this.confirm = Some(name.clone());
                            cx.notify();
                        }),
                    )),
            );
            if picking {
                list = list.child(self.render_swatches(i, &row.name, cx));
            }
        }
        let mut smart = div().flex().flex_col().gap(px(6.));
        if self.looks.smart.is_empty() {
            smart = smart.child(
                div()
                    .text_size(px(13.))
                    .text_color(theme::text_muted())
                    .child(tr!("A smart category keeps itself up to date: games join and leave it as they match its rules.")),
            );
        }
        for (i, row) in self.looks.smart.iter().enumerate() {
            let (pin_id, edit_id, pinned) = (row.id.clone(), row.id.clone(), row.pinned);
            smart = smart.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_h(px(36.))
                    .child(div().flex().flex_none().justify_center().w(px(26.)).child(icon(Icon::AutoAwesome, px(15.), row.colour)))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(14.)).text_color(theme::text_primary()).child(row.name.clone()))
                    .child(games_label(row.games))
                    .child(
                        pin_button(SharedString::from(format!("cat-smart-pin-{i}")), pinned)
                            .on_click(cx.listener(move |this, _, _, cx| this.set_smart_pinned(pin_id.clone(), !pinned, cx))),
                    )
                    .child(
                        crate::pages::icon_action(SharedString::from(format!("cat-smart-edit-{i}")), Icon::Edit, true)
                            .tooltip(tooltip(tr!("Edit rules")))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(CategoryAction::EditSmart(Some(edit_id.clone()))))),
                    ),
            );
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(caption(tr!("Manual categories")).mt_0())
            .when(!self.rows.is_empty(), |d| d.child(card_box().py(px(10.)).mb(px(10.)).child(list)))
            .child(
                div().flex().items_center().gap(px(8.)).child(div().flex_1().min_w_0().child(input_box(&self.new_name, false))).child(
                    button("cat-add", ButtonKind::Glass, tr!("New category")).on_click(cx.listener(|this, _, w, cx| this.add(w, cx))),
                ),
            )
            .children(self.error.clone().map(error_box))
            .child(caption(tr!("Smart categories")).mt(px(20.)))
            .child(smart)
            .child(
                div().flex().mt(px(10.)).child(
                    button("cat-new-smart", ButtonKind::Glass, tr!("New smart category…"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(CategoryAction::EditSmart(None)))),
                ),
            );
        let footer =
            button("cat-close", ButtonKind::Glass, tr!("Done")).on_click(cx.listener(|this, _, _, cx| this.close(cx))).into_any_element();
        // The body's size is known only after it is laid out: draw once more
        // so the scrollbar shows from the start.
        if self.scroll.bounds().size.height <= px(0.) {
            let view = cx.entity_id();
            cx.defer(move |cx| cx.notify(view));
        }
        if self.reveal_picker && self.picking.is_some() {
            let entity = cx.entity().downgrade();
            cx.defer(move |cx| {
                entity.update(cx, |this, cx| this.scroll_picker_into_view(cx)).ok();
            });
        }
        let entity = cx.entity().downgrade();
        dialog_scrolled(
            DialogProps::new("manage-categories", Icon::Label, tr!("Manage categories"), 560.).lead(tr!(
                "Sort games your own way. You put games in a manual category; a smart category gathers the games that match its rules. A game can be in several, and removing a category keeps its games."
            )),
            &self.scroll,
            body.into_any_element(),
            Some(footer),
            move |_, cx| {
                entity.update(cx, |this, cx| this.close(cx)).ok();
            },
        )
    }
}

fn games_label(n: usize) -> Div {
    div().flex_none().w(px(64.)).text_size(px(12.)).text_color(theme::text_muted()).child(trn!(n, "{n} game", "{n} games"))
}

fn pin_button(id: SharedString, pinned: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(32.))
        .rounded_full()
        .bg(theme::ink_a(0.08))
        .cursor_pointer()
        .hover(|s| s.bg(theme::ink_a(0.14)))
        .child(if pinned {
            icon(Icon::PushPin, px(16.), theme::accent())
        } else {
            icon(Icon::PushPinOutlined, px(16.), theme::text_muted())
        })
        .tooltip(tooltip(if pinned { tr!("Unpin from the header") } else { tr!("Pin to the header") }))
}
