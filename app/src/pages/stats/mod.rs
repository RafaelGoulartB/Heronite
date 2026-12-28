mod album;
mod album_panels;
mod backlog;
mod compute;
mod console;
mod desktop;
mod discoveries;
mod facts;
mod journeys;
mod load;
mod marks;
mod months;
mod palette;
mod plans;
mod review;
mod sections;
mod sheet;
mod tabs;
mod tip;
mod viewer;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::{Datelike, Local, NaiveDate, NaiveDateTime};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::stats::{
    self, fmt_hours_short, fmt_secs, month_short, GameSheet, History, Journeys, Period, Span, Stats, StatsPrefs, TOP_N,
};
use heronite_data::Library;
use heronite_i18n::{n_, tr};
use heronite_media::ThumbnailCache;

use super::{PageCtx, PageEvent};
use crate::console::motion::{Axis, Glide};
use crate::services::widgets::Covers;
use crate::theme;
use compute::{derive, Derived};
use tabs::Tab;

const WEEKDAYS_PLURAL: [&str; 7] =
    [n_!("Mondays"), n_!("Tuesdays"), n_!("Wednesdays"), n_!("Thursdays"), n_!("Fridays"), n_!("Saturdays"), n_!("Sundays")];
const WEEKDAYS_ON: [&str; 7] = [
    n_!("on Mondays"),
    n_!("on Tuesdays"),
    n_!("on Wednesdays"),
    n_!("on Thursdays"),
    n_!("on Fridays"),
    n_!("on Saturdays"),
    n_!("on Sundays"),
];
const DAY_PARTS: [&str; 4] = [n_!("Night"), n_!("Morning"), n_!("Afternoon"), n_!("Evening")];

/// Short labels for the six-hour ticks on the activity charts.
fn hour_tick(quarter: usize) -> &'static str {
    if heronite_i18n::clock_24h() {
        ["00", "06", "12", "18"][quarter]
    } else {
        ["12 AM", "6 AM", "12 PM", "6 PM"][quarter]
    }
}

fn usual_start(hour: u32) -> String {
    tr!("around {time}", time = heronite_data::sessions::time_text(hour, 0))
}

/// "Mon" (Monday = 0).
fn weekday(d: usize) -> &'static str {
    heronite_i18n::weekday_short(d as u32)
}

/// "Monday" (Monday = 0).
fn weekday_long(d: usize) -> &'static str {
    heronite_i18n::weekday_name(d as u32)
}

/// "Mondays" (Monday = 0).
fn weekday_plural(d: usize) -> &'static str {
    heronite_i18n::tr(WEEKDAYS_PLURAL[d % 7])
}

/// "on Mondays" (Monday = 0).
fn weekday_on(d: usize) -> &'static str {
    heronite_i18n::tr(WEEKDAYS_ON[d % 7])
}

/// Name and hours of part of the day (0 = night).
fn day_part(i: usize) -> (&'static str, &'static str) {
    let ranges = if heronite_i18n::clock_24h() {
        ["0–6h", "6–12h", "12–18h", "18–24h"]
    } else {
        ["12 AM–6 AM", "6 AM–12 PM", "12 PM–6 PM", "6 PM–12 AM"]
    };
    (heronite_i18n::tr(DAY_PARTS[i]), ranges[i])
}

/// A name in the middle of a sentence (Portuguese and Spanish write weekdays
/// and months in lower case, German keeps the capital).
fn in_text(name: &str) -> String {
    if heronite_i18n::current().lowercase_names() {
        name.to_lowercase()
    } else {
        name.to_string()
    }
}

/// "October 2026".
fn month_year(d: NaiveDate) -> String {
    tr!("{month} {year}", month = stats::month_name(d.month()), year = d.year())
}

