use std::path::Path;

use anyhow::Result;
use heronite_data::json_store;
use serde::{Deserialize, Serialize};

use crate::release::Release;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Prefs {
    /// Look for a new version at start and every few hours.
    pub auto_check: bool,
    /// Download and swap in a new version as soon as it is found (it runs
    /// from the next start).
    pub auto_install: bool,
    /// "Skip this version": not announced again (a newer one is).
    pub skipped_version: Option<String>,
    /// Unix seconds of the last successful check.
    pub last_check: Option<u64>,
    /// ETag of the last answer (conditional requests).
    pub etag: Option<String>,
    /// The latest release the last answer described.
    pub latest: Option<Release>,
    /// The version this app installed, until it first starts (then its
    /// "What's new" opens once).
    pub updated_to: Option<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { auto_check: true, auto_install: false, skipped_version: None, last_check: None, etag: None, latest: None, updated_to: None }
    }
}

impl Prefs {
    /// Missing or unreadable file: the defaults.
    pub fn load(path: &Path) -> Self {
        json_store::read(path).unwrap_or_else(|e| {
            log::warn!("{e:#}: using the default update settings");
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        json_store::write(path, self)
    }
}
