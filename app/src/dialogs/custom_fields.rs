//! "Custom fields": the user's own fields, one list for every game. Opened
//! from a game's page it also has what that game has in each; elsewhere the
//! values are filled in from the game's settings.

use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::custom_fields::{self, CustomField, CustomFields};
use heronite_data::DataPaths;
use heronite_i18n::{tr, trn};

use super::{DialogCtx, DialogEvent};
use crate::icons::Icon;
use crate::pages::icon_action;
use crate::ui::controls::{button, button_sm, card_box, error_box, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::{field_label, input_box, new_input, TagEvent, TagField};
use crate::ui::heading::empty_state;

/// The wait before a value typed is saved.
const SAVE_DELAY: Duration = Duration::from_millis(700);

/// The game whose values the dialog also edits.
pub struct OfGame {
    pub key: SharedString,
    pub title: SharedString,
}

struct Row {
    field: CustomField,
    input: Entity<InputState>,
    /// What the game has in it (none without a game).
    value: Option<Entity<TagField>>,
    /// The last name sent to be saved, until every write ends.
    sent: Option<String>,
}

pub struct CustomFieldsDialog {
    ctx: DialogCtx,
    game: Option<OfGame>,
    save_timer: Option<Task<()>>,
    /// The last write asked for: each waits for the one before it.
    last: Option<Task<()>>,
    /// Writes that did not end yet.
    writing: usize,
    /// It closes once everything is written.
    closing: bool,
    /// Closing found that a value could not be saved: asked again, it closes.
    gave_up: bool,
    fields: CustomFields,
    rows: Vec<Row>,
    new_name: Entity<InputState>,
    error: Option<SharedString>,
    /// The field "Remove" was pressed on.
    confirm: Option<String>,
}

impl Row {
    /// Its name once what was sent is saved.
    fn name(&self) -> &str {
        self.sent.as_deref().unwrap_or(&self.field.name)
    }
}

impl EventEmitter<DialogEvent> for CustomFieldsDialog {}

impl CustomFieldsDialog {
    pub fn new(ctx: DialogCtx, game: Option<OfGame>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let new_name = new_input(window, cx, "", tr!("New field, like Game engine or Price paid"));
        cx.subscribe_in(&new_name, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.add(window, cx);
            }
        })
        .detach();
        let fields = CustomFields::load(&ctx.data_paths);
        let mut this = Self {
            ctx,
            game,
            save_timer: None,
            last: None,
            writing: 0,
            closing: false,
            gave_up: false,
            fields: CustomFields::default(),
            rows: Vec::new(),
            new_name,
            error: None,
            confirm: None,
        };
        this.set_fields(fields, window, cx);
        // A game with something left to fill in starts there.
        match this.rows.iter().filter_map(|r| r.value.clone()).find(|v| v.read(cx).values().is_empty()) {
            Some(value) => value.update(cx, |v, cx| v.focus(window, cx)),
            None => this.new_name.update(cx, |s, cx| s.focus(window, cx)),
        }
        this.debug_edit(window, cx);
        this
    }

    /// `HERONITE_DEBUG_CUSTOM_FIELD=<name>=<value>`: adds that field as if typed,
    /// with that value for the game (use a copy of the data folder).
    fn debug_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spec) = crate::env::value("HERONITE_DEBUG_CUSTOM_FIELD") else { return };
        let (name, value) = spec.split_once('=').map(|(n, v)| (n.to_owned(), v.to_owned())).unwrap_or((spec, String::new()));
        cx.spawn_in(window, async move |this, cx| {
            // The host listens once the dialog is open.
            cx.background_executor().timer(SAVE_DELAY).await;
            this.update_in(cx, |this, window, cx| {
                this.new_name.update(cx, |s, cx| s.set_value(name, window, cx));
                this.add(window, cx);
            })
            .ok();
            cx.background_executor().timer(SAVE_DELAY).await;
            this.update_in(cx, |this, _, cx| {
                if let Some(field) = this.rows.last().and_then(|r| r.value.clone()) {
                    field.update(cx, |f, cx| f.set_values(vec![value], cx));
                }
            })
            .ok();
        })
        .detach();
    }

    /// The fields as last saved.
    pub fn fields(&self) -> &CustomFields {
        &self.fields
    }

    fn set_fields(&mut self, fields: CustomFields, window: &mut Window, cx: &mut Context<Self>) {
        // The rows that stay keep their input, and the keyboard with it.
        let mut old = std::mem::take(&mut self.rows);
        for field in &fields.fields {
            let row = match old.iter().position(|r| r.field.id == field.id) {
                Some(at) => {
                    let mut row = old.swap_remove(at);
                    // The file is behind while other writes wait.
                    if self.writing == 0 {
                        let shown = row.input.read(cx).value();
                        // Typed since: that stays, to be saved in its turn.
                        if shown.trim() == row.name() && shown.as_ref() != field.name {
                            row.input.update(cx, |s, cx| s.set_value(field.name.clone(), window, cx));
                        }
                        row.sent = None;
                    }
                    Row { field: field.clone(), ..row }
                }
                None => self.new_row(field, &fields, window, cx),
            };
            self.rows.push(row);
        }
        self.fields = fields;
    }

    fn new_row(&self, field: &CustomField, fields: &CustomFields, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let input = new_input(window, cx, &field.name, "");
        let id = field.id.clone();
        cx.subscribe_in(&input, window, move |this, state, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                let name = state.read(cx).value().trim().to_string();
                this.rename(&id, name, window, cx);
            }
        })
        .detach();
        let value = self.game.as_ref().map(|game| {
            let own = fields.value(&game.key, &field.id).to_owned();
            let known = fields.known_values(&field.id, |game| self.ctx.lib.get(game).is_some());
            let value = cx.new(|cx| {
                TagField::new(&format!("cf-value-{}", field.id), &field.name, false, known, vec![own], window, cx).bare(
                    tr!("Type a value"),
                    window,
                    cx,
                )
            });
            cx.subscribe_in(&value, window, |this, _, _: &TagEvent, window, cx| this.schedule_save(window, cx)).detach();
            value
        });
        Row { field: field.clone(), input, value, sent: None }
    }

    fn schedule_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.gave_up = false;
        self.save_timer = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            this.update_in(cx, |this, window, cx| this.save_values(window, cx)).ok();
        }));
    }

    /// Runs `work` on the file off the UI thread, after the writes asked for
    /// before it, and `done` with its fields in place and whether it worked.
    fn write(
        &mut self,
        work: impl FnOnce(&DataPaths) -> anyhow::Result<CustomFields> + Send + 'static,
        done: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.writing += 1;
        let (paths, before) = (self.ctx.data_paths.clone(), self.last.take());
        self.last = Some(cx.spawn_in(window, async move |this, cx| {
            if let Some(before) = before {
                before.await;
            }
            let result = cx.background_spawn(async move { work(&paths) }).await;
            this.update_in(cx, |this, window, cx| {
                this.writing -= 1;
                match result {
                    Ok(fields) => {
                        (this.error, this.gave_up) = (None, false);
                        this.set_fields(fields, window, cx);
                        done(this, true, window, cx);
                        cx.emit(DialogEvent::Changed);
                    }
                    Err(err) => {
                        this.error = Some(format!("{err:#}").into());
                        this.gave_up = std::mem::take(&mut this.closing);
                        done(this, false, window, cx);
                    }
                }
                if this.closing {
                    this.close(window, cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Saves what is typed for the game and is not saved yet. False when there is nothing to.
    fn save_values(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.save_timer = None;
        let Some(key) = self.game.as_ref().map(|g| g.key.clone()) else { return false };
        let changed: Vec<(String, String)> = self
            .rows
            .iter()
            .filter_map(|r| Some((r.field.id.clone(), custom_fields::tidy(&r.value.as_ref()?.read(cx).value()))))
            .filter(|(id, value)| self.fields.value(&key, id) != value)
            .collect();
        if changed.is_empty() {
            return false;
        }
        self.write(move |paths| custom_fields::set_values(paths, &key, &changed), |_, _, _, _| {}, window, cx);
        true
    }

    /// Closes once what is typed for the game is saved (Done, the X, Esc, a click outside).
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.closing = true;
        if self.gave_up || (self.writing == 0 && !self.save_values(window, cx)) {
            cx.emit(DialogEvent::Close);
        }
    }

    fn rename(&mut self, id: &str, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.iter_mut().find(|r| r.field.id == id) else { return };
        // Enter, then the focus going away: one rename.
        if name == row.name() {
            return;
        }
        if name.is_empty() {
            // Cleared: the name it had comes back.
            let name = row.name().to_owned();
            row.input.update(cx, |s, cx| s.set_value(name, window, cx));
            return;
        }
        row.sent = Some(name.clone());
        let (id, of, sent) = (id.to_owned(), id.to_owned(), Some(name.clone()));
        let done = move |this: &mut Self, worked: bool, _: &mut Window, _: &mut Context<Self>| {
            // The same name may be tried again.
            if let Some(row) = this.rows.iter_mut().find(|r| !worked && r.field.id == of && r.sent == sent) {
                row.sent = None;
            }
        };
        self.write(move |paths| custom_fields::rename(paths, &id, &name), done, window, cx);
    }

    fn move_row(&mut self, index: usize, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let other = if up { index.checked_sub(1) } else { Some(index + 1) };
        let Some(other) = other.filter(|o| *o < self.rows.len()) else { return };
        // On screen at once: a second press starts from there.
        self.rows.swap(index, other);
        let ids: Vec<String> = self.rows.iter().map(|r| r.field.id.clone()).collect();
        self.write(move |paths| custom_fields::reorder(paths, &ids), |_, _, _, _| {}, window, cx);
        cx.notify();
    }

    /// Adds what is typed. False with nothing typed.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let name = self.new_name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return false;
        }
        let added = name.clone();
        let done = move |this: &mut Self, worked: bool, window: &mut Window, cx: &mut Context<Self>| {
            if !worked {
                return;
            }
            if this.new_name.read(cx).value().trim() == added {
                this.new_name.update(cx, |s, cx| s.set_value("", window, cx));
            }
            // On a game's page the next thing is its value.
            if let Some(value) = this.rows.last().and_then(|r| r.value.clone()) {
                value.update(cx, |v, cx| v.focus(window, cx));
            }
        };
        self.write(move |paths| custom_fields::add(paths, &name), done, window, cx);
        true
    }

    fn remove(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm = None;
        self.write(move |paths| custom_fields::remove(paths, &id), |_, _, _, _| {}, window, cx);
        cx.notify();
    }

    /// Asks first when games have something in the field.
    fn ask_remove(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.fields.games_with(&id) == 0 {
            self.remove(id, window, cx);
        } else {
            self.confirm = Some(id);
            cx.notify();
        }
    }

    fn cancel_remove(&mut self, cx: &mut Context<Self>) -> bool {
        let asking = self.confirm.take().is_some();
        if asking {
            cx.notify();
        }
        asking
    }

    /// Esc, offered by the host: answers the question about removing a
    /// field, else closes the dialog as its X does.
    pub fn on_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.cancel_remove(cx) {
            self.close(window, cx);
        }
    }

    /// "Done" also adds a name typed without pressing Enter.
    fn done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A field just added on a game's page still waits for its value.
        if !self.add(window, cx) || self.game.is_none() {
            self.close(window, cx);
        }
    }

    fn question(&self, row: &Row, cx: &mut Context<Self>) -> Div {
        let id = row.field.id.clone();
        let games = self.fields.games_with(&id);
        let text = trn!(
            games,
            "Remove “{name}” and its value in {n} game?",
            "Remove “{name}” and its values in {n} games?",
            name = row.field.name
        );
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .min_h(px(40.))
            .child(div().flex_1().min_w(px(180.)).text_size(px(13.5)).child(text))
            .child(button_sm("cf-del-no", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                this.cancel_remove(cx);
            })))
            .child(
                button_sm("cf-del-yes", ButtonKind::Danger, tr!("Remove"))
                    .on_click(cx.listener(move |this, _, window, cx| this.remove(id.clone(), window, cx))),
            )
    }

    fn row(&self, i: usize, row: &Row, cx: &mut Context<Self>) -> Div {
        let id = row.field.id.clone();
        let part = |name: &str| SharedString::from(format!("cf-{name}-{i}"));
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(input_box(&row.input, false)))
            .children(row.value.clone().map(|value| div().flex_1().min_w_0().child(value)))
            .child(
                icon_action(part("up"), Icon::ArrowUpward, i > 0)
                    .tooltip(crate::ui::tooltip(tr!("Move up")))
                    .on_click(cx.listener(move |this, _, window, cx| this.move_row(i, true, window, cx))),
            )
            .child(
                icon_action(part("down"), Icon::ArrowDownward, i + 1 < self.rows.len())
                    .tooltip(crate::ui::tooltip(tr!("Move down")))
                    .on_click(cx.listener(move |this, _, window, cx| this.move_row(i, false, window, cx))),
            )
            .child(
                icon_action(part("del"), Icon::DeleteOutline, true)
                    .tooltip(crate::ui::tooltip(tr!("Remove")))
                    .on_click(cx.listener(move |this, _, window, cx| this.ask_remove(id.clone(), window, cx))),
            )
    }
}

