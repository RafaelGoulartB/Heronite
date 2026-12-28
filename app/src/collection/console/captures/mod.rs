//! Local screenshots and saved journal clips for the focused game. Store
//! screenshots stay in their own viewer.
mod player;

use chrono::{Datelike, Local, TimeZone};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::journal::GameJournal;
use heronite_i18n::{tr, trn};
use heronite_media::Screenshot;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::super::replays::clip_length;
use super::super::CollectionView;
use crate::console::kit::{self, u};
use crate::console::list::Row;
use crate::console::pointer::{self, Clickable};
use crate::console::{hint, Btn, Hint, Pad};
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Media {
    Shot(usize, PathBuf),
    Clip(PathBuf),
}

impl Media {
    fn path(&self) -> &Path {
        match self {
            Self::Shot(_, path) | Self::Clip(path) => path,
        }
    }
}

struct Capture {
    media: Media,
    at: Option<i64>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Shots,
    Clips,
}

impl Filter {
    const ALL: [Filter; 3] = [Self::All, Self::Shots, Self::Clips];

    fn label(self) -> &'static str {
        match self {
            Self::All => tr!("All"),
            Self::Shots => tr!("Screenshots"),
            Self::Clips => tr!("Replays"),
        }
    }
}

#[derive(Default)]
pub(super) struct Captures {
    key: Option<SharedString>,
    epoch: u64,
    journal: Option<Arc<GameJournal>>,
    items: Vec<Capture>,
    shots: usize,
    filter: Filter,
    visible: Vec<usize>,
    pub(super) focus: usize,
    first_row: usize,
    gallery: bool,
    player: Option<player::Player>,
}

fn collect(shots: &[Screenshot], journal: Option<&GameJournal>) -> Vec<Capture> {
    let mut items: Vec<_> = shots
        .iter()
        .enumerate()
        .map(|(i, s)| Capture { media: Media::Shot(i, s.path.clone()), at: s.taken_at.map(|t| t as i64) })
        .collect();
    let mut seen = std::collections::HashSet::new();
    for entry in journal.into_iter().flat_map(|j| j.entries.iter().rev()) {
        let Some(path) = entry.clip.as_deref().map(Path::new) else { continue };
        if path.is_absolute() && heronite_media::is_video(path) && seen.insert(path) {
            items.push(Capture { media: Media::Clip(path.to_owned()), at: entry.at_ms() });
        }
    }
    items.sort_by_key(|c| std::cmp::Reverse(c.at));
    items
}

impl Captures {
    pub(super) fn playing(&self) -> bool {
        self.player.is_some()
    }

    pub(super) fn mixed(&self) -> bool {
        self.shots > 0 && self.shots < self.items.len()
    }

    fn select(&mut self, filter: Filter) {
        self.filter = if self.mixed() { filter } else { Filter::All };
        self.visible = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                matches!((self.filter, &c.media), (Filter::All, _) | (Filter::Shots, Media::Shot(..)) | (Filter::Clips, Media::Clip(_)))
                    .then_some(i)
            })
            .collect();
        self.focus = 0;
        self.first_row = 0;
    }

    fn refresh(&mut self, shots: &[Screenshot], journal: Option<&GameJournal>) {
        // New entries change positions, including the indices used by the screenshot viewer.
        let path = self.at(self.focus).map(|c| c.media.path().to_owned());
        let (focus, first) = (self.focus, self.first_row);
        self.shots = shots.len();
        self.items = collect(shots, journal);
        self.select(self.filter);
        self.focus = path
            .and_then(|p| self.visible.iter().position(|i| self.items[*i].media.path() == p))
            .unwrap_or_else(|| focus.min(self.visible.len().saturating_sub(1)));
        self.first_row = first.min(self.focus / COLS);
        self.gallery &= !self.items.is_empty();
    }

    pub(super) fn reset_filter(&mut self) {
        if self.filter != Filter::All {
            self.select(Filter::All);
        }
    }

    pub(super) fn filter_by(&mut self, dir: isize) {
        let i = self.filter as isize;
        self.select(Filter::ALL[(i + dir).rem_euclid(3) as usize]);
    }

    fn at(&self, i: usize) -> Option<&Capture> {
        self.items.get(*self.visible.get(i)?)
    }

    pub(super) fn shot_position(&self, index: usize) -> Option<usize> {
        self.visible.iter().position(|i| matches!(self.items[*i].media, Media::Shot(j, _) if j == index))
    }

    pub(super) fn focus(&mut self, i: usize) {
        self.focus = i;
    }

    pub(super) fn action(&self, key: &str) -> Option<Row> {
        if self.key.as_deref() != Some(key) || self.items.is_empty() {
            return None;
        }
        let mut parts = Vec::new();
        if self.shots > 0 {
            parts.push(trn!(self.shots, "{n} screenshot", "{n} screenshots"));
        }
        let clips = self.items.len() - self.shots;
        if clips > 0 {
            parts.push(trn!(clips, "{n} replay", "{n} replays"));
        }
        Some(Row::action("captures", tr!("Captures")).icon(Icon::PhotoCamera).desc(parts.join(" · ")))
    }

    pub(super) fn open(&mut self, i: usize) {
        let index = self.visible.get(i).copied().unwrap_or_default();
        self.gallery = true;
        self.select(Filter::All);
        self.focus(index);
    }
}

