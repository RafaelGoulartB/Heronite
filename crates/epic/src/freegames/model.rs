//! What the free-games feature hands to the app.

use std::time::Duration;

/// A game currently (or soon) free on the Epic Games Store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FreeGame {
    /// Offer id (what `quickPurchase` takes).
    pub id: String,
    pub namespace: String,
    pub title: String,
    pub offer_type: String,
    pub seller: String,
    /// Store page slug (`offerSlug`).
    pub slug: String,
    /// Store page address.
    pub url: String,
    /// Portrait cover art, when the offer has one.
    pub image: Option<String>,
    /// Wide key art, when the offer has one.
    pub wide_image: Option<String>,
    /// Original price in cents (`0` when unknown).
    pub original_price: i64,
    pub currency: String,
    /// ISO dates of the free promotion window (UTC, as the store sent them).
    pub start_date: Option<String>,
    pub end_date: Option<String>,
}

impl FreeGame {
    /// `$4.99` / `4,99 €`-style price, left to the UI's currency formatter.
    pub fn price_text(&self) -> String {
        if self.original_price <= 0 {
            return String::new();
        }
        let major = self.original_price / 100;
        let minor = self.original_price % 100;
        if self.currency.is_empty() {
            format!("{major}.{minor:02}")
        } else {
            format!("{}.{minor:02} {}", major, self.currency)
        }
    }
}

/// Whether the signed-in account can claim a discovered game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Availability {
    /// Already in the account's Epic library.
    Owned,
    /// Free right now and not owned.
    Claimable,
    /// Verified not free (price changed, code-only, wrong offer type…).
    NotFree { detail: String },
    /// Catalog or price lookup failed; the UI offers a retry.
    Unavailable { detail: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FreeGameEntry {
    pub game: FreeGame,
    pub availability: Availability,
    /// Catalog item ids resolved for the offer (used to confirm ownership).
    pub catalog_item_ids: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Discovery {
    pub active: Vec<FreeGame>,
    pub upcoming: Vec<FreeGame>,
    /// Source failures that did not stop the other source from answering.
    pub errors: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckReport {
    pub active: Vec<FreeGameEntry>,
    pub upcoming: Vec<FreeGame>,
    /// Partial discovery failures (e.g. the static feed was down but the store answered).
    pub errors: Vec<String>,
}

/// How a claim ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// Purchase accepted and the entitlement is in the account.
    Claimed { order_id: String },
    /// Purchase accepted but the new entitlement was not seen while polling.
    Unconfirmed { order_id: String, detail: String },
    /// The store refused the purchase (checkout required, captcha, rate limit…).
    Rejected { order_id: String, detail: String },
    /// The price check no longer says free.
    NotFree { detail: String },
    /// A step failed before a verdict (price check, EULA, purchase request…).
    Failed { detail: String },
}

impl ClaimOutcome {
    /// The claim may have added the game: the library should be refreshed.
    pub fn may_have_claimed(&self) -> bool {
        matches!(self, ClaimOutcome::Claimed { .. } | ClaimOutcome::Unconfirmed { .. })
    }
}

/// Limits of the post-purchase entitlement polling.
#[derive(Clone, Debug)]
pub struct ClaimOptions {
    pub poll_attempts: usize,
    pub poll_interval: Duration,
}

impl Default for ClaimOptions {
    fn default() -> Self {
        Self { poll_attempts: 8, poll_interval: Duration::from_millis(2500) }
    }
}

/// One game's claim result from an automatic run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameClaim {
    pub game: FreeGame,
    pub outcome: ClaimOutcome,
}

/// What an automatic check-and-claim run found and did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutoClaimReport {
    pub report: CheckReport,
    pub claims: Vec<GameClaim>,
}

impl AutoClaimReport {
    /// Games whose claim was accepted (or that were already owned).
    pub fn claimed_count(&self) -> usize {
        self.claims.iter().filter(|c| matches!(c.outcome, ClaimOutcome::Claimed { .. })).count()
    }
}
