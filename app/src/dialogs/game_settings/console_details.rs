//! Details in console mode: the game's pictures, texts and tags as rows.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::details::TAG_FIELDS;
use super::GameSettingsDialog;
use crate::console::list::Row;
use crate::console::osk::{Osk, OskEvent};
use crate::dialogs::covers::CoversDialog;
use crate::dialogs::DialogEvent;
use crate::icons::Icon;

#[derive(Clone, Copy)]
enum Field {
    Name,
    SortName,
    Release,
    Score,
    Websites,
    Description,
    Notes,
    Tag(usize),
    Custom(usize),
}

impl GameSettingsDialog {
    pub(super) fn console_info_rows(&self, cx: &App) -> Vec<Row> {
        let d = &self.details;
        let form = self.read_form(cx);
        let dirty = form != self.initial;
        let mut rows = vec![
            // One way in: the Covers dialog shows every picture and
            // has its own Reset (Start › Options).
            Row::action("img-find", tr!("Change pictures\u{2026}"))
                .icon(Icon::Image)
                .enabled(self.busy.is_none())
                .desc(tr!("Covers, backgrounds and logos, from the web or a file")),
            Row::text("f:name", tr!("Name"), d.name.read(cx).value().to_string()),
            Row::text("f:sort-name", tr!("Sorting name"), d.sort_name.read(cx).value().to_string())
                .desc(tr!("Only orders the games A–Z: the name shown stays the same.")),
            Row::text("f:release", tr!("Release date"), d.release.read(cx).value().to_string()),
            Row::text("f:score", tr!("Critic score"), d.score.read(cx).value().to_string()),
            Row::text("f:websites", tr!("Websites"), d.websites.read(cx).value().to_string()),
            Row::text("f:description", tr!("Description"), d.description.read(cx).value().to_string()),
            Row::text("f:notes", tr!("Notes"), d.notes.read(cx).value().to_string()),
            Row::header(tr!("Tags (comma separated)")),
        ];
        for (i, (_, label, _)) in TAG_FIELDS.iter().enumerate() {
            let values = d.tags[i].read(cx).values().join(", ");
            rows.push(Row::text(SharedString::from(format!("f:tag{i}")), tr(label), values));
        }
        if !d.custom.is_empty() {
            rows.push(Row::header(tr!("Custom fields")));
        }
        for (i, (field, (_, value))) in self.custom_fields.fields.iter().zip(&form.custom).enumerate() {
            rows.push(Row::text(SharedString::from(format!("f:custom{i}")), field.name.clone(), value.clone()));
        }
        rows.push(Row::header(""));
        rows.push(
            Row::action("save-details", if self.busy.is_some() { tr!("Saving…") } else { tr!("Save") })
                .icon(Icon::Save)
                .enabled(dirty && self.busy.is_none()),
        );
        rows
    }

    fn field_text(&self, f: Field, cx: &App) -> String {
        let d = &self.details;
        match f {
            Field::Name => d.name.read(cx).value().to_string(),
            Field::SortName => d.sort_name.read(cx).value().to_string(),
            Field::Release => d.release.read(cx).value().to_string(),
            Field::Score => d.score.read(cx).value().to_string(),
            Field::Websites => d.websites.read(cx).value().to_string(),
            Field::Description => d.description.read(cx).value().to_string(),
            Field::Notes => d.notes.read(cx).value().to_string(),
            Field::Tag(i) => d.tags[i].read(cx).values().join(", "),
            Field::Custom(i) => d.custom[i].1.read(cx).value(),
        }
    }

    fn edit_field(&mut self, f: Field, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.field_text(f, cx);
        let osk = cx.new(|_| {
            let keyboard = Osk::new(title.to_string(), &current);
            match f {
                Field::Description | Field::Notes => keyboard.multiline(),
                _ => keyboard,
            }
        });
        let sub = cx.subscribe_in(&osk, window, move |this, _, ev: &OskEvent, window, cx| {
            this.layer.close();
            if let OskEvent::Done(text) = ev {
                let d = &this.details;
                let t = text.clone();
                match f {
                    Field::Name => d.name.update(cx, |s, cx| s.set_value(t, window, cx)),
                    Field::SortName => d.sort_name.update(cx, |s, cx| s.set_value(t, window, cx)),
                    Field::Release => d.release.update(cx, |s, cx| s.set_value(t, window, cx)),
                    Field::Score => d.score.update(cx, |s, cx| s.set_value(t, window, cx)),
                    Field::Websites => d.websites.update(cx, |s, cx| s.set_value(t, window, cx)),
                    Field::Description => d.description.update(cx, |s, cx| s.set_value(t, window, cx)),
                    Field::Notes => d.notes.update(cx, |s, cx| s.set_value(t, window, cx)),
                    Field::Tag(i) => {
                        let values = t.split([',', ';']).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                        d.tags[i].update(cx, |tf, cx| tf.set_values(values, cx));
                    }
                    Field::Custom(i) => d.custom[i].1.update(cx, |tf, cx| tf.set_values(vec![t], cx)),
                }
            }
            cx.notify();
        });
        self.layer.open(&osk, sub);
    }

    fn console_find_pictures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (ctx, game) = (self.ctx.clone(), self.game.clone());
        let view = cx.new(|cx| CoversDialog::new(ctx, game, None, window, cx));
        let sub = cx.subscribe(&view, |this: &mut Self, view, ev: &DialogEvent, cx| {
            if !matches!(ev, DialogEvent::Close) {
                this.art = view.read(cx).art().clone();
                cx.emit(DialogEvent::Changed);
            }
            if !matches!(ev, DialogEvent::Changed) {
                this.layer.close();
            }
            cx.notify();
        });
        self.layer.open(&view, sub);
    }

    /// A press on the row `id` of the details.
    pub(super) fn activate_detail(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            "img-find" => self.console_find_pictures(window, cx),
            "f:name" => self.edit_field(Field::Name, tr!("Name"), window, cx),
            "f:sort-name" => self.edit_field(Field::SortName, tr!("Sorting name"), window, cx),
            "f:release" => self.edit_field(Field::Release, tr!("Release date"), window, cx),
            "f:score" => self.edit_field(Field::Score, tr!("Critic score"), window, cx),
            "f:websites" => self.edit_field(Field::Websites, tr!("Websites"), window, cx),
            "f:description" => self.edit_field(Field::Description, tr!("Description"), window, cx),
            "f:notes" => self.edit_field(Field::Notes, tr!("Notes"), window, cx),
            id if id.starts_with("f:custom") => {
                let field =
                    id["f:custom".len()..].parse::<usize>().ok().and_then(|i| Some((i, self.custom_fields.fields.get(i)?.name.clone())));
                if let Some((i, name)) = field {
                    self.edit_field(Field::Custom(i), &name, window, cx);
                }
            }
            id => {
                if let Some(i) = id.strip_prefix("f:tag").and_then(|n| n.parse::<usize>().ok()) {
                    self.edit_field(Field::Tag(i), tr(TAG_FIELDS[i].1), window, cx);
                }
            }
        }
    }
}
