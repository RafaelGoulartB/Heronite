use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_achievements::prefs::NoticeFields;
use heronite_achievements::{Achievement, Source};
use heronite_i18n::{tr, trn};

use super::{window, OverlayService, ICON_WAIT};
use crate::console::kit::{self, u};
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

/// How long a notice stays.
const SHOWN_FOR: Duration = Duration::from_millis(1800);
/// How long an achievement's notice stays.
const ACHIEVEMENT_FOR: Duration = Duration::from_secs(5);
/// Achievement notices waiting at most; more are summed up in one.
const QUEUE_MAX: usize = 4;
/// What a description line adds to the card's height (design px).
const DESCRIPTION_H: f32 = 20.;
const CHIPS_H: f32 = 28.;

#[derive(Clone)]
pub struct Notice {
    pub icon: Icon,
    pub title: String,
    pub sub: Option<String>,
    pub error: bool,
    /// Draws a level bar (0..=100+).
    pub volume: Option<u16>,
    /// A picture in place of the icon (an achievement's).
    pub image: Option<Arc<RenderImage>>,
    /// Colour of the sub line and the border (a rare achievement's tier).
    pub accent: Option<Hsla>,
    pub duration: Duration,
    pub achievement: bool,
    /// An achievement's description, on a line of its own.
    pub description: Option<String>,
    /// An achievement's badges (points, type, hardcore, set), on the last line.
    pub chips: Vec<Chip>,
    /// The unlocks it stands for, as (game, achievement): a desktop
    /// notification tells them when the notice cannot show.
    pub unlocks: Vec<(String, String)>,
}

/// A new unlock to show over the game.
#[derive(Debug, Clone)]
pub struct Unlock {
    pub achievement: Achievement,
    pub source: Source,
    /// The name of its Steam Achievement Set, when the game has more than one.
    pub group: Option<String>,
    /// The game's title, for the desktop notification that replaces the notice when it cannot show.
    pub game: String,
}

/// A badge on an achievement's notice.
#[derive(Debug, Clone, PartialEq)]
pub enum Chip {
    /// The share of players that have it, in its tier's colour when rare.
    Rarity(f32),
    /// "10 points", "250 XP".
    Points(String),
    Kind(String),
    Hardcore,
    Group(String),
}

impl Chip {
    pub fn text(&self) -> String {
        match self {
            Chip::Points(t) | Chip::Kind(t) | Chip::Group(t) => t.clone(),
            Chip::Hardcore => tr!("Hardcore").to_string(),
            Chip::Rarity(r) => crate::ui::achievements::percent_label(*r),
        }
    }
}

/// What an achievement's notice shows under its name: the lines `fields` ask for that `unlock`'s source gives.
#[derive(Debug, Clone, PartialEq)]
pub struct Details {
    /// The rarity shown (its badge comes first), which colours a rare one.
    pub rarity: Option<f32>,
    pub description: Option<String>,
    pub chips: Vec<Chip>,
}

impl Details {
    pub fn of(unlock: &Unlock, fields: NoticeFields) -> Self {
        let a = &unlock.achievement;
        let retro = unlock.source == Source::RetroAchievements;
        let rarity = a.rarity.filter(|_| fields.rarity);
        let description = Some(a.description.trim()).filter(|d| fields.description && !d.is_empty()).map(str::to_string);
        let mut chips: Vec<Chip> = rarity.map(Chip::Rarity).into_iter().collect();
        // Only RetroAchievements and Xenia (points) and Epic Games (XP) give them.
        match (a.points.filter(|_| fields.points), unlock.source) {
            (Some(n), Source::RetroAchievements | Source::Xenia) => chips.push(Chip::Points(trn!(n, "{n} point", "{n} points"))),
            (Some(n), Source::Epic) => chips.push(Chip::Points(tr!("{n} XP", n = n))),
            _ => {}
        }
        if let Some(kind) = a.kind.filter(|_| fields.kind && retro) {
            chips.push(Chip::Kind(crate::dialogs::achievements::kind_label(kind).to_string()));
        }
        if let Some(grade) = a.grade {
            chips.push(Chip::Kind(crate::ui::achievements::grade_label(grade).to_string()));
        }
        if fields.hardcore && retro && a.hardcore {
            chips.push(Chip::Hardcore);
        }
        if let Some(group) = unlock.group.as_ref().filter(|g| fields.group && !g.is_empty()) {
            chips.push(Chip::Group(group.clone()));
        }
        Self { rarity, description, chips }
    }
}

