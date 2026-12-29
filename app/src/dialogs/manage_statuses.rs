use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::appearance::{self, Rgb};
use heronite_data::models::CompletionStatus;
use heronite_data::status;
use heronite_i18n::{tr, trn};

use super::{colour_swatches, DialogCtx, DialogEvent};
use crate::icons::Icon;
use crate::theme;
use crate::ui::colour_picker::{ColourPicker, PickerEvent};
use crate::ui::controls::{button, button_sm, card_box, error_box, ButtonKind};
use crate::ui::dialog::{dialog_scrolled, DialogProps};
use crate::ui::fields::{input_box, new_input};
use crate::ui::tooltip;

struct Row {
    status: CompletionStatus,
    input: Entity<InputState>,
}

pub struct ManageStatusesDialog {
    ctx: DialogCtx,
    rows: Vec<Row>,
    picking: Option<String>,
    custom_picker: Option<Entity<ColourPicker>>,
    /// Unsaved `(status_id, #rrggbb)` while dragging in `custom_picker` (or awaiting retry after a failed save).
    preview: Option<(String, String)>,
    picker_bounds: Rc<Cell<Bounds<Pixels>>>,
    reveal_picker: bool,
    new_name: Entity<InputState>,
    error: Option<SharedString>,
    counts: HashMap<String, usize>,
    confirm: Option<String>,
    scroll: ScrollHandle,
}

impl EventEmitter<DialogEvent> for ManageStatusesDialog {}

fn count_after_delete(counts: &mut HashMap<String, usize>, id: &str, fallback: &str) {
    let moved = counts.remove(id).unwrap_or(0);
    *counts.entry(fallback.to_owned()).or_default() += moved;
}

fn start_rgb(st: &CompletionStatus) -> Rgb {
    status::status_color_of(st)
        .as_deref()
        .and_then(appearance::parse_hex)
        .or_else(|| appearance::parse_hex(status::FALLBACK_STATUS_COLOR))
        .unwrap_or((0xe5, 0xe7, 0xeb))
}

