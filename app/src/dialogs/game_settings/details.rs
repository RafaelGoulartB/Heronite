use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::collect_tag_options;
use heronite_data::custom_fields::{self, CustomFields};
use heronite_data::models::{CollectionGameMetadata, LocalGameMeta};
use heronite_data::playtime::{clamp_number, promote_after_edit, set_playtime_minutes, split_minutes};
use heronite_data::text::{format_timestamp, DateLocale};
use heronite_data::Library;
use heronite_i18n::{n_, tr};
use heronite_metadata::{DetailsPatch, DetailsResult};

use super::{block, Busy, GameSettingsDialog, Nested};
use crate::dialogs::custom_fields::CustomFieldsDialog;
use crate::dialogs::metadata::MetadataDialog;
use crate::dialogs::{DialogCtx, DialogEvent};
use crate::icons::Icon;
use crate::pages::caption_button;
use crate::ui::controls::{caption, card, help_text, icon_button_sm, row, ButtonKind};
use crate::ui::fields::{duration_field, formatted_field, input_box, labeled, new_input, new_textarea, textarea_box, TagEvent, TagField};

#[derive(Clone, PartialEq, Default)]
pub(super) struct Form {
    title: String,
    sort_name: String,
    description: String,
    release_date: String,
    series: String,
    developers: Vec<String>,
    publishers: Vec<String>,
    genres: Vec<String>,
    themes: Vec<String>,
    game_modes: Vec<String>,
    platforms: Vec<String>,
    features: Vec<String>,
    score: String,
    websites: String,
    notes: String,
    /// The user's own fields, `(id, value)` in their order.
    pub(super) custom: Vec<(String, String)>,
}

/// What `game` has in every custom field.
pub(super) fn custom_values(fields: &CustomFields, game: &str) -> Vec<(String, String)> {
    fields.fields.iter().map(|f| (f.id.clone(), fields.value(game, &f.id).to_owned())).collect()
}

pub(super) fn form_from(
    title: &str,
    md: Option<&CollectionGameMetadata>,
    meta: Option<&LocalGameMeta>,
    custom: Vec<(String, String)>,
) -> Form {
    let md_str = |v: &Option<String>| v.clone().unwrap_or_default();
    Form {
        title: md.and_then(|m| m.title.as_deref()).map(str::trim).filter(|t| !t.is_empty()).unwrap_or(title).to_string(),
        sort_name: md.map(|m| md_str(&m.sort_name)).unwrap_or_default(),
        description: md.and_then(CollectionGameMetadata::editable_description).unwrap_or_default(),
        release_date: md.map(|m| md_str(&m.release_date)).unwrap_or_default(),
        series: md.map(|m| md_str(&m.series)).unwrap_or_default(),
        developers: md.map(|m| m.developers.clone()).unwrap_or_default(),
        publishers: md.map(|m| m.publishers.clone()).unwrap_or_default(),
        genres: md.map(|m| m.genres.clone()).unwrap_or_default(),
        themes: md.map(|m| m.themes.clone()).unwrap_or_default(),
        game_modes: md.map(|m| m.game_modes.clone()).unwrap_or_default(),
        platforms: md.map(|m| m.platforms.clone()).unwrap_or_default(),
        features: md.map(|m| m.features.clone()).unwrap_or_default(),
        score: md
            .and_then(|m| m.critic_score)
            .map(|n| if n.get().fract() == 0.0 { format!("{}", n.get() as i64) } else { n.get().to_string() })
            .unwrap_or_default(),
        websites: md.map(|m| m.websites.join(", ")).unwrap_or_default(),
        notes: md
            .and_then(|m| m.notes.clone())
            .filter(|n| !n.is_empty())
            .or_else(|| meta.and_then(|m| m.notes.clone()))
            .unwrap_or_default(),
        custom,
    }
}