impl std::fmt::Debug for Notice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Notice").field("title", &self.title).field("sub", &self.sub).field("achievement", &self.achievement).finish()
    }
}

impl Notice {
    pub fn text(icon: Icon, title: impl Into<String>, error: bool) -> Self {
        Self {
            icon,
            title: title.into(),
            sub: None,
            error,
            volume: None,
            image: None,
            accent: None,
            duration: SHOWN_FOR,
            achievement: false,
            description: None,
            chips: Vec::new(),
            unlocks: Vec::new(),
        }
    }

    /// Height of the card, in design px: an achievement's grows with its lines.
    pub fn height(&self) -> f32 {
        window::NOTICE_H + if self.description.is_some() { DESCRIPTION_H } else { 0. } + if self.chips.is_empty() { 0. } else { CHIPS_H }
    }

    pub fn sub(mut self, sub: impl Into<String>) -> Self {
        let sub = sub.into();
        self.sub = (!sub.is_empty()).then_some(sub);
        self
    }

    pub fn volume(level: u16) -> Self {
        let icon = if level == 0 { Icon::VolumeOff } else { Icon::VolumeUp };
        Self { volume: Some(level), ..Self::text(icon, tr!("Volume"), false) }
    }

    /// An unlock's notice: "Achievement unlocked" above its name, then the lines of [`Details`]; the border takes the rarity's colour when it is rare.
    pub fn achievement(unlock: &Unlock, fields: NoticeFields, image: Option<Arc<RenderImage>>) -> Self {
        let d = Details::of(unlock, fields);
        let accent = d
            .rarity
            .filter(|r| *r < heronite_achievements::AchievementSet::RARE_BELOW)
            .map(|r| Hsla::from(theme::rarity_colour(theme::rarity_tier(r))));
        Self {
            image,
            accent,
            duration: ACHIEVEMENT_FOR,
            achievement: true,
            description: d.description,
            chips: d.chips,
            unlocks: vec![(unlock.game.clone(), unlock.achievement.name.clone())],
            ..Self::text(Icon::Trophy, unlock.achievement.name.clone(), false)
        }
        .sub(tr!("Achievement unlocked"))
    }

    /// The last of a long run of unlocks: one notice for all of `notices`.
    fn more_achievements(notices: Vec<Notice>) -> Self {
        let n = notices.len();
        Self {
            duration: ACHIEVEMENT_FOR,
            achievement: true,
            unlocks: notices.into_iter().flat_map(|n| n.unlocks).collect(),
            ..Self::text(Icon::Trophy, trn!(n, "{n} more achievement", "{n} more achievements"), false)
        }
    }
}

/// Made-up unlocks for the previews (Settings’ "Over the game" shows the first two, the debug notice one or all): from Steam with a set, from RetroAchievements in hardcore, from Epic Games, then plainer ones.
pub fn made_up_unlocks(icon: &str) -> Vec<Unlock> {
    let one = |source, name: &str, description: &str, rarity, points, group: Option<&str>| Unlock {
        achievement: Achievement {
            id: name.into(),
            name: name.into(),
            description: description.into(),
            icon: icon.into(),
            unlocked: true,
            unlocked_at: Some(chrono::Utc::now()),
            rarity,
            points,
            ..Default::default()
        },
        source,
        group: group.map(str::to_string),
        game: tr!("Heronite (test)").to_string(),
    };
    let mut retro =
        one(Source::RetroAchievements, tr!("Untouchable"), tr!("Beat the first boss without taking a hit."), Some(1.2), Some(25), None);
    retro.achievement.kind = Some(heronite_achievements::Kind::Missable);
    retro.achievement.hardcore = true;
    vec![
        one(Source::Steam, tr!("Treasure Hunter"), tr!("Open every chest in the old harbour."), Some(9.7), None, Some("The Pale Reach")),
        retro,
        one(Source::Epic, tr!("First Steps"), tr!("Finish the tutorial."), Some(68.4), Some(250), None),
        one(Source::Steam, tr!("Speed Demon"), "", None, None, None),
        one(Source::Steam, tr!("First Steps"), "", Some(40.), None, None),
        one(Source::Steam, tr!("Treasure Hunter"), "", Some(30.), None, None),
    ]
}

