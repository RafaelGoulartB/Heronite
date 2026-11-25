//! "Timeline" of the focus panel: each day the game was played (time played,
//! number of sessions) with the replays saved and the screenshots taken
//! during those sessions, as thumbnails (the same cache as the Screenshots
//! strip). The replays come first, larger, on a row of their own, and ring
//! the day's dot. Newest day first; days with screenshots but no tracked
//! session are listed too. A switch in its title turns it into the game's
//! Journal (`journal/`); each day here shows how many notes it has.

use std::collections::HashMap;

use chrono::Datelike;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::format_playtime_minutes;
use heronite_data::journal::Entry;
use heronite_data::timeline::TimelineDay;

use super::focus::{h3, panel, small_tabs};
use super::game_facts::TIMELINE_DAYS;
use super::replays::{replays_chip, ClipTile};
use super::screenshots::thumb_tile;
use super::CollectionView;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button_sm, ButtonKind};
use crate::ui::icon;
use heronite_i18n::{tr, trc, trn};

const DATE_W: f32 = 86.;
const RAIL_W: f32 = 14.;
const GAP: f32 = 14.;
const TILE_W: f32 = 144.;
const TILE_H: f32 = 81.;
/// Screenshots of a day that has replays: they step back.
const SMALL_TILE_W: f32 = 96.;
const SMALL_TILE_H: f32 = 54.;
const CLIP_W: f32 = 208.;
const CLIP_H: f32 = 117.;
const TILE_GAP: f32 = 8.;
const ROW_GAP: f32 = 18.;
/// Days the activity bars of the title cover, ending today.
const SPARK_DAYS: i64 = 30;
const SPARK_BAR_W: f32 = 4.;
const SPARK_H: f32 = 20.;
/// Narrowest column that has room for the activity bars in the title.
const SPARK_MIN_W: f32 = 620.;
/// Days without play between two listed days that get a "pause" line.
const PAUSE_MIN_DAYS: i64 = 3;

impl CollectionView {
    /// The section: the Timeline, or the Journal when picked. A game never
    /// played and without screenshots has no Timeline, only its Journal (the
    /// place to write a note or where to pick it up, before playing it).
    pub(super) fn timeline_section(&mut self, key: &SharedString, main_w: f32, scale: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let days = self.timeline_days(key)?;
        let current = self.journal.is_for(key);
        if current && (self.ui.journal_view || days.is_empty()) {
            return self.journal_section(key, main_w, cx);
        }
        if days.is_empty() {
            return None;
        }
        // A replay is counted as a note once something is written about it.
        let journal = self.journal.data.clone().filter(|_| current);
        let notes: HashMap<chrono::NaiveDate, usize> = match (self.journal_days(key), &journal) {
            (Some((_, jdays)), Some(data)) => jdays
                .iter()
                .map(|d| (d.date, d.entries.iter().filter(|i| !data.entries[**i].is_bare_replay()).count()))
                .filter(|(_, n)| *n > 0)
                .collect(),
            _ => HashMap::new(),
        };
        let replays = self.day_replays(key);
        let content_w = main_w - 2. * 16.8 - DATE_W - RAIL_W - 2. * GAP;
        let fit = |w: f32, most: usize| (((content_w + TILE_GAP) / (w + TILE_GAP)).floor() as usize).clamp(1, most);
        let (max_tiles, max_small, max_clips) = (fit(TILE_W, 6), fit(SMALL_TILE_W, 8), fit(CLIP_W, 4));
        let shown = self.facts.timeline_days.min(days.len());
        let best = days.iter().map(|d| d.played_secs).fold(0., f64::max);
        let played_days = days.iter().filter(|d| d.played_secs > 0.).count();
        let this_year = chrono::Local::now().year();
        let unlocks = self.timeline_unlocks(key, cx);

        let mut list = div().flex().flex_col();
        for (i, day) in days[..shown].iter().enumerate() {
            let is_best = played_days > 1 && day.played_secs > 0. && day.played_secs >= best;
            let day_clips = replays.get(&day.date);
            let clips = match (day_clips, &journal) {
                (Some(list), Some(data)) => Some(self.day_clips(i, list, &data.entries, max_clips, cx)),
                _ => None,
            };
            let tiles =
                if clips.is_some() { self.day_tiles(i, day, max_small, true, cx) } else { self.day_tiles(i, day, max_tiles, false, cx) };
            let chip = notes.get(&day.date).map(|n| self.notes_chip(i, *n, cx));
            let replays_chip = day_clips.map(|l| {
                replays_chip(SharedString::from(format!("tl-replays-{i}")), l.len())
                    .ml(px(4.))
                    .on_click(cx.listener(|this, _, _, cx| this.set_journal_view(true, cx)))
                    .into_any_element()
            });
            let day_unlocks = unlocks.get(&day.date);
            let ach_chip = day_unlocks.map(|l| self.achievements_chip(i, l.len(), key, cx));
            let ach_line = day_unlocks.map(|l| self.achievements_line(i, l, key, scale, cx));
            let row = DayRow {
                day,
                this_year,
                has_next: i + 1 < shown,
                is_best,
                replays: replays_chip,
                notes: chip,
                achievements: ach_chip,
                clips,
                tiles,
                unlocks: ach_line,
            };
            list = list.child(day_row(row));
            if let Some(older) = days.get(i + 1).filter(|_| i + 1 < shown) {
                let off = (day.date - older.date).num_days() - 1;
                if off >= PAUSE_MIN_DAYS {
                    list = list.child(pause_row(off));
                }
            }
        }

        let more = days.len() - shown;
        let footer = if more > 0 {
            Some(button_sm("timeline-more", ButtonKind::Ghost, tr!("Show {n} more", n = more.min(TIMELINE_DAYS * 2))).on_click(
                cx.listener(|this, _, _, cx| {
                    this.facts.timeline_days += TIMELINE_DAYS * 2;
                    cx.notify();
                }),
            ))
        } else if shown > TIMELINE_DAYS {
            Some(button_sm("timeline-less", ButtonKind::Ghost, tr!("Show less")).on_click(cx.listener(|this, _, _, cx| {
                this.facts.timeline_days = TIMELINE_DAYS;
                cx.notify();
            })))
        } else {
            None
        };

        Some(
            div()
                .flex()
                .flex_col()
                .child(self.timeline_header(key, main_w, cx))
                .child(
                    panel(false)
                        .gap(px(4.))
                        .child(list)
                        .children(footer.map(|b| div().flex().pl(px(DATE_W + RAIL_W + 2. * GAP - 10.)).child(b))),
                )
                .into_any_element(),
        )
    }

