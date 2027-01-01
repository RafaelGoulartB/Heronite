//! Epic Games Store free-games discovery, ownership checks and claims.
//!
//! Store free-games discovery is public; checking ownership and claiming use
//! the Epic account already stored by legendary in `user.json`. A successful
//! claim is confirmed against the account's entitlements before it is reported
//! as claimed.

mod auth;
mod claim;
mod discovery;
mod http;
mod model;

use anyhow::Result;
use chrono::{DateTime, Utc};
use heronite_data::DataPaths;

pub use auth::store_country;
pub use http::{Http, Net};
pub use model::{AutoClaimReport, Availability, CheckReport, ClaimOptions, ClaimOutcome, Discovery, FreeGame, FreeGameEntry, GameClaim};

use discovery::DEFAULT_LOCALE;

/// The free games currently (and soon) on offer, without signing in.
pub fn discover(data_paths: &DataPaths, http: &dyn Http, now: DateTime<Utc>) -> Result<Discovery> {
    let country = store_country(data_paths);
    discovery::discover(http, &country, DEFAULT_LOCALE, now)
}

/// The free games with this account's ownership and current price checked.
pub fn check(data_paths: &DataPaths, http: &dyn Http, now: DateTime<Utc>) -> Result<CheckReport> {
    claim::check(data_paths, http, now)
}

/// Claims one free game after re-checking its price (and whether it is already
/// owned). Session failures come back as an error (`SessionExpired`), while
/// Epic's answers come back as a [`ClaimOutcome`].
pub fn claim(data_paths: &DataPaths, http: &dyn Http, game: &FreeGame, options: &ClaimOptions, now: DateTime<Utc>) -> Result<ClaimOutcome> {
    claim::claim(data_paths, http, game, options, now)
}

/// Checks the current free games and claims every one this account can claim.
pub fn auto_claim(data_paths: &DataPaths, http: &dyn Http, options: &ClaimOptions, now: DateTime<Utc>) -> Result<AutoClaimReport> {
    claim::auto_claim(data_paths, http, options, now)
}
