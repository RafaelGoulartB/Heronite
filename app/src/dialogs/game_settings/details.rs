//! The Details tab: the metadata form and the time played, their dirty
//! check and saving. A change saves by itself a moment after the last
//! keystroke ([`SAVE_DELAY`]); closing the drawer saves what is pending
//! first, and "Undo" puts back what the drawer opened with.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::collect_tag_options;
use heronite_data::models::{CollectionGameMetadata, LocalGameMeta};
use heronite_data::playtime::{clamp_number, promote_after_edit, set_playtime_minutes, split_minutes};
use heronite_i18n::{n_, tr};
use heronite_metadata::{DetailsPatch, DetailsResult};

use super::{block, Busy, GameSettingsDialog, Nested};
use crate::dialogs::metadata::MetadataDialog;
use crate::dialogs::{DialogCtx, DialogEvent};
use crate::icons::Icon;
use crate::ui::controls::{caption, card, help_text, icon_button_sm, row, ButtonKind};
use crate::ui::fields::{duration_field, input_box, labeled, new_input, new_textarea, textarea_box, TagEvent, TagField};

#[derive(Clone, PartialEq, Default)]
pub(super) struct Form {
    title: String,
    sort_name: String,
    description: String,
    release_date: String,
    manual_score: String,
    series: String,
    developers: Vec<String>,
    publishers: Vec<String>,
    genres: Vec<String>,
    themes: Vec<String>,
    game_modes: Vec<String>,
    platforms: Vec<String>,
    features: Vec<String>,
    websites: String,
    notes: String,
}

pub(super) fn form_from(title: &str, md: Option<&CollectionGameMetadata>, meta: Option<&LocalGameMeta>) -> Form {
    let md_str = |v: &Option<String>| v.clone().unwrap_or_default();
    Form {
        title: md.and_then(|m| m.title.as_deref()).map(str::trim).filter(|t| !t.is_empty()).unwrap_or(title).to_string(),
        sort_name: md.map(|m| md_str(&m.sort_name)).unwrap_or_default(),
        description: md.map(|m| md_str(&m.description)).unwrap_or_default(),
        release_date: md.map(|m| md_str(&m.release_date)).unwrap_or_default(),
        manual_score: md
            .and_then(|m| m.community_ratings.get(heronite_data::reviews::MANUAL_CRITIC_SCORE))
            .and_then(|rating| rating.score)
            .map(|score| score.get().to_string())
            .unwrap_or_default(),
        series: md.map(|m| md_str(&m.series)).unwrap_or_default(),
        developers: md.map(|m| m.developers.clone()).unwrap_or_default(),
        publishers: md.map(|m| m.publishers.clone()).unwrap_or_default(),
        genres: md.map(|m| m.genres.clone()).unwrap_or_default(),
        themes: md.map(|m| m.themes.clone()).unwrap_or_default(),
        game_modes: md.map(|m| m.game_modes.clone()).unwrap_or_default(),
        platforms: md.map(|m| m.platforms.clone()).unwrap_or_default(),
        features: md.map(|m| m.features.clone()).unwrap_or_default(),
        websites: md.map(|m| m.websites.join(", ")).unwrap_or_default(),
        notes: md
            .and_then(|m| m.notes.clone())
            .filter(|n| !n.is_empty())
            .or_else(|| meta.and_then(|m| m.notes.clone()))
            .unwrap_or_default(),
    }
}

/// The patch sets at least one field.
fn changes_anything(p: &DetailsPatch) -> bool {
    [&p.title, &p.sort_name, &p.notes, &p.description, &p.release_date, &p.series].iter().any(|f| f.is_some())
        || [&p.developers, &p.publishers, &p.genres, &p.themes, &p.game_modes, &p.platforms, &p.features, &p.websites]
            .iter()
            .any(|f| f.is_some())
        || p.manual_score.is_some()
}

/// How long after the last change the Details tab saves.
const SAVE_DELAY: Duration = Duration::from_millis(700);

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
    pub(super) manual_score: Entity<InputState>,
    pub(super) websites: Entity<InputState>,
    pub(super) notes: Entity<TextareaState>,
    /// In [`TAG_FIELDS`] order.
    pub(super) tags: Vec<Entity<TagField>>,
    /// Time played (`store/timestamp.json` `totalPlayed`): hours and minutes.
    pub(super) hours: Entity<InputState>,
    pub(super) minutes: Entity<InputState>,
}