#[derive(Clone, Debug)]
pub(super) struct Shot {
    pub path: PathBuf,
    pub at: NaiveDateTime,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Hover {
    Bar(usize),
    Heat(usize, usize),
    Day(NaiveDate),
    Game(usize),
    Genre(usize),
    Source(usize),
    Part(usize),
}

pub struct StatsPage {
    app: heronite_data::AppPaths,
    prefs: StatsPrefs,
    covers: Covers,
    lib: Option<Arc<Library>>,
    loading: Option<Arc<Library>>,
    art: crate::images::ArtChains,
    history: Option<Arc<History>>,
    shots: Option<Arc<HashMap<usize, Vec<Shot>>>>,
    thumb_cache: Option<ThumbnailCache>,
    thumbs: HashMap<PathBuf, Option<PathBuf>>,
    thumb_queue: std::collections::VecDeque<PathBuf>,
    thumb_loading: bool,
    tab: Tab,
    period: Period,
    stats: Option<Arc<Stats>>,
    journeys: Option<Arc<Journeys>>,
    jv: journeys::JourneyView,
    backlog: Arc<backlog::BacklogData>,
    facts: Arc<facts::GameFacts>,
    months: Arc<Vec<compute::MonthExtra>>,
    memories: Arc<compute::Memories>,
    job: u64,
    computed_on: Option<NaiveDate>,
    insights: Option<Arc<Vec<stats::Insight>>>,
    milestones: Option<Arc<Vec<stats::Milestone>>>,
    show_hidden: bool,
    queue_sort: backlog::QueueSort,
    year_summary: Option<(i32, f64, Vec<usize>)>,
    derived: Arc<Derived>,
    hover: Option<Hover>,
    show_all: bool,
    scroll: ScrollHandle,
    strip: Glide,
    review: Option<review::Review>,
    review_wanted: Option<i32>,
    album: Option<Arc<album::AlbumView>>,
    album_game: Option<usize>,
    album_more: bool,
    moment_open: Option<usize>,
    lightbox: Option<viewer::Lightbox>,
    planner: Option<plans::Planner>,
    sheet: Option<Arc<GameSheet>>,
    sheet_scroll: ScrollHandle,
    focus: FocusHandle,
    console_scroll: ScrollHandle,
    debug: Debug,
}

#[derive(Default)]
struct Debug {
    scroll: Option<f32>,
    card: Option<usize>,
    sheet: Option<usize>,
    lane: Option<usize>,
    photo: Option<usize>,
    plan: Option<usize>,
    planned: Option<usize>,
    applied: bool,
}

impl EventEmitter<PageEvent> for StatsPage {}

impl Focusable for StatsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

impl StatsPage {
    pub fn new(_ctx: PageCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ctx = _ctx;
        let covers = Covers::new(&ctx.data_paths, &ctx.app, cx, |this: &mut Self| &mut this.covers);
        let page = crate::env::value("HERONITE_DEBUG_PAGE").unwrap_or_default();
        let mut parts = page.split(':').skip(1);
        let span = match parts.next() {
            Some("week") => Span::Week,
            Some("year") => Span::Year,
            Some("all") => Span::All,
            _ => Span::Month,
        };
        let review_wanted = (parts.next() == Some("review")).then(|| {
            let slide = parts.next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(1);
            review::set_debug_slide(slide);
            today().year()
        });
        let debug = Debug {
            scroll: crate::env::parse("HERONITE_DEBUG_STATS_SCROLL"),
            card: crate::env::parse("HERONITE_DEBUG_STATS_CARD"),
            sheet: crate::env::parse("HERONITE_DEBUG_STATS_SHEET"),
            lane: crate::env::parse("HERONITE_DEBUG_STATS_OPEN"),
            photo: crate::env::parse("HERONITE_DEBUG_STATS_PHOTO"),
            plan: crate::env::parse("HERONITE_DEBUG_STATS_PLAN"),
            planned: crate::env::parse("HERONITE_DEBUG_STATS_PLANNED"),
            applied: false,
        };
        let prefs = StatsPrefs::load(&ctx.app);
        let tab = crate::env::value("HERONITE_DEBUG_STATS_TAB")
            .or_else(|| prefs.tab.clone())
            .and_then(|t| Tab::from_id(&t))
            .unwrap_or(Tab::Overview);
        let focus = cx.focus_handle();
        if review_wanted.is_some() {
            focus.focus(window, cx);
        }
        Self {
            app: ctx.app.clone(),
            prefs,
            covers,
            lib: None,
            loading: None,
            art: Default::default(),
            history: None,
            shots: None,
            thumb_cache: None,
            thumbs: HashMap::new(),
            thumb_queue: Default::default(),
            thumb_loading: false,
            tab,
            period: tabs::period_for(tab, Period::of(span, today())),
            stats: None,
            journeys: None,
            jv: Default::default(),
            backlog: Arc::default(),
            facts: Arc::default(),
            months: Arc::default(),
            memories: Arc::default(),
            job: 0,
            computed_on: None,
            insights: None,
            milestones: None,
            show_hidden: false,
            queue_sort: Default::default(),
            year_summary: None,
            derived: Arc::default(),
            hover: None,
            show_all: false,
            scroll: ScrollHandle::new(),
            strip: Glide::new(Axis::X),
            review: None,
            review_wanted,
            album: None,
            album_game: None,
            album_more: false,
            moment_open: None,
            lightbox: None,
            planner: None,
            sheet: None,
            sheet_scroll: ScrollHandle::new(),
            focus,
            console_scroll: ScrollHandle::new(),
            debug,
        }
    }