    /// The section's title: "Timeline" or "Journal", what it holds, and the
    /// switch between the two (none without a Timeline to switch to).
    pub(super) fn timeline_header(&mut self, key: &SharedString, main_w: f32, cx: &mut Context<Self>) -> Div {
        let no_timeline = self.timeline_days(key).is_none_or(|days| days.is_empty());
        let journal = self.journal.is_for(key) && (self.ui.journal_view || no_timeline);
        let this_year = chrono::Local::now().year();
        let spark = if journal || main_w < SPARK_MIN_W { None } else { self.activity_bars(key, cx) };
        let hovered = spark.as_ref().and(self.facts.timeline_hover);
        let meta = if let Some(date) = hovered {
            let played = self
                .timeline_days(key)
                .and_then(|days| days.iter().find(|d| d.date == date).map(|d| d.played_secs))
                .filter(|s| *s > 0.)
                .map(|s| format_playtime_minutes((s / 60.).round().max(1.) as u64));
            let day = day_label(date, this_year);
            match played {
                Some(p) => tr!("{day} · played {time}", day, time = p),
                None => tr!("{day} · not played", day),
            }
        } else if journal {
            let n = self.journal.data.as_ref().map_or(0, |d| d.entries.iter().filter(|e| !e.is_bare_replay()).count());
            if n == 0 {
                String::new()
            } else {
                trn!(n, "{n} note", "{n} notes")
            }
        } else {
            let days = self.timeline_days(key).unwrap_or_default();
            let sessions: usize = days.iter().map(|d| d.sessions).sum();
            let since = days.iter().rev().find(|d| d.sessions > 0).map(|d| date_label(d, this_year));
            match (sessions, since) {
                (0, _) | (_, None) => String::new(),
                (1, Some(s)) => tr!("1 session · {since}", since = s),
                (n, Some(s)) => tr!("{n} sessions since {since}", n, since = s),
            }
        };
        let switch = (!no_timeline).then(|| self.view_switch(journal, cx));
        h3(if journal { tr!("Journal") } else { tr!("Timeline") })
            .flex()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap_x(px(12.))
            .gap_y(px(6.))
            .min_w_0()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .min_w_0()
                    .gap(px(10.))
                    .font_family(theme::font_body())
                    .text_size(px(12.5))
                    .font_weight(theme::W_REGULAR)
                    .text_color(theme::ink_a(0.52))
                    // The bars sit after the text, next to the switch, so a
                    // hovered day's (wider or narrower) text never moves them.
                    .child(meta)
                    .children(spark)
                    .children(switch),
            )
    }

    /// One bar per day of the last [`SPARK_DAYS`], as tall as the time played
    /// that day; hovering one says the day in the title. `None` when the game
    /// was not played in that span.
    fn activity_bars(&mut self, key: &SharedString, cx: &mut Context<Self>) -> Option<Div> {
        let days = self.timeline_days(key)?;
        let today = chrono::Local::now().date_naive();
        let first = today - chrono::Duration::days(SPARK_DAYS - 1);
        let played: HashMap<chrono::NaiveDate, f64> =
            days.iter().filter(|d| d.date >= first && d.played_secs > 0.).map(|d| (d.date, d.played_secs)).collect();
        let most = played.values().copied().fold(0., f64::max);
        if most <= 0. {
            return None;
        }
        let hover = self.facts.timeline_hover;
        let mut bars = div().flex().flex_none().items_end().h(px(SPARK_H));
        for i in 0..SPARK_DAYS {
            let date = first + chrono::Duration::days(i);
            let secs = played.get(&date).copied().unwrap_or(0.);
            let h = if secs > 0. { 4. + (SPARK_H - 4.) * (secs / most) as f32 } else { 3. };
            let on = hover == Some(date);
            let color = match (secs > 0., on) {
                (_, true) => theme::text_bright(),
                (true, false) => theme::accent().into(),
                (false, false) => theme::ink_a(0.12),
            };
            // Hit areas are full height and touch each other (the gap is
            // their padding), so moving along the bars never drops the hover.
            bars = bars.child(
                div()
                    .id(SharedString::from(format!("tl-spark-{i}")))
                    .flex()
                    .items_end()
                    .h_full()
                    .px(px(1.))
                    .on_hover(cx.listener(move |this, h: &bool, _, cx| {
                        if *h {
                            this.facts.timeline_hover = Some(date);
                        } else if this.facts.timeline_hover == Some(date) {
                            this.facts.timeline_hover = None;
                        }
                        cx.notify();
                    }))
                    .child(div().w(px(SPARK_BAR_W)).h(px(h)).rounded(px(1.)).bg(color)),
            );
        }
        Some(bars)
    }

    /// Timeline | Journal.
    fn view_switch(&mut self, journal: bool, cx: &mut Context<Self>) -> Div {
        let weak = cx.entity().downgrade();
        let pick: std::rc::Rc<dyn Fn(usize, &mut Window, &mut App)> = std::rc::Rc::new(move |i, _, cx| {
            weak.update(cx, |this, cx| this.set_journal_view(i == 1, cx)).ok();
        });
        small_tabs("timeline-view", &[tr!("Timeline").into(), tr!("Journal").into()], journal as usize, pick)
    }

    /// "3 notes" on a day of the Timeline; opens the Journal.
    fn notes_chip(&mut self, day_i: usize, n: usize, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(SharedString::from(format!("tl-notes-{day_i}")))
            .flex()
            .items_center()
            .gap(px(5.))
            .ml(px(4.))
            .px(px(7.))
            .rounded(px(5.))
            .cursor_pointer()
            .bg(theme::ink_a(0.07))
            .hover(|s| s.bg(theme::ink_a(0.13)))
            .text_size(px(11.5))
            .text_color(theme::ink_a(0.8))
            .child(icon(Icon::Notes, px(12.), theme::accent()))
            .child(trn!(n, "{n} note", "{n} notes"))
            .on_click(cx.listener(|this, _, _, cx| this.set_journal_view(true, cx)))
            .into_any_element()
    }

    /// The replays of one day (`list`: indices into `entries`), oldest
    /// first; past `max` the last poster says "+N" and opens the Journal.
    fn day_clips(&mut self, day_i: usize, list: &[usize], entries: &[Entry], max: usize, cx: &mut Context<Self>) -> Div {
        let n = list.len();
        let visible = if n > max { max - 1 } else { n };
        let mut row = div().flex().gap(px(TILE_GAP)).mt(px(8.));
        for (j, &e) in list.iter().take(visible + usize::from(n > visible)).enumerate() {
            let entry = &entries[e];
            let Some(path) = entry.clip.as_deref().map(std::path::PathBuf::from) else { continue };
            let more = (j == visible).then_some(n - visible);
            let tile = ClipTile {
                id: SharedString::from(format!("tl-clip-{day_i}-{j}")),
                path,
                w: CLIP_W,
                h: CLIP_H,
                time: more.is_none().then(|| time_label(entry)).flatten(),
                caption: (!entry.is_moment() && more.is_none()).then(|| entry.text.clone()),
            };
            let mut tile = self.clip_tile(tile, cx);
            if let Some(more) = more {
                // Over the play button: a click here opens the Journal.
                tile = tile.child(
                    div()
                        .id(SharedString::from(format!("tl-clip-more-{day_i}")))
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme::rgb_a(8, 10, 14, 0.7))
                        .text_color(white())
                        .font_weight(theme::W_BOLD)
                        .text_size(px(18.))
                        .child(format!("+{more}"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.set_journal_view(true, cx);
                        })),
                );
            }
            row = row.child(tile);
        }
        row
    }

    /// Thumbnails of one day; the last tile shows "+N" when they do not fit.
    /// `small` when the day's replays are above them.
    fn day_tiles(&mut self, day_i: usize, day: &TimelineDay, max: usize, small: bool, cx: &mut Context<Self>) -> Option<Div> {
        if day.shots.is_empty() {
            return None;
        }
        let (tile_w, tile_h) = if small { (SMALL_TILE_W, SMALL_TILE_H) } else { (TILE_W, TILE_H) };
        let n = day.shots.len();
        let visible = if n > max { max - 1 } else { n };
        let mut row = div().flex().gap(px(TILE_GAP)).mt(px(8.));
        for (j, &idx) in day.shots.iter().take(visible).enumerate() {
            let Some(path) = self.shots.items.get(idx).map(|s| s.path.clone()) else { continue };
            let src = self.shots.thumb(&path);
            row = row.child(
                thumb_tile(SharedString::from(format!("tl-{day_i}-{j}")), src, true)
                    .flex_none()
                    .w(px(tile_w))
                    .h(px(tile_h))
                    .on_click(cx.listener(move |this, _, window, cx| this.shots_open_view(idx, window, cx))),
            );
        }
        if n > visible {
            let idx = day.shots[visible];
            if let Some(path) = self.shots.items.get(idx).map(|s| s.path.clone()) {
                let src = self.shots.thumb(&path);
                row = row.child(
                    thumb_tile(SharedString::from(format!("tl-{day_i}-more")), src, false)
                        .flex_none()
                        .w(px(tile_w))
                        .h(px(tile_h))
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(theme::rgb_a(8, 10, 14, 0.62))
                                .text_color(white())
                                .font_weight(theme::W_BOLD)
                                .text_size(px(if small { 14. } else { 16. }))
                                .child(format!("+{}", n - visible)),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| this.shots_open_view(idx, window, cx))),
                );
            }
        }
        Some(row)
    }
}

