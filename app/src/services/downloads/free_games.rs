//! Epic Games Store free-games checks and claims, kept in the downloads
//! service so they share its account, toasts and library refresh.

use std::time::{Duration, Instant};

use gpui_kit::*;
use heronite_data::{game_config, DataPaths};
use heronite_epic::freegames::{self, Availability, ClaimOptions, ClaimOutcome, FreeGame, FreeGameEntry, GameClaim, Net};
use heronite_i18n::tr;
use serde_json::Value;

use super::Downloads;

pub(super) const KEY_AUTO_CLAIM: &str = "autoClaimEpicFreeGames";
const STALE_AFTER: Duration = Duration::from_secs(10 * 60);
const IDLE_INTERVAL: Duration = Duration::from_secs(6 * 3600);

#[derive(Clone, Debug, Default)]
pub struct FreeGamesState {
    pub enabled: bool,
    pub loaded: bool,
    pub busy: bool,
    pub active: Vec<FreeGameEntry>,
    pub upcoming: Vec<FreeGame>,
    /// Partial discovery errors (one source down while the other answered).
    pub errors: Vec<String>,
    pub error: Option<String>,
    pub last_checked: Option<Instant>,
}

impl FreeGamesState {
    pub fn claimable(&self) -> usize {
        self.active.iter().filter(|e| e.availability == Availability::Claimable).count()
    }

    pub(super) fn reset(&mut self) {
        let enabled = self.enabled;
        *self = Self { enabled, ..Default::default() };
    }
}

fn enabled_from_config(data_paths: &DataPaths) -> bool {
    let global = game_config::load_global(data_paths, &heronite_epic::ops::home());
    global.get(KEY_AUTO_CLAIM).and_then(Value::as_bool).unwrap_or(false)
}

fn fixture_game(id: &str, title: &str, seller: &str, original_price: i64, start_date: Option<&str>, end_date: Option<&str>) -> FreeGame {
    FreeGame {
        id: id.to_string(),
        namespace: format!("ns-{id}"),
        title: title.to_string(),
        offer_type: "BASE_GAME".to_string(),
        seller: seller.to_string(),
        slug: title.to_lowercase().replace(' ', "-"),
        url: format!("https://store.epicgames.com/en-US/p/{}", title.to_lowercase().replace(' ', "-")),
        image: None,
        wide_image: None,
        original_price,
        currency: "USD".to_string(),
        start_date: start_date.map(str::to_string),
        end_date: end_date.map(str::to_string),
    }
}

/// `HERONITE_DEBUG_FREE_GAMES=1`: a sample list for screenshots without signing in or touching Epic.
fn fixture_state() -> FreeGamesState {
    let end = Some("2027-01-07T16:00:00.000Z");
    let active = vec![
        FreeGameEntry {
            game: fixture_game("fixture-control", "Control Ultimate Edition", "Remedy Entertainment", 3999, None, end),
            availability: Availability::Claimable,
            catalog_item_ids: vec![],
        },
        FreeGameEntry {
            game: fixture_game("fixture-death", "Death Stranding Director's Cut", "505 Games", 3999, None, end),
            availability: Availability::Owned,
            catalog_item_ids: vec![],
        },
        FreeGameEntry {
            game: fixture_game("fixture-sniper", "Sniper Elite 5", "Rebellion", 3999, None, end),
            availability: Availability::NotFree { detail: "Not free right now (19.99 USD instead of 39.99 USD)".to_string() },
            catalog_item_ids: vec![],
        },
    ];
    let upcoming = vec![
        fixture_game(
            "fixture-evil",
            "The Evil Within 2",
            "Bethesda Softworks",
            1999,
            Some("2027-01-08T16:00:00.000Z"),
            Some("2027-01-15T16:00:00.000Z"),
        ),
        fixture_game(
            "fixture-fallout",
            "Fallout 76",
            "Bethesda Softworks",
            3999,
            Some("2027-01-08T16:00:00.000Z"),
            Some("2027-01-15T16:00:00.000Z"),
        ),
    ];
    FreeGamesState {
        enabled: true,
        loaded: true,
        busy: false,
        active,
        upcoming,
        errors: vec![],
        error: None,
        last_checked: Some(Instant::now()),
    }
}

pub(super) fn initial_state(data_paths: &DataPaths) -> FreeGamesState {
    if cfg!(debug_assertions) && crate::env::value("HERONITE_DEBUG_FREE_GAMES").is_some() {
        return fixture_state();
    }
    FreeGamesState { enabled: enabled_from_config(data_paths), ..Default::default() }
}