    fn go(&mut self, period: Period, cx: &mut Context<Self>) {
        self.period = period;
        self.show_all = false;
        self.moment_open = None;
        self.recompute(cx);
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.strip.reset();
        cx.notify();
    }

    fn set_span(&mut self, span: Span, cx: &mut Context<Self>) {
        let today = today();
        let anchor = if self.period.span == Span::All || self.period.contains(today) { today } else { self.period.start };
        self.go(Period::of(span, anchor), cx);
    }

    fn can_prev(&self) -> bool {
        self.period.span != Span::All && self.history.as_ref().and_then(|h| h.since).is_some_and(|s| s < self.period.start)
    }

    fn can_next(&self) -> bool {
        self.period.span != Span::All && self.period.end <= today()
    }

    fn game_key(&self, game: usize) -> Option<SharedString> {
        self.lib.as_ref()?.games.get(game).map(|g| SharedString::from(g.key.clone()))
    }

    fn game_title(&self, game: usize) -> String {
        self.lib.as_ref().and_then(|l| l.games.get(game)).map_or_else(String::new, |g| g.title.clone())
    }

    /// Cover of `game` at `w`x`h` logical px.
    fn cover(&mut self, game: usize, w: f32, h: f32, window: &Window) -> Option<ImageSource> {
        let key = self.game_key(game)?;
        let chain = self.art.cover(&key);
        if chain.is_empty() {
            return None;
        }
        self.covers.get_chain(&key, &chain, w, h, window.scale_factor())
    }

    /// Wide art of `game` cropped to `w`x`h`; the cover when the game has none.
    fn art(&mut self, game: usize, w: f32, h: f32, window: &Window) -> Option<ImageSource> {
        let key = self.game_key(game)?;
        let scale = window.scale_factor();
        let stage = self.art.stage(&key);
        if !stage.is_empty() {
            self.covers.get_art(&key, &stage, w, h, scale)
        } else {
            let chain = self.art.cover(&key);
            if chain.is_empty() {
                return None;
            }
            self.covers.get_art(&format!("{key}/cover"), &chain, w, h, scale)
        }
    }

    /// Blurred wide art of `game` for a background of `w`x`h` logical px.
    fn blurred(&mut self, game: usize, w: f32, h: f32) -> Option<ImageSource> {
        let key = self.game_key(game)?;
        let stage = self.art.stage(&key);
        let chain = if !stage.is_empty() { stage } else { self.art.cover(&key) };
        if chain.is_empty() {
            return None;
        }
        self.covers.get_blurred(&key, &chain, w, h, 34., 1.6)
    }

    pub fn hidden(&mut self, window: &mut Window) {
        self.covers.release(window);
        // Drop the library and derived snapshots while Statistics is off screen
        // so reloading the Collection never pins an old 40k-game copy.
        self.lib = None;
        self.loading = None;
        self.art.clear();
        self.history = None;
        self.shots = None;
        self.stats = None;
        self.journeys = None;
        self.insights = None;
        self.milestones = None;
        self.derived = Arc::default();
        self.backlog = Arc::default();
        self.facts = Arc::default();
        self.months = Arc::default();
        self.memories = Arc::default();
        self.album = None;
        self.sheet = None;
        self.review = None;
        crate::trim_heap_later();
    }