/// What one day of the list shows.
struct DayRow<'a> {
    day: &'a TimelineDay,
    this_year: i32,
    has_next: bool,
    is_best: bool,
    /// "2 replays" (opens the Journal).
    replays: Option<AnyElement>,
    /// "3 notes" (opens the Journal).
    notes: Option<AnyElement>,
    /// "4 achievements" (opens the list).
    achievements: Option<AnyElement>,
    /// The posters of the day's replays.
    clips: Option<Div>,
    tiles: Option<Div>,
    /// The icons of the day's unlocks.
    unlocks: Option<AnyElement>,
}

fn day_row(r: DayRow) -> Div {
    let DayRow { day, this_year, has_next, is_best, replays, notes, achievements, clips, tiles, unlocks } = r;
    let has_replays = replays.is_some();
    let sub = match (day.sessions, day.first_start) {
        (1, Some(t)) => t.format(trc!("time format", "%-I:%M %p")).to_string(),
        (0, _) => String::new(),
        (n, _) => tr!("{n} sessions", n),
    };
    let shots = match day.shots.len() {
        0 => None,
        n => Some(trn!(n, "{n} screenshot", "{n} screenshots")),
    };
    let played = (day.played_secs > 0.).then(|| format_playtime_minutes((day.played_secs / 60.).round().max(1.) as u64));
    let mut line = div().flex().items_center().flex_wrap().gap(px(6.)).text_size(px(13.6)).line_height(px(20.));
    if let Some(p) = played {
        line = line.child(div().text_color(theme::ink_a(0.72)).child(tr!("Played"))).child(div().font_weight(theme::W_BOLD).child(p));
    }
    if let Some(s) = shots {
        if day.played_secs > 0. {
            line = line.child(div().text_color(theme::ink_a(0.4)).child("·"));
        }
        line = line.child(div().text_color(theme::ink_a(0.72)).child(s));
    }
    if is_best {
        line = line.child(
            div()
                .ml(px(4.))
                .px(px(7.))
                .rounded(px(5.))
                .bg(theme::accent_tint())
                .text_size(px(11.5))
                .text_color(theme::accent())
                .child(tr!("Longest day")),
        );
    }
    line = line.children(replays).children(notes).children(achievements);
    div()
        .flex()
        .gap(px(GAP))
        .pb(px(ROW_GAP))
        .child(
            div()
                .flex_none()
                .w(px(DATE_W))
                .flex()
                .flex_col()
                .items_end()
                .child(
                    div()
                        .font_family(theme::font_heading())
                        .font_weight(theme::W_BOLD)
                        .text_size(px(14.4))
                        .line_height(px(20.))
                        .child(date_label(day, this_year)),
                )
                .child(div().text_size(px(12.)).text_color(theme::ink_a(0.52)).child(sub)),
        )
        .child(
            div()
                .relative()
                .flex_none()
                .w(px(RAIL_W))
                .child(
                    div()
                        .absolute()
                        .top(px(5.))
                        .left(px(2.))
                        .size(px(10.))
                        .rounded_full()
                        .when(has_replays, |d| d.border_2().border_color(theme::replay()))
                        .bg(match (has_replays, day.sessions > 0) {
                            (true, _) => theme::replay_alpha(0.2).into(),
                            (false, true) => theme::accent().into(),
                            (false, false) => theme::ink_a(0.4),
                        }),
                )
                .when(has_next, |d| {
                    d.child(div().absolute().top(px(20.)).bottom(px(-ROW_GAP)).left(px(6.)).w(px(2.)).bg(theme::ink_a(0.1)))
                }),
        )
        .child(div().flex_1().min_w_0().child(line).children(clips).children(tiles).children(unlocks))
}