pub struct NoticeWindow {
    handle: WindowHandle<NoticeView>,
    /// Bumped by every notice; the timer of an older one does nothing.
    generation: u64,
    #[cfg(windows)]
    screen: Option<heronite_platform::overlay_window::Screen>,
    /// The notice on screen.
    shown: Notice,
}

/// Achievement notices waiting for the screen.
#[derive(Default)]
pub struct Queue {
    waiting: VecDeque<Notice>,
    /// Unlocks past [`QUEUE_MAX`], shown as one notice at the end (as itself when it is the only one).
    overflow: Vec<Notice>,
    /// Tickets handed out as unlocks come in, so the ones whose icon loads sooner still wait for those before them.
    next_ticket: u64,
    due: u64,
    ready: BTreeMap<u64, Notice>,
}

impl Queue {
    /// Holds a place for an unlock whose notice is being made.
    pub fn ticket(&mut self) -> u64 {
        self.next_ticket += 1;
        self.next_ticket - 1
    }

    /// The notice of `ticket` is ready: it goes in after the earlier ones. One that comes after the queue was emptied is given back.
    fn arrive(&mut self, ticket: u64, notice: Notice) -> Option<Notice> {
        if ticket < self.due {
            return Some(notice);
        }
        self.ready.insert(ticket, notice);
        while let Some(n) = self.ready.remove(&self.due) {
            self.push(n);
            self.due += 1;
        }
        None
    }

    fn push(&mut self, notice: Notice) {
        if self.waiting.len() < QUEUE_MAX {
            self.waiting.push_back(notice);
        } else {
            self.overflow.push(notice);
        }
    }

    fn next(&mut self) -> Option<Notice> {
        if let Some(n) = self.waiting.pop_front() {
            return Some(n);
        }
        match self.overflow.len() {
            0 => None,
            1 => self.overflow.pop(),
            _ => Some(Notice::more_achievements(std::mem::take(&mut self.overflow))),
        }
    }

    /// Empties the queue: the notices waiting, and the ones that arrived before an earlier one. Notices still being made are given back when they arrive ([`Self::arrive`]).
    pub fn drain(&mut self) -> Vec<Notice> {
        let mut out: Vec<Notice> = self.waiting.drain(..).collect();
        out.append(&mut self.overflow);
        out.extend(std::mem::take(&mut self.ready).into_values());
        self.due = self.next_ticket;
        out
    }
}

/// The unlocks of `notices` by game, in the order they came: one desktop notification each.
fn by_game(notices: impl IntoIterator<Item = Notice>) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for (game, name) in notices.into_iter().flat_map(|n| n.unlocks) {
        match out.iter_mut().find(|(g, _)| *g == game) {
            Some((_, names)) => names.push(name),
            None => out.push((game, vec![name])),
        }
    }
    out
}

impl OverlayService {
    /// Queues an achievement's notice (in the order of `ticket`): it shows when the screen is free.
    pub(super) fn queue_achievement(&mut self, ticket: u64, notice: Notice, layer: bool, cx: &mut Context<Self>) {
        if let Some(late) = self.achievement_queue.arrive(ticket, notice) {
            self.fall_back([late], cx);
            return;
        }
        if self.notice.is_none() {
            if let Some(next) = self.achievement_queue.next() {
                self.show_notice(next, layer, cx);
            }
        }
    }