    /// Shows the Year in review of `year` (once the history is read).
    pub fn open_review(&mut self, year: i32, cx: &mut Context<Self>) {
        let (Some(h), Some(lib)) = (&self.history, &self.lib) else {
            self.review_wanted = Some(year);
            return;
        };
        self.review = Some(review::Review::new(year, h, lib, self.shots.as_deref(), cx));
        self.hover = None;
        cx.notify();
    }

    fn close_review(&mut self, cx: &mut Context<Self>) {
        self.review = None;
        cx.notify();
    }

    /// Saves [`StatsPrefs`] off the UI thread.
    fn save_prefs(&self, cx: &mut Context<Self>) {
        let (prefs, app) = (self.prefs.clone(), self.app.clone());
        cx.background_spawn(async move {
            if let Err(err) = prefs.save(&app) {
                log::warn!("saving the Statistics choices: {err:#}");
            }
        })
        .detach();
    }

    /// Debug hooks that need a laid-out page (scroll positions).
    fn apply_debug(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.debug.applied || self.stats.is_none() {
            return;
        }
        // The Album needs the screenshot listing, read after the history.
        if self.tab == Tab::Album && self.album.is_none() && (self.debug.lane.is_some() || self.debug.photo.is_some()) {
            window.request_animation_frame();
            return;
        }
        if let (Some(n), Some(j)) = (self.debug.lane, &self.journeys) {
            self.jv.open = j.lanes.get(n).map(|l| l.game);
        }
        if let (Some(n), Some(a)) = (self.debug.lane, &self.album) {
            self.moment_open = (n < a.moments.len()).then_some(n);
        }
        if let Some(a) = self.album.clone().filter(|a| !a.photos.is_empty()) {
            if let Some(n) = self.debug.photo.take() {
                self.lightbox = Some(viewer::Lightbox { photos: a.photos.clone(), index: n.min(a.photos.len() - 1) });
            }
        }
        if (self.debug.plan.is_some() || self.debug.planned.is_some()) && !self.facts.ready() {
            window.request_animation_frame();
            return;
        }
        if let Some(n) = self.debug.planned.take() {
            let year = today().year();
            let keys: Vec<String> =
                self.facts.with(&["plan-to-play"]).into_iter().take(n).filter_map(|g| self.game_key(g).map(|k| k.to_string())).collect();
            self.prefs.plans.insert(year, keys);
        }
        if let Some(slot) = self.debug.plan.take() {
            self.open_planner(today().year(), slot, window, cx);
        }
        if let (Some(n), Some(st), Some(h)) = (self.debug.sheet.take(), &self.stats, &self.history) {
            if let Some(g) = st.games.get(n) {
                self.sheet = Some(Arc::new(stats::game_sheet(h, g.game, self.period, today())));
            }
        }
        if self.debug.scroll.is_none() && self.debug.card.is_none() {
            self.debug.applied = true;
            return;
        }
        if self.scroll.max_offset().y <= px(0.) {
            window.request_animation_frame();
            return;
        }
        self.debug.applied = true;
        if let Some(y) = self.debug.scroll {
            self.scroll.set_offset(point(px(0.), -px(y)));
        }
        if let Some(card) = self.debug.card {
            self.strip.jump(crate::console::motion::Goal::Start(card));
        }
        window.request_animation_frame();
    }
}

// ---------------------------------------------------------------- texts

fn day_label(d: NaiveDate) -> String {
    let wd = weekday(d.weekday().num_days_from_monday() as usize);
    if d.year() == today().year() {
        tr!("{weekday}, {month} {day}", weekday = wd, month = month_short(d.month()), day = d.day())
    } else {
        tr!("{weekday}, {month} {day}, {year}", weekday = wd, month = month_short(d.month()), day = d.day(), year = d.year())
    }
}

/// "Mar 14".
fn short_date(d: NaiveDate) -> String {
    tr!("{month} {day}", month = month_short(d.month()), day = d.day())
}

/// "Mar 14, 2025".
fn full_date(d: NaiveDate) -> String {
    tr!("{month} {day}, {year}", month = month_short(d.month()), day = d.day(), year = d.year())
}

/// "today", "yesterday", "3 days ago", "Oct 2", "Oct 2, 2025".
fn when_label(at: NaiveDateTime) -> String {
    let (d, today) = (at.date(), today());
    match (today - d).num_days() {
        0 => tr!("today").into(),
        1 => tr!("yesterday").into(),
        n @ 2..=6 => tr!("{n} days ago", n),
        _ if d.year() == today.year() => short_date(d),
        _ => full_date(d),
    }
}

fn bucket_label(span: Span, start: NaiveDate, end: NaiveDate) -> String {
    match span {
        Span::Week | Span::Month => day_label(start),
        _ if (end - start).num_days() > 31 => start.year().to_string(),
        _ => month_year(start),
    }
}

fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The change against the previous period once this one is over, its total
/// while this one is still running.
fn compare_line(st: &Stats) -> (String, Option<Rgba>) {
    let Some(prev) = st.prev_secs else {
        let recorded: f64 = st.heat.iter().flatten().sum();
        return (tr!("{time} in recorded sessions", time = fmt_hours_short(recorded)), None);
    };
    let name = st.period.prev().map(|p| p.short_name()).unwrap_or_default();
    let over = st.period.end <= today();
    if prev <= 0. {
        (tr!("Nothing played in {name}", name), None)
    } else if over {
        let change = (st.total_secs / prev - 1.) * 100.;
        if change.abs() < 1. {
            (tr!("Same as {name}", name), None)
        } else if change > 0. {
            (tr!("\u{25b2} {pct}% vs {name}", pct = format!("{change:.0}"), name), Some(theme::success()))
        } else {
            (tr!("\u{25bc} {pct}% vs {name}", pct = format!("{:.0}", -change), name), Some(theme::danger_text()))
        }
    } else {
        (tr!("{name}: {time}", name = capitalised(&name), time = fmt_secs(prev)), None)
    }
}

/// Change against the previous period as a signed percentage (`None` for
/// all time or when nothing was played before).
fn change_pct(st: &Stats) -> Option<f64> {
    let prev = st.prev_secs.filter(|p| *p > 0.)?;
    Some((st.total_secs / prev - 1.) * 100.)
}

/// Axis step and top (hours) for a chart whose tallest bar is `max_h`.
fn nice_axis(max_h: f64) -> (f64, f64) {
    const STEPS: [f64; 13] = [0.25, 0.5, 1., 2., 3., 5., 10., 20., 25., 50., 100., 200., 500.];
    let step = STEPS.into_iter().find(|s| (max_h / s).ceil() <= 4.).unwrap_or(1000.);
    (step, ((max_h / step).ceil()).max(1.) * step)
}

fn axis_label(h: f64) -> String {
    if h == 0. {
        "0".into()
    } else if h < 1. {
        tr!("{m}m", m = (h * 60.).round())
    } else if h.fract() == 0. {
        tr!("{h}h", h)
    } else {
        tr!("{h}h", h = heronite_i18n::decimal(h, 1))
    }
}

/// Colour of chart slot `slot` (see `Stats::series`); `None` = "Other".
fn series_color(slot: Option<usize>) -> Hsla {
    match slot {
        Some(i) if i < TOP_N => theme::chart_series(i).into(),
        _ => theme::chart_other(),
    }
}

/// Hours with the minutes only below 100 h ("711h", "62h 11m").
fn hours_text(secs: f64) -> String {
    if secs >= 100. * 3600. {
        tr!("{h}h", h = (secs / 3600.).floor() as u64)
    } else {
        fmt_secs(secs)
    }
}

impl Render for StatsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.covers.drop_evicted(window);
        if self.review.is_some() {
            return self.render_review(window, cx);
        }
        if crate::console::active() {
            return self.render_console(window, cx);
        }
        self.apply_debug(window, cx);
        self.render_desktop(window, cx)
    }
}