impl ManageStatusesDialog {
    pub fn new(ctx: DialogCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let new_name = new_input(window, cx, "", tr!("New status"));
        cx.subscribe_in(&new_name, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.add(window, cx);
            }
        })
        .detach();
        let statuses = ctx.lib.statuses.clone();
        let mut counts = HashMap::new();
        for g in &ctx.lib.games {
            *counts.entry(g.status_id.clone()).or_default() += 1;
        }
        let mut this = Self {
            ctx,
            rows: Vec::new(),
            picking: None,
            custom_picker: None,
            preview: None,
            picker_bounds: Rc::new(Cell::new(Bounds::default())),
            reveal_picker: false,
            new_name,
            error: None,
            counts,
            confirm: None,
            scroll: ScrollHandle::new(),
        };
        this.set_statuses(statuses, window, cx);
        this
    }

    /// Opens a status's colour swatches (and optionally the custom picker) for debug captures.
    pub fn debug_open_picker(&mut self, status_id: Option<&str>, custom: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = status_id
            .and_then(|wanted| self.rows.iter().find(|r| r.status.id == wanted).map(|r| r.status.id.clone()))
            .or_else(|| self.rows.first().map(|r| r.status.id.clone()))
        else {
            return;
        };
        if custom {
            self.toggle_custom_picker(id, window, cx);
        } else {
            self.toggle_picking(id, window, cx);
        }
    }

    fn set_statuses(&mut self, statuses: Vec<CompletionStatus>, window: &mut Window, cx: &mut Context<Self>) {
        self.rows = statuses
            .into_iter()
            .map(|status| {
                let input = new_input(window, cx, status::status_label(&status.name), "");
                let id = status.id.clone();
                cx.subscribe_in(&input, window, move |this, state, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        let name = state.read(cx).value().trim().to_string();
                        this.rename(&id, name, window, cx);
                    }
                })
                .detach();
                Row { status, input }
            })
            .collect();
    }

    fn sync_statuses(&mut self, statuses: Vec<CompletionStatus>, window: &mut Window, cx: &mut Context<Self>) {
        let same_order = self.rows.len() == statuses.len() && self.rows.iter().zip(&statuses).all(|(r, s)| r.status.id == s.id);
        if same_order {
            for (row, st) in self.rows.iter_mut().zip(statuses) {
                if row.status.name != st.name {
                    let typed = row.input.read(cx).value().trim().to_string();
                    let unchanged = typed == row.status.name || typed == status::status_label(&row.status.name);
                    if unchanged {
                        let next_label = status::status_label(&st.name).to_string();
                        row.input.update(cx, |s, cx| s.set_value(next_label, window, cx));
                    }
                }
                row.status = st;
            }
        } else {
            self.set_statuses(statuses, window, cx);
        }
    }

    fn apply(&mut self, result: anyhow::Result<Vec<CompletionStatus>>, window: &mut Window, cx: &mut Context<Self>) {
        match result {
            Ok(list) => {
                self.error = None;
                self.set_statuses(list, window, cx);
                cx.emit(DialogEvent::Changed);
            }
            Err(err) => self.error = Some(format!("{err:#}").into()),
        }
        cx.notify();
    }

    fn row_custom_colour(&self, row: &Row) -> Option<String> {
        if let Some((id, hex)) = &self.preview {
            if *id == row.status.id {
                return Some(hex.clone());
            }
        }
        status::custom_status_color(&row.status)
    }

    fn row_display_colour(&self, row: &Row) -> Rgba {
        self.row_custom_colour(row).as_deref().and_then(theme::parse_hex).unwrap_or_else(|| theme::status_color(&row.status.slug))
    }

    fn commit_colour(&mut self, id: &str, colour: Option<String>, close: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match status::set_status_color(&self.ctx.data_paths, id, colour.as_deref()) {
            Ok(list) => {
                self.error = None;
                self.preview = None;
                if close {
                    self.picking = None;
                    self.custom_picker = None;
                }
                self.sync_statuses(list, window, cx);
                cx.emit(DialogEvent::Changed);
                cx.notify();
                true
            }
            Err(err) => {
                self.error = Some(format!("{err:#}").into());
                if self.picking.is_some() {
                    self.reveal_picker = true;
                }
                cx.notify();
                false
            }
        }
    }

    fn preview_custom_colour(&mut self, id: &str, c: Rgb, cx: &mut Context<Self>) {
        self.preview = Some((id.to_owned(), appearance::hex(c)));
        cx.notify();
    }

    fn flush_pending_colour(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((id, hex)) = self.preview.clone() else { return true };
        self.commit_colour(&id, Some(hex), false, window, cx)
    }

    fn toggle_picking(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.flush_pending_colour(window, cx) {
            return;
        }
        self.error = None;
        self.custom_picker = None;
        if self.picking.as_ref() == Some(&id) {
            self.picking = None;
        } else {
            self.picking = Some(id);
            self.reveal_picker = true;
        }
        cx.notify();
    }

    fn toggle_custom_picker(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.flush_pending_colour(window, cx) {
            return;
        }
        self.error = None;
        if self.picking.as_ref() == Some(&id) && self.custom_picker.is_some() {
            self.custom_picker = None;
            cx.notify();
            return;
        }
        self.picking = Some(id.clone());
        let start = self
            .rows
            .iter()
            .find(|r| r.status.id == id)
            .map(|r| start_rgb(&r.status))
            .or_else(|| appearance::parse_hex(status::FALLBACK_STATUS_COLOR))
            .unwrap_or((0xe5, 0xe7, 0xeb));
        let picker = cx.new(|cx| ColourPicker::new(start, window, cx));
        let target_id = id;
        cx.subscribe_in(&picker, window, move |this, _, ev: &PickerEvent, window, cx| match *ev {
            PickerEvent::Change(c) => this.preview_custom_colour(&target_id, c, cx),
            PickerEvent::Commit(c) => {
                let hex = appearance::hex(c);
                this.preview = Some((target_id.clone(), hex.clone()));
                let _ = this.commit_colour(&target_id, Some(hex), false, window, cx);
            }
        })
        .detach();
        self.custom_picker = Some(picker);
        self.reveal_picker = true;
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.flush_pending_colour(window, cx) {
            return;
        }
        cx.emit(DialogEvent::Close);
    }

    fn rename(&mut self, id: &str, name: String, window: &mut Window, cx: &mut Context<Self>) {
        // Check against the pre-flush row so blurring an unedited input cannot overwrite a concurrent rename refreshed by flushing.
        let Some(before) = self.rows.iter().find(|r| r.status.id == id) else { return };
        if name.is_empty() || name == before.status.name || name == status::status_label(&before.status.name) {
            return;
        }
        if !self.flush_pending_colour(window, cx) {
            return;
        }
        let Some(row) = self.rows.iter().find(|r| r.status.id == id) else { return };
        if name == row.status.name || name == status::status_label(&row.status.name) {
            return;
        }
        let mut st = row.status.clone();
        st.name = name;
        let res = status::upsert_status(&self.ctx.data_paths, st);
        self.apply(res, window, cx);
    }

    fn move_row(&mut self, id: &str, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.flush_pending_colour(window, cx) {
            return;
        }
        let Some(index) = self.rows.iter().position(|r| r.status.id == id) else { return };
        let other = if up { index.checked_sub(1) } else { Some(index + 1) };
        let Some(other) = other.filter(|o| *o < self.rows.len()) else { return };
        let mut ids: Vec<String> = self.rows.iter().map(|r| r.status.id.clone()).collect();
        ids.swap(index, other);
        let res = status::reorder_statuses(&self.ctx.data_paths, &ids);
        self.apply(res, window, cx);
    }

    /// Esc, offered by the host before it closes the dialog: answers the
    /// question about removing a status, or closes an open colour picker.
    pub fn on_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.confirm.take().is_some() {
            cx.notify();
            return true;
        }
        if self.custom_picker.is_some() {
            if self.preview.is_some() && self.error.is_none() && !self.flush_pending_colour(window, cx) {
                return true;
            }
            self.preview = None;
            self.error = None;
            if let Some(picker) = self.custom_picker.take() {
                if picker.read(cx).is_focused(window, cx) {
                    window.blur(cx);
                }
            }
            cx.notify();
            return true;
        }
        if self.picking.take().is_some() {
            self.error = None;
            cx.notify();
            return true;
        }
        false
    }

    fn ask_delete(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.rows.len() > 1 {
            if !self.flush_pending_colour(window, cx) {
                return;
            }
            if self.picking.as_ref() == Some(&id) {
                self.picking = None;
                self.custom_picker = None;
            }
            self.confirm = Some(id);
            cx.notify();
        }
    }

    fn delete(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.flush_pending_colour(window, cx) {
            return;
        }
        self.confirm = None;
        if self.picking.as_ref() == Some(&id) {
            self.picking = None;
            self.custom_picker = None;
        }
        if self.rows.len() <= 1 {
            return;
        }
        let statuses: Vec<CompletionStatus> = self.rows.iter().map(|r| r.status.clone()).collect();
        let fallback = status::delete_fallback(&statuses, &id).map(|s| s.id.clone());
        let res = status::delete_status(&self.ctx.data_paths, &id);
        if let (Ok(list), Some(fallback)) = (&res, fallback) {
            if !list.iter().any(|s| s.id == id) {
                count_after_delete(&mut self.counts, &id, &fallback);
            }
        }
        self.apply(res, window, cx);
    }

    fn delete_question(&self, row: &Row) -> String {
        let name = status::status_label(&row.status.name);
        let games = self.counts.get(&row.status.id).copied().unwrap_or(0);
        let statuses: Vec<CompletionStatus> = self.rows.iter().map(|r| r.status.clone()).collect();
        let to = status::delete_fallback(&statuses, &row.status.id).map(|s| status::status_label(&s.name).to_string()).unwrap_or_default();
        if games == 0 {
            tr!("Remove “{name}”? No game is on it.", name)
        } else {
            trn!(games, "Remove “{name}”? Its {n} game moves to “{to}”.", "Remove “{name}”? Its {n} games move to “{to}”.", name, to)
        }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.flush_pending_colour(window, cx) {
            return;
        }
        let name = self.new_name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let current: Vec<CompletionStatus> = self.rows.iter().map(|r| r.status.clone()).collect();
        let st = status::new_custom_status(&name, &current);
        let res = status::upsert_status(&self.ctx.data_paths, st);
        self.new_name.update(cx, |s, cx| s.set_value("", window, cx));
        self.apply(res, window, cx);
    }

    fn scroll_picker_into_view(&mut self, cx: &mut Context<Self>) {
        if colour_swatches::reveal(&self.scroll, self.picker_bounds.get(), &mut self.reveal_picker) {
            cx.notify();
        }
    }

    fn render_swatches(&self, i: usize, row: &Row, cx: &mut Context<Self>) -> Div {
        let (pick_id, custom_id) = (row.status.id.clone(), row.status.id.clone());
        let strip = colour_swatches::strip(
            &format!("st-colour-{i}"),
            theme::status_color(&row.status.slug),
            self.row_custom_colour(row),
            self.custom_picker.is_some(),
            cx,
            move |this: &mut Self, colour, w, cx| {
                let _ = this.commit_colour(&pick_id, colour, true, w, cx);
            },
            move |this: &mut Self, w, cx| this.toggle_custom_picker(custom_id.clone(), w, cx),
        );
        let mut panel = colour_swatches::panel(self.picker_bounds.clone(), strip);
        if let Some(picker) = &self.custom_picker {
            let close_picker = button_sm(SharedString::from(format!("st-colour-{i}-done")), ButtonKind::Glass, tr!("Done")).on_click(
                cx.listener(|this, _, w, cx| {
                    if !this.flush_pending_colour(w, cx) {
                        return;
                    }
                    this.custom_picker = None;
                    cx.notify();
                }),
            );
            let mut actions = div().flex().items_center().gap(px(6.));
            if self.preview.is_some() && self.error.is_some() {
                actions = actions.child(
                    button_sm(SharedString::from(format!("st-colour-{i}-cancel")), ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.preview = None;
                            this.error = None;
                            this.custom_picker = None;
                            cx.notify();
                        },
                    )),
                );
            }
            actions = actions.child(close_picker);
            panel = panel.child(colour_swatches::picker_row(picker, actions));
        }
        if let Some(err) = self.error.clone() {
            panel = panel.child(div().pl(px(34.)).pb(px(4.)).child(error_box(err)));
        }
        panel
    }
}