impl Render for CustomFieldsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap(px(6.));
        // What the two boxes of each line are.
        if let Some(game) = self.game.as_ref().filter(|_| !self.rows.is_empty()) {
            let head = |text: SharedString| div().flex_1().min_w_0().child(field_label(text).mb_0().truncate());
            let buttons = 3. * 32. + 2. * 8.;
            list = list.child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(head(tr!("Field").into()))
                    .child(head(game.title.clone()))
                    .child(div().flex_none().w(px(buttons))),
            );
        }
        for (i, row) in self.rows.iter().enumerate() {
            let asked = self.confirm.as_ref() == Some(&row.field.id);
            list = list.child(if asked { self.question(row, cx) } else { self.row(i, row, cx) });
        }
        if self.rows.is_empty() {
            let text = tr!("Name the first one below. Every game gets it, to fill in or leave empty.");
            list = list.child(empty_state(Icon::ListAlt, tr!("No custom fields yet"), text));
        }
        let new = div().flex().items_center().gap(px(8.)).child(div().flex_1().min_w_0().child(input_box(&self.new_name, false))).child(
            button("cf-add", ButtonKind::Glass, tr!("Add")).on_click(cx.listener(|this, _, window, cx| {
                this.add(window, cx);
            })),
        );
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(card_box().py(px(10.)).child(list))
            .child(new)
            .children(self.error.clone().map(error_box));
        let footer = button("cf-close", ButtonKind::Glass, tr!("Done")).on_click(cx.listener(|this, _, window, cx| this.done(window, cx)));
        let entity = cx.entity().downgrade();
        let (width, lead) = if self.game.is_some() {
            (680., tr!("Every game has these fields. The ones you fill in here show in this game's Details and work as filters."))
        } else {
            (520., tr!("Every game has these fields. Fill them in from a game's settings, under Details: they show on its page and work as filters."))
        };
        dialog(
            DialogProps::new("custom-fields", Icon::ListAlt, tr!("Custom fields"), width).lead(lead),
            body.into_any_element(),
            Some(footer.into_any_element()),
            move |window, cx| {
                entity.update(cx, |this, cx| this.close(window, cx)).ok();
            },
        )
    }
}