impl GameSettingsDialog {
    pub(super) fn build_details(ctx: &DialogCtx, initial: &Form, playtime: u64, window: &mut Window, cx: &mut Context<Self>) -> Details {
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
        let details = Details {
            name: new_input(window, cx, &initial.title, ""),
            sort_name: new_input(window, cx, &initial.sort_name, tr!("Same as the name")),
            description: new_textarea(window, cx, &initial.description, 6),
            release: new_input(window, cx, &initial.release_date, ""),
            manual_score: new_input(window, cx, &initial.manual_score, "0–100"),
            websites: new_input(window, cx, &initial.websites, ""),
            notes: new_textarea(window, cx, &initial.notes, 4),
            tags,
            hours: new_input(window, cx, &split_minutes(playtime).0.to_string(), "0"),
            minutes: new_input(window, cx, &split_minutes(playtime).1.to_string(), "0"),
        };
        for input in [
            &details.name,
            &details.sort_name,
            &details.release,
            &details.manual_score,
            &details.websites,
            &details.hours,
            &details.minutes,
        ] {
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

    pub(super) fn read_form(&self, cx: &App) -> Form {
        let d = &self.details;
        let tag = |i: usize| d.tags[i].read(cx).values().to_vec();
        Form {
            title: d.name.read(cx).value().to_string(),
            sort_name: d.sort_name.read(cx).value().to_string(),
            description: d.description.read(cx).value().to_string(),
            release_date: d.release.read(cx).value().to_string(),
            manual_score: d.manual_score.read(cx).value().to_string(),
            series: d.tags[0].read(cx).value(),
            developers: tag(1),
            publishers: tag(2),
            genres: tag(3),
            themes: tag(4),
            game_modes: tag(5),
            platforms: tag(6),
            features: tag(7),
            websites: d.websites.read(cx).value().to_string(),
            notes: d.notes.read(cx).value().to_string(),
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

    /// Saves the Details tab a moment after the last change (a new change
    /// starts the wait again).
    pub(super) fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.save_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            this.update(cx, |this, cx| this.save_details(cx)).ok();
        }));
    }

    /// Closes the drawer once what the Details tab has pending is saved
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
        self.details = Self::build_details(&self.ctx, &form, minutes, window, cx);
        self.save_details(cx);
    }

    /// The Details tab differs from what the drawer opened with.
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
        if form.manual_score != old.manual_score {
            let value = form.manual_score.trim();
            if value.is_empty() {
                patch.manual_score = Some(None);
            } else if let Some(score) = value.parse::<f64>().ok().filter(|score| score.is_finite() && (0.0..=100.0).contains(score)) {
                patch.manual_score = Some(Some(score));
            } else {
                self.error = tr!("Score must be a number from 0 to 100, or empty.").into();
            }
        }
        let details_changed = changes_anything(&patch);
        if !details_changed && !playtime_changed {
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
        let (runner, status_title) = (self.game.runner.clone(), self.game.title.clone());
        cx.spawn(async move |this, cx| {
            let res: anyhow::Result<(Option<DetailsResult>, bool)> = cx
                .background_spawn(async move {
                    let details = if details_changed { Some(service.update_game_details(&patch)?) } else { None };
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
                            this.initial = form_from(&title, Some(&r.metadata), meta.as_ref());
                            // The header shows the saved name.
                            if !this.initial.title.trim().is_empty() {
                                this.title = this.initial.title.clone();
                            }
                        }
                        if playtime_saved {
                            this.initial_playtime = playtime;
                        }
                        this.saved = true;
                        if this.close_after_save {
                            cx.emit(DialogEvent::ChangedAndClose);
                            return;
                        }
                        cx.emit(DialogEvent::Changed);
                        // Typed while it was written: that is saved too.
                        if (this.read_form(cx), this.playtime(cx)) != sent {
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

    /// "Fetch metadata": the Collection metadata dialog over this one.
    fn open_metadata(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (ctx, game) = (self.ctx.clone(), self.game.clone());
        let view = cx.new(|cx| MetadataDialog::new(ctx, game, window, cx));
        let sub = cx.subscribe_in(&view, window, Self::on_metadata_event);
        self.nested = Some(Nested::Metadata(view, sub));
        cx.notify();
    }

    /// After Apply: the cover, background and form show what was fetched
    /// (the form only when nothing in it was edited yet).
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
                    self.initial = form_from(&self.game.title, self.metadata.as_deref(), self.game.meta.as_deref());
                    self.details = Self::build_details(&self.ctx, &self.initial, self.initial_playtime, window, cx);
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

    pub(super) fn details_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let d = &self.details;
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
            block(labeled(tr!("Description"), textarea_box(&d.description, 6))),
            block(labeled(tr!("Release date"), input_box(&d.release, false))),
            block(labeled(tr!("Manual score"), input_box(&d.manual_score, false))),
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
            .child(caption(tr!("Links and notes")))
            .child(more)
    }
}