fn changes_anything(p: &DetailsPatch) -> bool {
    [&p.title, &p.sort_name, &p.notes, &p.description, &p.release_date, &p.series].iter().any(|f| f.is_some())
        || [&p.developers, &p.publishers, &p.genres, &p.themes, &p.game_modes, &p.platforms, &p.features, &p.websites]
            .iter()
            .any(|f| f.is_some())
        || p.critic_score.is_some()
}

const SAVE_DELAY: Duration = Duration::from_millis(700);

// The field also accepts a bare year or store-specific text. Editing another
// field must not rewrite the source value or drop an instant's time zone.
fn release_value(input: &str, original: &str, locale: DateLocale) -> String {
    if input == format_timestamp(original, locale) {
        return original.to_owned();
    }
    heronite_data::sessions::parse_date(input, locale).map_or_else(|| input.to_owned(), |date| date.to_string())
}

fn split_list(value: &str) -> Vec<String> {
    value.split([',', ';', '\n']).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

pub(super) const TAG_FIELDS: [(&str, &str, bool); 8] = [
    ("series", n_!("Series"), false),
    ("developers", n_!("Developers"), true),
    ("publishers", n_!("Publishers"), true),
    ("genres", n_!("Genres"), true),
    ("themes", n_!("Themes"), true),
    ("gameModes", n_!("Game modes"), true),
    ("platforms", n_!("Platforms"), true),
    ("features", n_!("Features"), true),
];

pub(super) struct Details {
    pub(super) name: Entity<InputState>,
    pub(super) sort_name: Entity<InputState>,
    pub(super) description: Entity<TextareaState>,
    pub(super) release: Entity<InputState>,
    release_locale: DateLocale,
    original_release: String,
    pub(super) score: Entity<InputState>,
    pub(super) websites: Entity<InputState>,
    pub(super) notes: Entity<TextareaState>,
    pub(super) tags: Vec<Entity<TagField>>,
    /// The custom fields, by id.
    pub(super) custom: Vec<(String, Entity<TagField>)>,
    /// Time played (`store/timestamp.json` `totalPlayed`): hours and minutes.
    pub(super) hours: Entity<InputState>,
    pub(super) minutes: Entity<InputState>,
}

impl GameSettingsDialog {
    pub(super) fn build_details(
        ctx: &DialogCtx,
        fields: &CustomFields,
        initial: &Form,
        playtime: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Details {
        let options = collect_tag_options(&ctx.lib.games);
        let tags: Vec<Entity<TagField>> = TAG_FIELDS
            .iter()
            .enumerate()
            .map(|(i, (id, label, multiple))| {
                let values = match *id {
                    "series" => vec![initial.series.clone()],
                    "developers" => initial.developers.clone(),
                    "publishers" => initial.publishers.clone(),
                    "genres" => initial.genres.clone(),
                    "themes" => initial.themes.clone(),
                    "gameModes" => initial.game_modes.clone(),
                    "platforms" => initial.platforms.clone(),
                    _ => initial.features.clone(),
                };
                let opts = options.get(i).map(|(_, v)| v.clone()).unwrap_or_default();
                let field = cx.new(|cx| TagField::new(&format!("gs-{id}"), tr(label), *multiple, opts, values, window, cx));
                cx.subscribe(&field, |this, _, _: &TagEvent, cx| {
                    this.schedule_save(cx);
                    cx.notify();
                })
                .detach();
                field
            })
            .collect();
        let release_locale = DateLocale::current();
        let details = Details {
            name: new_input(window, cx, &initial.title, ""),
            sort_name: new_input(window, cx, &initial.sort_name, tr!("Same as the name")),
            description: new_textarea(window, cx, &initial.description, 8),
            release: new_input(window, cx, &format_timestamp(&initial.release_date, release_locale), ""),
            release_locale,
            original_release: initial.release_date.clone(),
            score: new_input(window, cx, &initial.score, ""),
            websites: new_input(window, cx, &initial.websites, ""),
            notes: new_textarea(window, cx, &initial.notes, 4),
            tags,
            custom: Self::build_custom(&ctx.lib, fields, &initial.custom, window, cx),
            hours: new_input(window, cx, &split_minutes(playtime).0.to_string(), "0"),
            minutes: new_input(window, cx, &split_minutes(playtime).1.to_string(), "0"),
        };
        for input in
            [&details.name, &details.sort_name, &details.release, &details.score, &details.websites, &details.hours, &details.minutes]
        {
            cx.subscribe_in(input, window, |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.schedule_save(cx);
                    cx.notify();
                }
            })
            .detach();
        }
        for area in [&details.description, &details.notes] {
            cx.subscribe_in(area, window, |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.schedule_save(cx);
                    cx.notify();
                }
            })
            .detach();
        }
        details
    }

    fn build_custom(
        lib: &Library,
        fields: &CustomFields,
        values: &[(String, String)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(String, Entity<TagField>)> {
        let value = |id: &str| values.iter().find(|(i, _)| i == id).map(|(_, v)| v.clone()).unwrap_or_default();
        fields
            .fields
            .iter()
            .map(|f| {
                let (id, known) = (format!("gs-custom-{}", f.id), fields.known_values(&f.id, |game| lib.get(game).is_some()));
                let field = cx.new(|cx| TagField::new(&id, &f.name, false, known, vec![value(&f.id)], window, cx));
                cx.subscribe(&field, |this, _, _: &TagEvent, cx| {
                    this.schedule_save(cx);
                    cx.notify();
                })
                .detach();
                (f.id.clone(), field)
            })
            .collect()
    }

    /// The fields were changed in "Custom fields": the ones that stay keep what is typed in them.
    fn set_custom_fields(&mut self, fields: CustomFields, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.read_form(cx).custom;
        let saved = custom_values(&fields, &self.game.key);
        let keep = |mine: &[(String, String)]| -> Vec<(String, String)> {
            saved.iter().map(|s| mine.iter().find(|(id, _)| *id == s.0).unwrap_or(s).clone()).collect()
        };
        self.initial.custom = keep(&self.initial.custom);
        self.opened.0.custom = keep(&self.opened.0.custom);
        self.details.custom = Self::build_custom(&self.ctx.lib, &fields, &keep(&typed), window, cx);
        self.custom_fields = fields;
        cx.notify();
    }

    fn open_custom_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ctx = self.ctx.clone();
        let view = cx.new(|cx| CustomFieldsDialog::new(ctx, None, window, cx));
        let sub = cx.subscribe_in(&view, window, |this: &mut Self, view, ev: &DialogEvent, window, cx| {
            if matches!(ev, DialogEvent::Changed | DialogEvent::ChangedAndClose) {
                let fields = view.read(cx).fields().clone();
                this.set_custom_fields(fields, window, cx);
                cx.emit(DialogEvent::Changed);
            }
            if matches!(ev, DialogEvent::Close | DialogEvent::ChangedAndClose) {
                this.nested = None;
            }
            cx.notify();
        });
        self.nested = Some(Nested::CustomFields(view, sub));
        cx.notify();
    }

    pub(super) fn read_form(&self, cx: &App) -> Form {
        let d = &self.details;
        let tag = |i: usize| d.tags[i].read(cx).values().to_vec();
        Form {
            title: d.name.read(cx).value().to_string(),
            sort_name: d.sort_name.read(cx).value().to_string(),
            description: d.description.read(cx).value().to_string(),
            release_date: release_value(&d.release.read(cx).value(), &d.original_release, d.release_locale),
            series: d.tags[0].read(cx).value(),
            developers: tag(1),
            publishers: tag(2),
            genres: tag(3),
            themes: tag(4),
            game_modes: tag(5),
            platforms: tag(6),
            features: tag(7),
            score: d.score.read(cx).value().to_string(),
            websites: d.websites.read(cx).value().to_string(),
            notes: d.notes.read(cx).value().to_string(),
            custom: d.custom.iter().map(|(id, field)| (id.clone(), field.read(cx).value())).collect(),
        }
    }

    /// The time played the fields hold, in minutes (minutes past 59 count as 59).
    pub(super) fn playtime(&self, cx: &App) -> u64 {
        let d = &self.details;
        clamp_number(d.hours.read(cx).value().as_ref(), None) * 60 + clamp_number(d.minutes.read(cx).value().as_ref(), Some(59))
    }

    /// The form or the time played differ from what is saved.
    pub(super) fn game_tab_dirty(&self, cx: &App) -> bool {
        self.read_form(cx) != self.initial || self.playtime(cx) != self.initial_playtime
    }

    /// Saves the details a moment after the last change (a new change
    /// starts the wait again).
    pub(super) fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.save_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            this.update(cx, |this, cx| this.save_details(cx)).ok();
        }));
    }

    /// Closes the drawer once what the details have pending is saved
    /// (Done, the X, Esc, a click outside).
    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        self.close_after_save = true;
        if self.busy == Some(Busy::Details) {
            // The save being written closes it.
            return;
        }
        // Saves now instead of after the wait (closes when there is nothing to save).
        self.save_timer = None;
        self.save_details(cx);
    }

    /// "Undo": the form and the time played back to what the drawer opened
    /// with, saved.
    pub(super) fn undo_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (form, minutes) = self.opened.clone();
        self.details = Self::build_details(&self.ctx, &self.custom_fields, &form, minutes, window, cx);
        self.save_details(cx);
    }

    /// The details differ from what the drawer opened with.
    pub(super) fn changed_since_open(&self, cx: &App) -> bool {
        self.read_form(cx) != self.opened.0 || self.playtime(cx) != self.opened.1
    }

    pub(super) fn save_details(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            // An image is being written: again in a moment. A save being
            // written looks again when it is done.
            if self.busy != Some(Busy::Details) {
                self.schedule_save(cx);
            }
            return;
        }
        let playtime = self.playtime(cx);
        let playtime_changed = playtime != self.initial_playtime;
        let (form, old) = (self.read_form(cx), self.initial.clone());
        let sent = (form.clone(), playtime);
        let mut patch = DetailsPatch { app_name: self.game.app_name.clone(), runner: self.runner(), ..Default::default() };
        if form.title != old.title {
            patch.title = Some(form.title.clone());
        }
        if form.sort_name != old.sort_name {
            patch.sort_name = Some(form.sort_name.clone());
        }
        if form.notes != old.notes {
            patch.notes = Some(form.notes.clone());
        }
        if form.description != old.description {
            patch.description = Some(form.description.clone());
        }
        if form.release_date != old.release_date {
            patch.release_date = Some(form.release_date.clone());
        }
        if form.series != old.series {
            patch.series = Some(form.series.clone());
        }
        macro_rules! list {
            ($f:ident) => {
                if form.$f != old.$f {
                    patch.$f = Some(form.$f.clone());
                }
            };
        }
        list!(developers);
        list!(publishers);
        list!(genres);
        list!(themes);
        list!(game_modes);
        list!(platforms);
        list!(features);
        if form.websites != old.websites {
            patch.websites = Some(split_list(&form.websites));
        }
        self.error.clear();
        if form.score != old.score {
            let t = form.score.trim();
            if t.is_empty() {
                patch.critic_score = Some(None);
            } else {
                match t.parse::<f64>() {
                    Ok(n) if n.is_finite() => patch.critic_score = Some(Some(n.round())),
                    // The other fields still save; the score waits for a number.
                    _ => self.error = tr!("Score must be a number, or empty.").into(),
                }
            }
        }
        let details_changed = changes_anything(&patch);
        let custom: Vec<(String, String)> = form.custom.iter().filter(|c| !old.custom.contains(c)).cloned().collect();
        if !details_changed && !playtime_changed && custom.is_empty() {
            if self.close_after_save {
                cx.emit(DialogEvent::Close);
            }
            cx.notify();
            return;
        }
        self.busy = Some(Busy::Details);
        let service = self.service.clone();
        let title = self.title.clone();
        let (paths, app_name) = (self.ctx.data_paths.clone(), self.game.app_name.clone());
        let game_key = self.game.key.clone();
        let (runner, status_title) = (self.game.runner.clone(), self.game.title.clone());
        cx.spawn(async move |this, cx| {
            let res: anyhow::Result<(Option<DetailsResult>, bool)> = cx
                .background_spawn(async move {
                    let details = if details_changed { Some(service.update_game_details(&patch)?) } else { None };
                    custom_fields::set_values(&paths, &game_key, &custom)?;
                    if playtime_changed {
                        set_playtime_minutes(&paths, &app_name, playtime as f64)?;
                        promote_after_edit(&paths, &app_name, &runner, &status_title, playtime);
                    }
                    Ok((details, playtime_changed))
                })
                .await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match res {
                    Ok((details, playtime_saved)) => {
                        if let Some(r) = details {
                            let meta = r.meta.clone().or_else(|| this.game.meta.as_deref().cloned());
                            this.initial = form_from(&title, Some(&r.metadata), meta.as_ref(), this.initial.custom.clone());
                            // The header shows the saved name.
                            if !this.initial.title.trim().is_empty() {
                                this.title = this.initial.title.clone();
                            }
                        }
                        // A field removed meanwhile has no place left.
                        for (id, value) in &mut this.initial.custom {
                            if let Some((_, saved)) = sent.0.custom.iter().find(|(i, _)| i == id) {
                                value.clone_from(saved);
                            }
                        }
                        if playtime_saved {
                            this.initial_playtime = playtime;
                        }
                        this.saved = true;
                        // Typed while it was written: that is saved too, before it closes.
                        let more = (this.read_form(cx), this.playtime(cx)) != sent;
                        if this.close_after_save && !more {
                            cx.emit(DialogEvent::ChangedAndClose);
                            return;
                        }
                        cx.emit(DialogEvent::Changed);
                        if this.close_after_save {
                            this.save_details(cx);
                        } else if more {
                            this.schedule_save(cx);
                        }
                    }
                    Err(err) => {
                        this.error = format!("{err:#}");
                        this.close_after_save = false;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn open_metadata(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (ctx, game) = (self.ctx.clone(), self.game.clone());
        let view = cx.new(|cx| MetadataDialog::new(ctx, game, window, cx));
        let sub = cx.subscribe_in(&view, window, Self::on_metadata_event);
        self.nested = Some(Nested::Metadata(view, sub));
        cx.notify();
    }

    fn on_metadata_event(&mut self, view: &Entity<MetadataDialog>, ev: &DialogEvent, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(ev, DialogEvent::Changed | DialogEvent::ChangedAndClose) {
            // Pictures set in its "More options…".
            if let Some(art) = view.read(cx).covers_art().cloned() {
                self.art = art;
            }
            if let Some(md) = view.read(cx).applied().cloned() {
                let untouched = !self.game_tab_dirty(cx);
                let old = self.metadata.replace(Arc::new(md));
                self.metadata_art_changed(old.as_deref());
                if untouched {
                    self.initial =
                        form_from(&self.game.title, self.metadata.as_deref(), self.game.meta.as_deref(), self.initial.custom.clone());
                    self.details = Self::build_details(&self.ctx, &self.custom_fields, &self.initial, self.initial_playtime, window, cx);
                    // Undo goes back to the fetched details, not before them.
                    self.opened.0 = self.initial.clone();
                }
            }
            cx.emit(DialogEvent::Changed);
        }
        if matches!(ev, DialogEvent::Close | DialogEvent::ChangedAndClose) {
            self.nested = None;
        }
        cx.notify();
    }

    /// The user's own fields, or what they are for while there is none.
    fn custom_card(&self, cx: &mut Context<Self>) -> Div {
        let fields = &self.details.custom;
        let manage = icon_button_sm(
            "gs-custom-fields",
            ButtonKind::Glass,
            if fields.is_empty() { Icon::Add } else { Icon::Edit },
            if fields.is_empty() { tr!("Add a field…") } else { tr!("Edit fields…") },
            true,
            cx.listener(|this, _, window, cx| this.open_custom_fields(window, cx)),
        );
        let body = if fields.is_empty() {
            card([block(help_text(tr!(
                "Add fields of your own, like the game's engine or what you paid for it. Every game gets them, and the ones you fill in show in Details."
            )))])
        } else {
            card(fields.iter().map(|(_, field)| block(field.clone())))
        };
        div().flex().flex_col().child(caption_button(tr!("Custom fields"), manage)).child(body)
    }

    pub(super) fn details_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let d = &self.details;
        let weak = cx.entity().downgrade();
        let description = formatted_field(tr!("Description"), &d.description, 8, move |_, cx| {
            weak.update(cx, |this, cx| {
                this.schedule_save(cx);
                cx.notify();
            })
            .ok();
        });
        let general = card([
            block(labeled(tr!("Name"), input_box(&d.name, false))),
            block(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(labeled(tr!("Sorting name"), input_box(&d.sort_name, false)))
                    .child(help_text(tr!("Only orders the games A–Z: the name shown stays the same."))),
            ),
            block(description),
            block(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(div().flex_1().child(labeled(tr!("Release date"), input_box(&d.release, false))))
                    .child(div().flex_1().child(labeled(tr!("Score"), input_box(&d.score, false)))),
            ),
        ]);
        let playtime = card([
            row(tr!("Time played"), Some(tr!("New sessions keep adding to this time.")), duration_field(&d.hours, &d.minutes))
                .into_any_element(),
            self.sessions_row(cx),
        ]);
        let tags = card(d.tags.iter().map(|t| block(t.clone())));
        let more =
            card([block(labeled(tr!("Websites"), input_box(&d.websites, false))), block(labeled(tr!("Notes"), textarea_box(&d.notes, 4)))]);
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div().flex().items_end().justify_between().child(caption(tr!("Details"))).child(
                    icon_button_sm(
                        "gs-fetch-metadata",
                        ButtonKind::Primary,
                        Icon::TravelExplore,
                        tr!("Fetch metadata"),
                        self.busy.is_none(),
                        cx.listener(|this, _, window, cx| this.open_metadata(window, cx)),
                    )
                    .mb(px(4.)),
                ),
            )
            .child(help_text(tr!("Fetching metadata again keeps what you edit here.")).px(px(6.)))
            .child(general)
            .child(caption(tr!("Playtime")))
            .child(playtime)
            .child(caption(tr!("Tags")))
            .child(help_text(tr!("Pick a tag, or type a new one and press Enter.")).px(px(6.)))
            .child(tags)
            .child(self.custom_card(cx))
            .child(caption(tr!("Links and notes")))
            .child(more)
    }
}

#[cfg(test)]
mod tests {
    use super::{format_timestamp, release_value, DateLocale};

    #[test]
    fn release_edits_preserve_source_text_and_store_new_dates_in_iso_order() {
        let locale = DateLocale::DayFirst('.');
        for raw in ["", "2024", "Q2 2024", "2024-04-27", "Apr 27, 2024", "2024-04-27T21:40:00Z"] {
            assert_eq!(release_value(&format_timestamp(raw, locale), raw, locale), raw);
        }
        assert_eq!(release_value("03.02.2025", "2024", locale), "2025-02-03");
        assert_eq!(release_value("3/2/2025", "", DateLocale::MonthFirst), "2025-03-02");
        assert_eq!(release_value("2025", "2024", locale), "2025");
        assert_eq!(release_value("", "2024-04-27", locale), "");
    }
}