/// Between two days far apart: how long the game was left, on a fainter rail.
fn pause_row(days: i64) -> Div {
    let text = match days {
        ..=13 => trn!(days, "{n} day without playing", "{n} days without playing"),
        14..=59 => trn!(days / 7, "{n} week without playing", "{n} weeks without playing"),
        _ => trn!(days / 30, "{n} month without playing", "{n} months without playing"),
    };
    div()
        .flex()
        .gap(px(GAP))
        .pb(px(ROW_GAP))
        .child(div().flex_none().w(px(DATE_W)))
        .child(
            div()
                .relative()
                .flex_none()
                .w(px(RAIL_W))
                .child(div().absolute().top_0().bottom(px(-ROW_GAP)).left(px(6.)).w(px(2.)).bg(theme::ink_a(0.04))),
        )
        .child(div().flex_1().min_w_0().text_size(px(12.)).line_height(px(16.)).text_color(theme::ink_a(0.38)).child(text))
}

/// The local time of an entry: "1:57 AM".
fn time_label(e: &Entry) -> Option<String> {
    let at = chrono::TimeZone::timestamp_millis_opt(&chrono::Local, e.at_ms()?).single()?;
    Some(at.format(trc!("time format", "%-I:%M %p")).to_string())
}

/// "Oct 7", or "Oct 7, 2025" outside the current year.
fn date_label(day: &TimelineDay, this_year: i32) -> String {
    day_label(day.date, this_year)
}

fn day_label(date: chrono::NaiveDate, this_year: i32) -> String {
    let (month, d) = (heronite_i18n::month_short(date.month()), date.day());
    if date.year() == this_year {
        tr!("{month} {d}", month, d)
    } else {
        tr!("{month} {d}, {year}", month, d, year = date.year())
    }
}