    /// Tells the unlocks of `notices` in desktop notifications: the overlay could not show them. The ones lost within [`ICON_WAIT`] (the notices still being made when the queue emptied) go together, one notification per game.
    pub(super) fn fall_back(&mut self, notices: impl IntoIterator<Item = Notice>, cx: &mut Context<Self>) {
        let first = self.lost.is_empty();
        self.lost.extend(notices.into_iter().filter(|n| !n.unlocks.is_empty()));
        if !first || self.lost.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ICON_WAIT + Duration::from_millis(100)).await;
            this.update(cx, |this, _| {
                for (game, names) in by_game(std::mem::take(&mut this.lost)) {
                    log::info!("overlay: {} achievement notices could not show over {game}: sent to the desktop", names.len());
                    crate::services::achievements::notify_names(&game, &names);
                }
            })
            .ok();
        })
        .detach();
    }

    /// A Windows notice window that opened could not be placed and is gone: what it showed, and what waited for it, go to the desktop.
    // Only Windows' native notices fail after they open.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) fn notice_window_failed(&mut self, id: WindowId, cx: &mut Context<Self>) {
        let Some(failed) = self.notice.take_if(|n| n.handle.window_id() == id) else { return };
        let lost = self.achievement_queue.drain();
        self.fall_back(std::iter::once(failed.shown).chain(lost), cx);
    }

    pub(super) fn show_notice(&mut self, notice: Notice, layer: bool, cx: &mut Context<Self>) {
        // Windows: a topmost window would minimise a game in exclusive fullscreen.
        if layer && window::exclusive_fullscreen() {
            // The achievement on screen, cut short (it would show again after `notice`), goes with the rest.
            let old = self.notice.take();
            let cut = old.as_ref().map(|n| n.shown.clone()).filter(|shown| shown.achievement && !notice.achievement);
            let lost = self.achievement_queue.drain();
            self.fall_back(cut.into_iter().chain(std::iter::once(notice)).chain(lost), cx);
            if let Some(old) = old {
                let _ = old.handle.update(cx, |_, window, _| window.remove_window());
            }
            return;
        }
        // An achievement cut short by another notice shows again after it.
        if !notice.achievement {
            if let Some(shown) = self.notice.as_ref().map(|n| n.shown.clone()).filter(|n| n.achievement) {
                self.achievement_queue.waiting.push_front(shown);
            }
        }
        // Never reused: the timer of a notice dropped early must not end a later one.
        self.notice_generation += 1;
        let generation = self.notice_generation;
        let display = window::Display::current(cx, self.game_pid());
        // A Windows notice stays where it was placed: one for another monitor (the game's or the foreground window's moved) replaces it.
        #[cfg(windows)]
        if layer && self.notice.as_ref().is_some_and(|n| display.screen().is_some_and(|now| n.screen != Some(now))) {
            if let Some(old) = self.notice.take() {
                let _ = old.handle.update(cx, |_, window, _| window.remove_window());
            }
        }
        // A card of another height needs a window of its own.
        if self.notice.as_ref().is_some_and(|n| n.shown.height() != notice.height()) {
            if let Some(old) = self.notice.take() {
                let _ = old.handle.update(cx, |_, window, _| window.remove_window());
            }
        }
        let duration = notice.duration;
        let reused = self.notice.as_ref().is_some_and(|n| {
            let notice = notice.clone();
            n.handle
                .update(cx, |v, _, cx| {
                    v.notice = notice;
                    cx.notify();
                })
                .is_ok()
        });
        if reused {
            if let Some(n) = &mut self.notice {
                n.generation = generation;
                n.shown = notice;
            }
        } else {
            let scale = display.scale();
            let view = notice.clone();
            #[cfg(windows)]
            let screen = display.screen();
            match window::open_notice(cx, display, self.prefs.side, layer, notice.height(), |_, cx| {
                cx.new(|_| NoticeView { notice: view, scale })
            }) {
                Ok(handle) => {
                    self.notice = Some(NoticeWindow {
                        handle,
                        generation,
                        shown: notice,
                        #[cfg(windows)]
                        screen,
                    })
                }
                Err(e) => {
                    log::warn!("overlay: cannot show a notice: {e:#}");
                    // GNOME and gamescope have no layer-shell: their notices go to the desktop from now on.
                    if window::is_layer_shell_missing(&e) {
                        self.layer_shell = false;
                    }
                    // Its window is gone: the next notice opens a new one (else the achievements would wait for it forever).
                    self.notice = None;
                    let lost = self.achievement_queue.drain();
                    self.fall_back(std::iter::once(notice).chain(lost), cx);
                    return;
                }
            }
        }
        // Debug captures need the time to find the window (on Windows, the native one of `HERONITE_DEBUG_OVERLAY=layer` too).
        let debug = self.debug_window || (cfg!(windows) && crate::env::value("HERONITE_DEBUG_OVERLAY").is_some());
        let shown = if debug { duration * 6 } else { duration };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(shown).await;
            this.update(cx, |this, cx| {
                if this.notice.as_ref().is_some_and(|n| n.generation == generation) {
                    match this.achievement_queue.next() {
                        Some(next) => this.show_notice(next, layer, cx),
                        None => {
                            if let Some(n) = this.notice.take() {
                                let _ = n.handle.update(cx, |_, window, _| window.remove_window());
                            }
                        }
                    }
                }
            })
            .ok();
        })
        .detach();
    }
}

pub struct NoticeView {
    notice: Notice,
    /// Console scale of the display (the window itself is small).
    scale: f32,
}

