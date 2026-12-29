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
    /// The version whose "What's new" was last seen here (or that had none
    /// to see): a newer one that runs opens its own once.
    pub last_run: Option<String>,
    /// The version that ran here before [`last_run`](Self::last_run).
    pub updated_from: Option<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            auto_check: true,
            auto_install: false,
            skipped_version: None,
            last_check: None,
            etag: None,
            latest: None,
            last_run: None,
            updated_from: None,
        }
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
