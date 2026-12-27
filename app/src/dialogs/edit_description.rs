//! "Edit description": the text of a game's Overview, with how it will look.

use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::Game;
use heronite_i18n::tr;
use heronite_metadata::{DetailsPatch, MetadataService};

use super::metadata_wizard::hub;
use super::DialogEvent;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, button, caption, card_box, error_box, ButtonKind};
use crate::ui::dialog::{dialog, title_of, DialogProps, PAD};
use crate::ui::fields::{formatted_field, new_textarea};

const WIDTH: f32 = 760.;
const ROWS: usize = 8;

pub struct EditDescriptionDialog {
    service: Arc<MetadataService>,
    game: Game,
    text: Entity<TextareaState>,
    /// What it opened with.
    initial: String,
    saving: bool,
    /// Closing was asked for with changes not saved.
    asking: bool,
    /// Closing was asked for while it was saving, and answered once that ends.
    leaving: Option<Leaving>,
    error: Option<SharedString>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Leaving {
    /// Asks first when there are changes left.
    Close,
    Discard,
}

impl EventEmitter<DialogEvent> for EditDescriptionDialog {}

impl EditDescriptionDialog {
    /// `text`: the description as it is written, marks included.
    pub fn new(game: Game, text: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let service = hub(cx).read(cx).service.clone();
        let area = new_textarea(window, cx, &text, ROWS);
        cx.subscribe_in(&area, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        area.update(cx, |s, cx| s.focus(window, cx));
        Self { service, game, text: area, initial: text, saving: false, asking: false, leaving: None, error: None }
    }

    fn changed(&self, cx: &App) -> bool {
        self.text.read(cx).value().trim() != self.initial.trim()
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving || !self.changed(cx) {
            return;
        }
        (self.saving, self.error) = (true, None);
        let sent = self.text.read(cx).value().to_string();
        let patch = DetailsPatch {
            app_name: self.game.app_name.clone(),
            runner: self.game.runner.clone(),
            description: Some(sent.clone()),
            ..Default::default()
        };
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let saved = cx.background_spawn(async move { service.update_game_details(&patch) }).await;
            this.update(cx, |this, cx| {
                this.saving = false;
                let leaving = this.leaving.take();
                match saved {
                    Ok(_) => {
                        this.initial = sent;
                        if leaving == Some(Leaving::Discard) || !this.changed(cx) {
                            cx.emit(DialogEvent::ChangedAndClose);
                        } else {
                            // Typed while it was written: it stays open with that to save.
                            this.asking = leaving.is_some();
                            cx.emit(DialogEvent::Changed);
                        }
                    }
                    Err(_) if leaving == Some(Leaving::Discard) => cx.emit(DialogEvent::Close),
                    Err(err) => this.error = Some(format!("{err:#}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Esc, offered by the host before it closes the dialog: with changes it
    /// asks first; a second Esc goes back to editing.
    pub fn on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.saving {
            self.leaving = Some(Leaving::Close);
            return true;
        }
        if !self.asking && !self.changed(cx) {
            return false;
        }
        self.asking = !self.asking;
        cx.notify();
        true
    }

    /// ×, a click outside and Cancel: closes, or asks first when it would lose changes.
    fn request_close(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            self.leaving = Some(Leaving::Close);
        } else if self.changed(cx) {
            self.asking = true;
            cx.notify();
        } else {
            cx.emit(DialogEvent::Close);
        }
    }

    fn discard(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            self.leaving = Some(Leaving::Discard);
        } else {
            cx.emit(DialogEvent::Close);
        }
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let row = div().flex().flex_wrap().w_full().items_center().justify_end().gap(px(8.));
        if self.asking {
            return row
                .child(div().flex_1().min_w(px(140.)).text_size(px(14.)).child(tr!("Discard changes?")))
                .child(button("ed-keep", ButtonKind::Ghost, tr!("Keep editing")).on_click(cx.listener(|this, _, _, cx| {
                    this.asking = false;
                    cx.notify();
                })))
                .child(button("ed-discard", ButtonKind::Danger, tr!("Discard")).on_click(cx.listener(|this, _, _, cx| this.discard(cx))));
        }
        let label = if self.saving { tr!("Saving…") } else { tr!("Save") };
        let can_save = !self.saving && self.changed(cx);
        row.child(button("ed-cancel", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| this.request_close(cx))))
            .child(action_button("ed-save", ButtonKind::Primary, label, can_save, cx.listener(|this, _, _, cx| this.save(cx))))
    }
}

impl Render for EditDescriptionDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = crate::ui::content_size(window);
        let width = WIDTH.min(f32::from(size.width) * 0.96);
        let weak = cx.entity().downgrade();
        let field = formatted_field(tr!("Description"), &self.text, ROWS, move |_, cx| {
            weak.update(cx, |_, cx| cx.notify()).ok();
        });
        let text = self.text.read(cx).value();
        let preview = crate::collection::description_preview(&text, width - 2. * PAD - 36.);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(field)
            .child(caption(tr!("Preview")))
            .child(card_box().py(px(12.)).text_color(theme::text_primary()).child(preview))
            .children(self.error.clone().map(error_box));
        let entity = cx.entity().downgrade();
        dialog(
            DialogProps::new("edit-description", Icon::Edit, title_of(tr!("Description"), &self.game.title), width)
                .lead(tr!("Fetching metadata again keeps what you edit here.")),
            body.into_any_element(),
            Some(self.footer(cx).into_any_element()),
            move |_, cx| {
                entity.update(cx, |this, cx| this.request_close(cx)).ok();
            },
        )
    }
}