const COLS: usize = 3;
const ROWS: usize = 2;

fn grid_step(focus: usize, n: usize, pad: Pad) -> usize {
    match pad {
        Pad::Left => focus.saturating_sub(1),
        Pad::Right => (focus + 1).min(n.saturating_sub(1)),
        Pad::Up => focus.saturating_sub(COLS),
        Pad::Down if (focus / COLS + 1) * COLS < n => (focus + COLS).min(n - 1),
        _ => focus,
    }
}

impl CollectionView {
    pub(super) fn sync_captures(&mut self) {
        let key = self.selected.as_ref();
        let caps = &mut self.console.captures;
        let journal = self.journal.data.as_ref().filter(|_| key.is_some_and(|k| self.journal.is_for(k)));
        let same = match (&caps.journal, journal) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if caps.key.as_ref() != key {
            *caps = Captures { key: key.cloned(), ..Default::default() };
        } else if caps.epoch == self.shots.epoch && same {
            return;
        }
        let shots = if self.shots.game.as_ref() == key { self.shots.items.as_slice() } else { &[] };
        caps.epoch = self.shots.epoch;
        caps.journal = journal.cloned();
        caps.refresh(shots, journal.map(Arc::as_ref));
    }

    pub(super) fn capture_count(&self, key: &SharedString) -> usize {
        let caps = &self.console.captures;
        if caps.key.as_ref() == Some(key) {
            caps.visible.len()
        } else {
            0
        }
    }

    pub(super) fn capture_open(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.console.captures.at(i) else { return };
        match &c.media {
            Media::Shot(j, _) => {
                self.shots_open_view(*j, window, cx);
                self.shots.fit = true;
            }
            Media::Clip(path) => self.play_capture(path.clone(), 0., window, cx),
        }
    }