fn claim_message(game: &FreeGame, outcome: &ClaimOutcome) -> Option<(String, bool)> {
    match outcome {
        ClaimOutcome::Claimed { order_id } if order_id.is_empty() => {
            Some((tr!("{game} is already in your Epic Games library", game = game.title), false))
        }
        ClaimOutcome::Claimed { .. } => Some((tr!("Claimed {game} on Epic Games", game = game.title), false)),
        ClaimOutcome::Unconfirmed { detail, .. } => Some((
            tr!("Epic accepted {game}, but it has not appeared in your library yet: {detail}", game = game.title, detail = detail),
            true,
        )),
        ClaimOutcome::Rejected { detail, .. } => {
            Some((tr!("Epic could not claim {game}: {detail}", game = game.title, detail = detail), true))
        }
        ClaimOutcome::NotFree { detail } => Some((tr!("{game} is not free right now: {detail}", game = game.title, detail = detail), true)),
        ClaimOutcome::Failed { detail } => Some((tr!("Could not claim {game}: {detail}", game = game.title, detail = detail), true)),
    }
}

fn apply_outcome(state: &mut FreeGamesState, game: &FreeGame, outcome: &ClaimOutcome) {
    let Some(entry) = state
        .active
        .iter_mut()
        .find(|e| e.game.id.eq_ignore_ascii_case(&game.id) && e.game.namespace.eq_ignore_ascii_case(&game.namespace))
    else {
        return;
    };
    match outcome {
        ClaimOutcome::Claimed { .. } => entry.availability = Availability::Owned,
        ClaimOutcome::NotFree { detail } => entry.availability = Availability::NotFree { detail: detail.clone() },
        _ => {}
    }
}

impl Downloads {
    pub fn free_games(&self) -> &FreeGamesState {
        &self.free_games
    }

    pub(super) fn free_games_reset(&mut self) {
        self.free_games.reset();
    }

    /// Page shown: load the list, or run the automatic claims when they are on and stale.
    pub fn free_games_on_shown(&mut self, cx: &mut Context<Self>) {
        if !self.account.logged_in || self.logging_out || self.free_games.busy {
            return;
        }
        let stale = self.free_games.last_checked.is_none_or(|t| t.elapsed() >= STALE_AFTER);
        if self.free_games.enabled {
            if !self.free_games.loaded || stale {
                self.free_games_claim_all(false, cx);
            }
        } else if !self.free_games.loaded || stale {
            self.free_games_refresh(cx);
        }
    }