fn field(input: &Entity<InputState>) -> Div {
    div().flex_1().min_w_0().child(input_box(input, false))
}

fn icon_btn(id: impl Into<ElementId>, ic: Icon, enabled: bool) -> Stateful<Div> {
    crate::pages::icon_action(id, ic, enabled)
}

impl Render for ManageStatusesDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.rows.len();
        let mut list = div().flex().flex_col().gap(px(6.));
        for (i, row) in self.rows.iter().enumerate() {
            let id = row.status.id.clone();
            let colour = self.row_display_colour(row);
            let dot_circle = || div().size(px(12.)).rounded_full().bg(colour).border_1().border_color(theme::ink_a(0.18));
            if self.confirm.as_ref() == Some(&id) {
                let dot = div().flex().flex_none().items_center().justify_center().size(px(26.)).child(dot_circle());
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_h(px(40.))
                        .child(dot)
                        .child(div().flex_1().min_w_0().text_size(px(13.5)).child(self.delete_question(row)))
                        .child(button_sm(SharedString::from(format!("st-del-no-{i}")), ButtonKind::Ghost, tr!("Cancel")).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.confirm = None;
                                cx.notify();
                            }),
                        ))
                        .child(
                            button_sm(SharedString::from(format!("st-del-yes-{i}")), ButtonKind::Danger, tr!("Remove"))
                                .on_click(cx.listener(move |this, _, w, cx| this.delete(id.clone(), w, cx))),
                        ),
                );
                continue;
            }
            let picking = self.picking.as_ref() == Some(&id);
            let pick_id = id.clone();
            let dot = div()
                .id(SharedString::from(format!("st-colour-{i}")))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(theme::ink_a(0.1)))
                .when(picking, |s| s.bg(theme::ink_a(0.1)))
                .child(dot_circle())
                .tooltip(tooltip(tr!("Colour")))
                .on_click(cx.listener(move |this, _, w, cx| this.toggle_picking(pick_id.clone(), w, cx)));
            let up_id = id.clone();
            let down_id = id.clone();
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(dot)
                    .child(field(&row.input))
                    .child(
                        icon_btn(SharedString::from(format!("st-up-{i}")), Icon::ArrowUpward, i > 0)
                            .on_click(cx.listener(move |this, _, w, cx| this.move_row(&up_id, true, w, cx))),
                    )
                    .child(
                        icon_btn(SharedString::from(format!("st-down-{i}")), Icon::ArrowDownward, i + 1 < n)
                            .on_click(cx.listener(move |this, _, w, cx| this.move_row(&down_id, false, w, cx))),
                    )
                    .child(
                        icon_btn(SharedString::from(format!("st-del-{i}")), Icon::DeleteOutline, n > 1)
                            .on_click(cx.listener(move |this, _, w, cx| this.ask_delete(id.clone(), w, cx))),
                    ),
            );
            if picking {
                list = list.child(self.render_swatches(i, row, cx));
            }
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(card_box().py(px(10.)).child(list))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(field(&self.new_name))
                    .child(button("st-add", ButtonKind::Glass, tr!("Add")).on_click(cx.listener(|this, _, w, cx| this.add(w, cx)))),
            )
            .children(self.picking.is_none().then(|| self.error.clone()).flatten().map(error_box));
        let footer =
            button("st-close", ButtonKind::Glass, tr!("Done")).on_click(cx.listener(|this, _, w, cx| this.close(w, cx))).into_any_element();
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
            DialogProps::new("manage-statuses", Icon::Flag, tr!("Manage statuses"), 520.)
                .lead(tr!("Rename, reorder, or remove statuses. Games on a removed status move to another one.")),
            &self.scroll,
            body.into_any_element(),
            Some(footer),
            move |w, cx| {
                entity.update(cx, |this, cx| this.close(w, cx)).ok();
            },
        )
    }
}
