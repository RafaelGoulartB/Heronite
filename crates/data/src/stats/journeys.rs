use std::collections::BTreeMap;

use chrono::{Datelike, Duration, NaiveDate};

use super::{History, Period, Span};

/// Games with less than this in the period are "only tried".
pub const LANE_MIN_SECS: f64 = 3600.;
/// A game counts as going in a week (or day) from this much play in it.
pub const PARALLEL_MIN_SECS: f64 = 15. * 60.;

#[derive(Clone, Debug, PartialEq)]
pub struct Lane {
    pub game: usize,
    pub secs: f64,
    pub sessions: usize,
    /// Days with play inside the period, oldest first.
    pub days: Vec<(NaiveDate, f64)>,
    /// First day the game was ever played (may predate the period).
    pub first_ever: Option<NaiveDate>,
    /// Weeks (Monday to Sunday) with play inside the period.
    pub weeks: usize,
}

impl Lane {
    pub fn first(&self) -> Option<NaiveDate> {
        self.days.first().map(|d| d.0)
    }

    pub fn last(&self) -> Option<NaiveDate> {
        self.days.last().map(|d| d.0)
    }

    /// Played before the period started.
    pub fn from_before(&self, period: &Period) -> bool {
        self.first_ever.is_some_and(|f| f < period.start)
    }

    /// Hours per week with play.
    pub fn hours_per_week(&self) -> f64 {
        self.secs / 3600. / self.weeks.max(1) as f64
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Journeys {
    /// Period as computed (all time narrowed to the recorded history).
    pub period: Option<Period>,
    /// Games with at least [`LANE_MIN_SECS`], by first day in the period.
    pub lanes: Vec<Lane>,
    pub tried: Vec<Lane>,
    /// Games going in each week (each day for a week or a month): `(start, n)`.
    pub parallel: Vec<(NaiveDate, usize)>,
}

impl Journeys {
    /// The step of [`Journeys::parallel`] in days.
    pub fn step(span: Span) -> i64 {
        if matches!(span, Span::Week | Span::Month) {
            1
        } else {
            7
        }
    }

    /// The busiest week (or day) and its count.
    pub fn peak(&self) -> Option<(NaiveDate, usize)> {
        self.parallel.iter().copied().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0))).filter(|p| p.1 > 0)
    }
}

fn monday(d: NaiveDate) -> NaiveDate {
    d - Duration::days(d.weekday().num_days_from_monday() as i64)
}

/// The journeys of `period`, as of `today`.
pub fn journeys(h: &History, period: Period, today: NaiveDate) -> Journeys {
    let period = if period.span == Span::All {
        Period { span: Span::All, start: h.since.unwrap_or(today).min(today), end: today + Duration::days(1) }
    } else {
        period
    };
    let mut per_game: BTreeMap<usize, BTreeMap<NaiveDate, f64>> = BTreeMap::new();
    for x in h.pieces_in(period) {
        *per_game.entry(x.game as usize).or_default().entry(x.at.date()).or_default() += x.secs as f64;
    }
    let mut sessions: BTreeMap<usize, usize> = BTreeMap::new();
    for s in h.sessions_in(period) {
        *sessions.entry(s.game).or_default() += 1;
    }
    let step = Journeys::step(period.span);
    let start = if step == 7 { monday(period.start) } else { period.start };
    let end = period.end.min(today + Duration::days(1));
    let slots = ((end - start).num_days().max(0) + step - 1) / step;
    let mut parallel: Vec<(NaiveDate, usize)> = (0..slots).map(|i| (start + Duration::days(i * step), 0)).collect();
    let (mut lanes, mut tried) = (Vec::new(), Vec::new());
    for (game, days) in per_game {
        let mut per_slot: BTreeMap<i64, f64> = BTreeMap::new();
        for (d, s) in &days {
            *per_slot.entry((*d - start).num_days() / step).or_default() += s;
        }
        for (slot, s) in &per_slot {
            if *s >= PARALLEL_MIN_SECS {
                if let Some(p) = parallel.get_mut(*slot as usize) {
                    p.1 += 1;
                }
            }
        }
        let weeks = days.keys().map(|d| monday(*d)).collect::<std::collections::BTreeSet<_>>().len();
        let lane = Lane {
            game,
            secs: days.values().sum(),
            sessions: sessions.get(&game).copied().unwrap_or(0),
            days: days.into_iter().collect(),
            first_ever: h.first_day.get(game).copied().flatten(),
            weeks,
        };
        if lane.secs >= LANE_MIN_SECS {
            lanes.push(lane);
        } else {
            tried.push(lane);
        }
    }
    lanes.sort_by(|a, b| a.first().cmp(&b.first()).then(b.secs.total_cmp(&a.secs)));
    tried.sort_by(|a, b| b.secs.total_cmp(&a.secs).then(a.game.cmp(&b.game)));
    Journeys { period: Some(period), lanes, tried, parallel }
}

/// The middle value of `days` (`None` when empty).
pub fn median(mut days: Vec<i64>) -> Option<i64> {
    days.sort_unstable();
    days.get(days.len() / 2).copied()
}