    /// A thumbnail, date and (for clips) a play marker and running time.
    pub(super) fn capture_thumb(&mut self, i: usize, w: f32, h: f32, focused: bool) -> Div {
        let Some(c) = self.console.captures.at(i) else { return div() };
        let clip = matches!(c.media, Media::Clip(_));
        let path = c.media.path();
        let at = c.at.and_then(|ms| Local.timestamp_millis_opt(ms).single()).map(|dt| {
            let date = tr!("{month} {d}, {year}", month = heronite_i18n::month_short(dt.month()), d = dt.day(), year = dt.year());
            format!("{date}  {}", dt.format(heronite_i18n::time_pattern()))
        });
        let src = self.shots.thumb(path);
        let duration = if clip { self.shots.clip_seconds(path).map(clip_length) } else { None };
        let badge = |text: String| {
            div()
                .bg(theme::black_a(0.72))
                .rounded(u(5.))
                .px(u(6.))
                .py(u(2.))
                .text_size(u(13.))
                .font_weight(theme::W_500)
                .text_color(white())
                .child(text)
        };
        div()
            .relative()
            .flex_none()
            .w(u(w))
            .h(u(h))
            .rounded(u(12.))
            .overflow_hidden()
            .bg(kit::ink(0.08))
            .border_3()
            .border_color(if focused { theme::console_focus().into() } else { transparent_black() })
            .when(focused, |d| d.shadow(kit::shadow(0.5, 8., 24.)))
            .children(src.map(|s| img(s).size_full().rounded(u(9.)).object_fit(ObjectFit::Cover)))
            .when(clip, |d| {
                d.child(
                    div().absolute().inset_0().flex().items_center().justify_center().child(
                        div()
                            .size(u(42.))
                            .rounded_full()
                            .bg(theme::black_a(0.64))
                            .border_1()
                            .border_color(theme::white_a(0.65))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(Icon::PlayArrow, u(26.), white())),
                    ),
                )
            })
            .child(
                div()
                    .absolute()
                    .left(u(8.))
                    .right(u(8.))
                    .bottom(u(8.))
                    .flex()
                    .justify_between()
                    .children(at.map(badge))
                    .children(duration.map(badge)),
            )
    }

    pub(super) fn capture_filters(&self) -> Div {
        let caps = &self.console.captures;
        let mut bar = div().flex().items_center().gap(u(8.));
        if caps.mixed() {
            for (i, f) in Filter::ALL.iter().enumerate() {
                let active = *f == caps.filter;
                let presses: Vec<_> = pointer::repeat(Pad::Y, (i + 3 - caps.filter as usize) % 3).collect();
                bar = bar.child(
                    div()
                        .px(u(14.))
                        .py(u(6.))
                        .rounded_full()
                        .text_size(u(16.))
                        .bg(if active { theme::accent_tint() } else { kit::ink(0.055) })
                        .text_color(if active { theme::accent() } else { theme::text_primary() })
                        .font_weight(if active { theme::W_BOLD } else { theme::W_500 })
                        .child(f.label())
                        .on_pads(presses),
                );
            }
        }
        bar
    }

    pub(super) fn capture_grid(&mut self) -> Div {
        let caps = &mut self.console.captures;
        let n = caps.visible.len();
        caps.focus = caps.focus.min(n.saturating_sub(1));
        let total = n.div_ceil(COLS);
        let row = caps.focus / COLS;
        caps.first_row = caps.first_row.clamp((row + 1).saturating_sub(ROWS), row).min(total.saturating_sub(ROWS));
        let (focus, first) = (caps.focus, caps.first_row);
        let width = (kit::vw() - 92.).min(1300.);
        let w = (width - 16. * (COLS as f32 - 1.)) / COLS as f32;
        let mut grid = div().flex().flex_col().gap(u(16.)).px(u(46.)).pt(u(18.)).child(
            div()
                .w(u(width))
                .flex()
                .justify_between()
                .items_center()
                .child(self.capture_filters())
                .child(kit::kicker(&format!("{} / {n}", focus + 1))),
        );
        for r in first..(first + ROWS).min(total) {
            let mut line = div().flex().gap(u(16.));
            for i in r * COLS..((r + 1) * COLS).min(n) {
                let pads = pointer::focus_or_activate(pointer::along(focus, i, Pad::Left, Pad::Right));
                line = line.child(self.capture_thumb(i, w, w * 9. / 16., i == focus).on_pads(pads));
            }
            grid = grid.child(line);
        }
        grid.flex_1().min_h_0()
    }

    pub(super) fn capture_grid_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let caps = &mut self.console.captures;
        match pad {
            Pad::Left | Pad::Right | Pad::Up | Pad::Down => caps.focus = grid_step(caps.focus, caps.visible.len(), pad),
            Pad::A => {
                let i = caps.focus;
                self.capture_open(i, window, cx);
            }
            Pad::Y => caps.filter_by(1),
            _ => return false,
        }
        true
    }

    pub(super) fn capture_layer(&mut self) -> Option<AnyElement> {
        let caps = &self.console.captures;
        if let Some(p) = &caps.player {
            return Some(p.render());
        }
        if !caps.gallery {
            return None;
        }
        let name = caps.key.as_ref().and_then(|k| self.lib.as_ref()?.get(k)).map(|g| g.title.clone()).unwrap_or_default();
        Some(
            div()
                .size_full()
                .relative()
                .flex()
                .flex_col()
                .bg(theme::console_bg())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(20.))
                        .px(u(46.))
                        .pt(u(38.))
                        .child(kit::title(tr!("Captures"), 32.))
                        .child(kit::kicker(&name).truncate()),
                )
                .child(self.capture_grid())
                .children(self.shot_viewer())
                .into_any_element(),
        )
    }

    pub(super) fn capture_hints(&self) -> Option<Vec<Hint>> {
        let caps = &self.console.captures;
        if let Some(p) = &caps.player {
            return Some(p.hints());
        }
        if !caps.gallery {
            return None;
        }
        if let Some(hints) = self.shot_viewer_hints() {
            return Some(hints);
        }
        let mut h = vec![hint(Btn::A, tr!("Open"))];
        if caps.mixed() {
            h.push(hint(Btn::Bumpers, tr!("Filter")));
        }
        h.push(hint(Btn::B, tr!("Back")));
        Some(h)
    }

    pub(super) fn capture_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.console.captures.player.is_some() {
            self.player_pad(pad, window, cx);
            return true;
        }
        if !self.console.captures.gallery {
            return false;
        }
        if self.shot_viewer_pad(pad) || self.capture_grid_pad(pad, window, cx) {
            return true;
        }
        match pad {
            Pad::LB | Pad::RB => self.console.captures.filter_by(pad.dir()),
            Pad::B => {
                self.console.captures.gallery = false;
                self.console.captures.reset_filter();
            }
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{collect, grid_step, Captures, Filter, GameJournal, Media, Pad, Screenshot};
    use heronite_data::journal::Entry;

    #[test]
    fn mixed_gallery_keeps_the_actual_screenshot_index_and_only_local_replays() {
        let shot = |n: i64| Screenshot {
            id: n.to_string(),
            path: format!("{n}.png").into(),
            name: format!("{n}.png"),
            taken_at: Some(n as f64 * 1000.),
        };
        let path = std::env::temp_dir().join("clip.mp4");
        let entry = |n: i64, s: &str| Entry::new(chrono::DateTime::from_timestamp(n, 0), "", None, "overlay").with_clip(s.into());
        let journal = GameJournal {
            entries: vec![
                entry(1, path.to_str().unwrap()),
                entry(2, path.to_str().unwrap()),
                entry(4, "https://example.org/clip.mp4"),
                entry(5, "relative.mp4"),
            ],
            ..Default::default()
        };
        let mut caps = Captures { items: collect(&[shot(1), shot(3)], Some(&journal)), shots: 2, ..Default::default() };
        caps.select(Filter::All);
        assert_eq!(caps.visible.len(), 3);
        assert_eq!(caps.shot_position(1), Some(0));
        assert_eq!(caps.shot_position(0), Some(2));
        assert_eq!(caps.at(1).unwrap().media, Media::Clip(path));
        caps.filter_by(1);
        assert_eq!(caps.visible.len(), 2);
        assert_eq!(caps.shot_position(0), Some(1));
        caps.filter_by(1);
        assert_eq!(caps.visible.len(), 1);
        assert_eq!(caps.at(0).unwrap().at, Some(2000));
        caps.filter_by(1);
        assert_eq!(caps.visible.len(), 3);
        caps.open(2);
        caps.refresh(&[shot(0), shot(1), shot(3), shot(5)], Some(&journal));
        assert_eq!(caps.focus, 3);
        assert_eq!(caps.shot_position(1), Some(caps.focus));
        caps.filter_by(1);
        caps.reset_filter();
        assert_eq!(caps.visible.len(), 5);
    }

    #[test]
    fn replays_alone_are_visible_and_grid_reaches_a_partial_last_row() {
        let path = std::env::temp_dir().join("clip.mp4");
        let entry = Entry::new(None, "", None, "overlay").with_clip(path.display().to_string());
        let journal = GameJournal { entries: vec![entry], ..Default::default() };
        let mut caps = Captures { items: collect(&[], Some(&journal)), ..Default::default() };
        caps.select(Filter::Shots);
        assert_eq!(caps.at(0).unwrap().media, Media::Clip(path));
        assert_eq!(grid_step(2, 4, Pad::Down), 3);
        assert_eq!(grid_step(3, 4, Pad::Right), 3);
        assert_eq!(grid_step(3, 4, Pad::Up), 0);
        assert_eq!(grid_step(0, 0, Pad::Right), 0);
    }
}