impl Render for NoticeView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // Over the game, whatever the theme.
        theme::set_dark_only(true);
        kit::set_scale_value(self.scale);
        let n = &self.notice;
        let accent: Hsla = if n.error { theme::danger_text().into() } else { theme::text_primary().into() };
        let sub_colour: Hsla = n.accent.unwrap_or_else(|| theme::text_muted().into());
        let gold: Hsla = theme::achievement_gold().into();
        let text = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(u(6.))
            // An achievement's "Achievement unlocked" goes above its name.
            .when(n.achievement, |d| {
                d.children(n.sub.clone().map(|s| div().text_size(u(12.)).font_weight(theme::W_BOLD).text_color(gold).truncate().child(s)))
            })
            .child(div().text_size(u(16.)).font_weight(theme::W_BOLD).text_color(accent).truncate().child(n.title.clone()))
            .when(!n.achievement, |d| d.children(n.sub.clone().map(|s| div().text_size(u(13.)).text_color(sub_colour).truncate().child(s))))
            .children(n.description.clone().map(|d| div().text_size(u(13.)).text_color(theme::white_a(0.78)).truncate().child(d)))
            .when(!n.chips.is_empty(), |d| d.child(chips(&n.chips)))
            .children(n.volume.map(|v| {
                let fill = (f32::from(v.min(100)) / 100.).clamp(0., 1.);
                div()
                    .flex()
                    .items_center()
                    .gap(u(10.))
                    .child(
                        div()
                            .flex_1()
                            .h(u(6.))
                            .rounded_full()
                            .bg(theme::white_a(0.14))
                            .child(div().h_full().w(relative(fill)).rounded_full().bg(theme::console_btn_x())),
                    )
                    .child(div().w(u(40.)).text_size(u(13.)).text_color(theme::text_muted()).child(format!("{v}%")))
            }));
        let lead = match (&n.image, n.achievement) {
            (Some(image), _) => div()
                .flex_none()
                .size(u(44.))
                .rounded(u(10.))
                .overflow_hidden()
                .child(img(ImageSource::Render(image.clone())).size_full().object_fit(ObjectFit::Cover)),
            (None, true) => {
                div().flex_none().size(u(44.)).rounded(u(10.)).flex().items_center().justify_center().bg(gold.opacity(0.16)).child(icon(
                    n.icon,
                    u(26.),
                    gold,
                ))
            }
            (None, false) => div().flex_none().child(icon(n.icon, u(26.), accent)),
        };
        let border = match (n.accent, n.achievement) {
            (Some(c), _) => c.opacity(0.7),
            (None, true) => gold.opacity(0.45),
            (None, false) => theme::white_a(0.1),
        };
        div()
            .size_full()
            .font_family(theme::font_body())
            .flex()
            .items_center()
            .gap(u(14.))
            .px(u(18.))
            .rounded(u(18.))
            .bg(theme::overlay_fill())
            .border_1()
            .border_color(border)
            .child(lead)
            .child(text)
    }
}

/// The line of badges: the rarity in its tier's colour when rare, points in gold, hardcore in the danger colour, the rest muted; the set's name is cut when the line is full.
fn chips(chips: &[Chip]) -> Div {
    let gold: Hsla = theme::achievement_gold().into();
    let danger: Hsla = theme::danger_text().into();
    let mut line = div().flex().items_center().gap(u(6.)).overflow_hidden();
    for c in chips {
        let (fg, bg): (Hsla, Hsla) = match c {
            Chip::Rarity(r) if *r < heronite_achievements::AchievementSet::RARE_BELOW => {
                let tier: Hsla = theme::rarity_colour(theme::rarity_tier(*r)).into();
                (tier, tier.opacity(0.16))
            }
            Chip::Points(_) => (gold, gold.opacity(0.16)),
            Chip::Hardcore => (danger, danger.opacity(0.16)),
            Chip::Rarity(_) | Chip::Kind(_) | Chip::Group(_) => (theme::white_a(0.78), theme::white_a(0.1)),
        };
        let chip = div().px(u(8.)).py(u(2.)).rounded_full().bg(bg).text_size(u(12.)).text_color(fg).font_weight(theme::W_BOLD).truncate();
        let chip = if matches!(c, Chip::Group(_)) { chip.min_w_0() } else { chip.flex_none() };
        line = line.child(chip.child(c.text()));
    }
    line
}