    /// Checks Epic's free games against this account without claiming anything.
    pub fn free_games_refresh(&mut self, cx: &mut Context<Self>) {
        if self.free_games.busy || self.logging_out || !self.account.logged_in {
            return;
        }
        let data_paths = self.data_paths.clone();
        self.free_games.busy = true;
        self.free_games.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let http = Net::default();
                    freegames::check(&data_paths, &http, chrono::Utc::now())
                })
                .await;
            this.update(cx, |this, cx| {
                this.free_games.busy = false;
                match res {
                    Ok(report) => {
                        this.free_games.active = report.active;
                        this.free_games.upcoming = report.upcoming;
                        this.free_games.errors = report.errors;
                        this.free_games.loaded = true;
                        this.free_games.error = None;
                        this.free_games.last_checked = Some(Instant::now());
                    }
                    Err(err) if heronite_epic::session::is_expired(&err) => this.mark_expired(None, cx),
                    Err(err) => {
                        let message = format!("{err:#}");
                        log::warn!("epic free games: {message}");
                        this.free_games.error = Some(message);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Claims one free game.
    pub fn free_games_claim(&mut self, offer_id: String, cx: &mut Context<Self>) {
        if self.free_games.busy || self.logging_out || !self.account.logged_in {
            return;
        }
        let Some(entry) = self
            .free_games
            .active
            .iter()
            .find(|e| e.game.id.eq_ignore_ascii_case(&offer_id) && e.availability == Availability::Claimable)
            .cloned()
        else {
            return;
        };
        let game = entry.game;
        let data_paths = self.data_paths.clone();
        self.free_games.busy = true;
        self.free_games.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let wanted = game.clone();
            let res = cx
                .background_spawn(async move {
                    let http = Net::default();
                    let outcome = freegames::claim(&data_paths, &http, &wanted, &ClaimOptions::default(), chrono::Utc::now())?;
                    anyhow::Ok((wanted, outcome))
                })
                .await;
            this.update(cx, |this, cx| {
                this.free_games.busy = false;
                match res {
                    Ok((game, outcome)) => {
                        apply_outcome(&mut this.free_games, &game, &outcome);
                        if let Some((message, error)) = claim_message(&game, &outcome) {
                            this.toast(cx, message, error);
                        }
                        if outcome.may_have_claimed() {
                            this.refresh_library_after_claim(cx);
                        }
                    }
                    Err(err) if heronite_epic::session::is_expired(&err) => this.mark_expired(None, cx),
                    Err(err) => {
                        let message = format!("{err:#}");
                        log::warn!("epic free games: {message}");
                        this.free_games.error = Some(message.clone());
                        this.toast(cx, message, true);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Checks and claims every free game this account can claim. `manual`
    /// claims show a toast for each game; automatic runs only report claims
    /// and failures.
    pub fn free_games_claim_all(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.free_games.busy || self.logging_out || !self.account.logged_in {
            return;
        }
        if !manual && !self.free_games.enabled {
            return;
        }
        let data_paths = self.data_paths.clone();
        self.free_games.busy = true;
        self.free_games.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let http = Net::default();
                    freegames::auto_claim(&data_paths, &http, &ClaimOptions::default(), chrono::Utc::now())
                })
                .await;
            this.update(cx, |this, cx| {
                this.free_games.busy = false;
                match res {
                    Ok(result) => {
                        this.free_games.active = result.report.active;
                        this.free_games.upcoming = result.report.upcoming;
                        this.free_games.errors = result.report.errors;
                        this.free_games.loaded = true;
                        this.free_games.error = None;
                        this.free_games.last_checked = Some(Instant::now());
                        let mut refresh = false;
                        for claim in &result.claims {
                            let GameClaim { game, outcome } = claim;
                            apply_outcome(&mut this.free_games, game, outcome);
                            refresh |= outcome.may_have_claimed() || matches!(outcome, ClaimOutcome::Claimed { .. });
                            let show = manual || !matches!(outcome, ClaimOutcome::Claimed { order_id } if order_id.is_empty());
                            if show {
                                if let Some((message, error)) = claim_message(game, outcome) {
                                    this.toast(cx, message, error);
                                }
                            }
                        }
                        if manual && result.claims.is_empty() {
                            this.toast(cx, tr!("There are no free games to claim right now."), false);
                        }
                        if refresh {
                            this.refresh_library_after_claim(cx);
                        }
                    }
                    Err(err) if heronite_epic::session::is_expired(&err) => this.mark_expired(None, cx),
                    Err(err) => {
                        let message = format!("{err:#}");
                        log::warn!("epic free games: {message}");
                        this.free_games.error = Some(message.clone());
                        if manual {
                            this.toast(cx, message, true);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn free_games_set_enabled(&mut self, on: bool, cx: &mut Context<Self>) {
        let home = heronite_epic::ops::home();
        let changes = [(KEY_AUTO_CLAIM.to_string(), Value::Bool(on))];
        match game_config::set_global_settings(&self.data_paths, &home, &changes) {
            Ok(()) => {
                self.free_games.enabled = on;
                self.toast(
                    cx,
                    if on {
                        tr!("Heronite will claim Epic's free games for you.")
                    } else {
                        tr!("Automatic Epic free game claims are off.")
                    },
                    false,
                );
                if on {
                    self.free_games_claim_all(false, cx);
                }
            }
            Err(err) => {
                log::warn!("epic free games: saving automatic claims: {err:#}");
                self.toast(cx, tr!("Could not save the setting: {error}", error = format!("{err:#}")), true);
            }
        }
        cx.notify();
    }

    pub(super) fn free_games_idle_tick(&mut self, first: bool, cx: &mut Context<Self>) {
        if !heronite_platform::supported(heronite_platform::Feature::EpicStore)
            || !self.free_games.enabled
            || self.logging_out
            || !self.account.logged_in
            || self.free_games.busy
        {
            return;
        }
        if !first && self.free_games.last_checked.is_some_and(|t| t.elapsed() < IDLE_INTERVAL) {
            return;
        }
        self.free_games_claim_all(false, cx);
    }

    fn refresh_library_after_claim(&mut self, cx: &mut Context<Self>) {
        if !self.refreshing {
            self.refresh_library(cx);
            return;
        }
        // A refresh was already running when the claim finished: try again once it had time to end.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            this.update(cx, |this, cx| {
                if !this.refreshing && this.account.logged_in && !this.logging_out {
                    this.refresh_library(cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use heronite_data::{game_config, DataPaths};
    use serde_json::Value;

    use super::{enabled_from_config, initial_state, KEY_AUTO_CLAIM};

    #[test]
    fn auto_claim_setting_defaults_off_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        assert!(!enabled_from_config(&paths));
        game_config::set_global_settings(&paths, "", &[(KEY_AUTO_CLAIM.to_string(), Value::Bool(true))]).unwrap();
        assert!(enabled_from_config(&paths));
        assert!(initial_state(&paths).enabled);
    }
}