#[cfg(test)]
mod tests {
    // Explicit imports: `use super::*` would bring in gpui's `test` macro and shadow `#[test]`.
    use super::{by_game, Notice, Queue, Unlock, QUEUE_MAX};
    use heronite_achievements::prefs::NoticeFields;
    use heronite_achievements::{Achievement, Source};

    fn unlock(source: Source, name: &str, rarity: Option<f32>) -> Unlock {
        Unlock {
            achievement: Achievement { name: name.into(), rarity, unlocked: true, ..Default::default() },
            source,
            group: None,
            game: "Game".into(),
        }
    }

    fn ach(name: impl AsRef<str>) -> Notice {
        Notice::achievement(&unlock(Source::Local, name.as_ref(), None), NoticeFields::default(), None)
    }

    fn names(notices: &[Notice]) -> Vec<&str> {
        notices.iter().flat_map(|n| &n.unlocks).map(|(_, a)| a.as_str()).collect()
    }

    #[test]
    fn an_emptied_queue_gives_back_every_unlock_it_held() {
        let mut q = Queue::default();
        let tickets: Vec<u64> = (0..8).map(|_| q.ticket()).collect();
        // The second icon is still loading: the ones after it wait in `ready`.
        assert!(q.arrive(tickets[0], ach("a0")).is_none());
        for (i, t) in tickets.iter().enumerate().skip(2) {
            assert!(q.arrive(*t, ach(format!("a{i}"))).is_none());
        }
        let shown = q.next().unwrap();
        assert_eq!(names(&[shown]), ["a0"]);
        let drained = q.drain();
        assert_eq!(names(&drained), ["a2", "a3", "a4", "a5", "a6", "a7"]);
        assert!(q.next().is_none());
        let late = q.arrive(tickets[1], ach("a1")).expect("made before the queue was emptied: given back");
        assert_eq!(names(&[late]), ["a1"]);
        let t = q.ticket();
        assert!(q.arrive(t, ach("new")).is_none(), "a new one queues as before");
        assert_eq!(q.next().map(|n| n.title), Some("new".to_string()));
    }

    #[test]
    fn an_emptied_queue_gives_back_what_waited_and_what_was_summed_up() {
        let mut q = Queue::default();
        for i in 0..7 {
            let t = q.ticket();
            assert!(q.arrive(t, ach(format!("a{i}"))).is_none());
        }
        assert_eq!(names(&[q.next().unwrap()]), ["a0"]);
        assert_eq!(names(&q.drain()), ["a1", "a2", "a3", "a4", "a5", "a6"]);
        assert!(q.next().is_none());
    }

    #[test]
    fn the_summed_up_notice_keeps_its_unlocks() {
        let mut q = Queue::default();
        for i in 0..7 {
            q.push(ach(format!("a{i}")));
        }
        let notices: Vec<Notice> = std::iter::from_fn(|| q.next()).collect();
        assert_eq!(names(&notices[QUEUE_MAX..]), ["a4", "a5", "a6"]);
        let mut other = unlock(Source::Epic, "e", None);
        other.game = "Other".into();
        let mut all = notices;
        all.insert(1, Notice::achievement(&other, NoticeFields::default(), None));
        all.push(Notice::text(crate::icons::Icon::VolumeUp, "Volume", false));
        let grouped = by_game(all);
        assert_eq!(grouped[0], ("Game".to_string(), ["a0", "a1", "a2", "a3", "a4", "a5", "a6"].map(String::from).to_vec()));
        assert_eq!(grouped[1], ("Other".to_string(), vec!["e".to_string()]));
        assert_eq!(grouped.len(), 2, "other notices stand for no unlock");
    }

    #[test]
    fn the_queue_keeps_a_few_and_sums_up_the_rest() {
        let mut q = Queue::default();
        for i in 0..7 {
            q.push(ach(format!("a{i}")));
        }
        let titles: Vec<String> = std::iter::from_fn(|| q.next()).map(|n| n.title).collect();
        assert_eq!(titles.len(), QUEUE_MAX + 1);
        assert_eq!(titles[..QUEUE_MAX], ["a0", "a1", "a2", "a3"]);
        assert_eq!(titles[QUEUE_MAX], "3 more achievements");
        assert!(q.next().is_none());
        for i in 0..=QUEUE_MAX {
            q.push(ach(format!("a{i}")));
        }
        let titles: Vec<String> = std::iter::from_fn(|| q.next()).map(|n| n.title).collect();
        assert_eq!(titles, ["a0", "a1", "a2", "a3", "a4"]);
    }
}
