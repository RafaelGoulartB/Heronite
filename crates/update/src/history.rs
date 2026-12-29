//! The notes of every release, for "What's new": read from GitHub when that
//! dialog opens and kept in the cache folder.

use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use heronite_data::json_store;
use serde::{Deserialize, Serialize};

use crate::release::{GhRelease, Release};
use crate::version::Version;

/// Releases asked for at once. A release's JSON is about 25 KB, most of it
/// its files.
const PER_PAGE: usize = 25;
/// Far more pages than there are; a server that repeats itself ends here.
const MAX_PAGES: usize = 20;
const MAX_PAGE_BYTES: u64 = 8 * 1024 * 1024;
/// How long a stored list is used before GitHub is asked again.
const FRESH_SECS: u64 = 6 * 3600;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseNotes {
    /// `X.Y.Z` (the tag without its `v`).
    pub version: String,
    /// RFC 3339.
    pub published_at: String,
    /// Markdown.
    pub notes: String,
}

impl From<&Release> for ReleaseNotes {
    fn from(r: &Release) -> Self {
        Self { version: r.version.clone(), published_at: r.published_at.clone(), notes: r.notes.clone() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct History {
    /// Unix seconds of the last answer (0 = never).
    pub fetched_at: u64,
    /// Newest first.
    pub releases: Vec<ReleaseNotes>,
}

impl History {
    /// Missing or unreadable file: empty.
    pub fn load(path: &Path) -> Self {
        json_store::read(path).unwrap_or_else(|e| {
            log::warn!("{e:#}: the release notes are read again");
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        json_store::write(path, self)
    }

    /// Recent enough, and knows the version running.
    pub fn is_fresh(&self, now_secs: u64, current: &Version) -> bool {
        let current = current.to_string();
        // A clock set back must not keep an old list for years.
        let age = now_secs.checked_sub(self.fetched_at);
        age.is_some_and(|age| age < FRESH_SECS) && self.releases.iter().any(|r| r.version == current)
    }

    /// Adds `newer`, whose notes replace those of the same version.
    pub fn merge(&mut self, newer: impl IntoIterator<Item = ReleaseNotes>) {
        for r in newer {
            match self.releases.iter_mut().find(|have| have.version == r.version) {
                Some(have) => *have = r,
                None => self.releases.push(r),
            }
        }
        self.releases.sort_by_cached_key(|r| std::cmp::Reverse(Version::parse(&r.version)));
    }
}

struct Listed {
    notes: ReleaseNotes,
    prerelease: bool,
}

/// The published releases in one answer of `GET /repos/{repo}/releases`, and
/// how many it listed (drafts and other tags too).
fn parse_page(json: &str) -> Result<(Vec<Listed>, usize)> {
    let page: Vec<GhRelease> = serde_json::from_str(json).context("unexpected GitHub releases response")?;
    let listed = page.len();
    let notes = page
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let notes = ReleaseNotes {
                version: Version::parse(&r.tag_name)?.to_string(),
                published_at: r.published_at.unwrap_or_default(),
                notes: r.body.unwrap_or_default().replace("\r\n", "\n"),
            };
            Some(Listed { notes, prerelease: r.prerelease })
        })
        .collect();
    Ok((notes, listed))
}

/// Leaves out the pre-releases newer than the last final release: they are
/// still being tried. An older one is part of the history.
fn settled(all: Vec<Listed>) -> Vec<ReleaseNotes> {
    let version = |l: &Listed| Version::parse(&l.notes.version);
    let last = all.iter().filter(|l| !l.prerelease).filter_map(version).max();
    all.into_iter().filter(|l| !l.prerelease || version(l) < last).map(|l| l.notes).collect()
}

/// Every published release of `api_url` ([`crate::RELEASES_API`]), newest first.
pub fn fetch(api_url: &str) -> Result<Vec<ReleaseNotes>> {
    let mut all = Vec::new();
    for page in 1..=MAX_PAGES {
        let url = format!("{api_url}?per_page={PER_PAGE}&page={page}");
        let mut resp = crate::agent()
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .config()
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .call()
            .map_err(crate::http_error)
            .with_context(|| format!("reading {url}"))?;
        let body = resp.body_mut().with_config().limit(MAX_PAGE_BYTES).read_to_string().map_err(|e| anyhow!("{e}"))?;
        let (notes, listed) = parse_page(&body)?;
        all.extend(notes);
        if listed < PER_PAGE {
            break;
        }
    }
    let mut history = History::default();
    history.merge(settled(all));
    Ok(history.releases)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes(version: &str, text: &str) -> ReleaseNotes {
        ReleaseNotes { version: version.into(), published_at: String::new(), notes: text.into() }
    }

    #[test]
    fn a_page_leaves_out_drafts_other_tags_and_what_is_still_tried_but_counts_them() {
        let json = serde_json::json!([
            {"tag_name": "v2.0.0", "body": "- a\r\n- b", "published_at": "2026-11-28T00:00:00Z"},
            {"tag_name": "v2.1.0", "draft": true},
            {"tag_name": "v2.1.0-rc.1", "prerelease": true},
            {"tag_name": "nightly"},
            {"tag_name": "v1.9.0", "body": null, "prerelease": true},
        ])
        .to_string();
        let (list, listed) = parse_page(&json).unwrap();
        assert_eq!(listed, 5);
        let list = settled(list);
        assert_eq!(list.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), ["2.0.0", "1.9.0"]);
        assert_eq!(list[0].notes, "- a\n- b");
        assert!(parse_page("{\"message\": \"Not Found\"}").is_err());
    }

    #[test]
    fn merging_keeps_the_newest_first_and_takes_edited_notes() {
        let mut h = History { fetched_at: 1, releases: vec![notes("1.9.0", "old")] };
        h.merge([notes("1.10.0", "ten"), notes("1.9.0", "edited"), notes("0.2.0", "two")]);
        let list: Vec<_> = h.releases.iter().map(|r| (r.version.as_str(), r.notes.as_str())).collect();
        assert_eq!(list, [("1.10.0", "ten"), ("1.9.0", "edited"), ("0.2.0", "two")]);
    }

    #[test]
    fn a_list_is_read_again_when_old_or_without_the_version_running() {
        let v = |s| Version::parse(s).unwrap();
        let h = History { fetched_at: 100_000, releases: vec![notes("1.0.0", "")] };
        assert!(h.is_fresh(100_010, &v("1.0.0")));
        assert!(!h.is_fresh(100_010, &v("1.1.0")));
        assert!(!h.is_fresh(100_000 + FRESH_SECS, &v("1.0.0")));
        assert!(!h.is_fresh(99_000, &v("1.0.0")), "the clock was set back");
    }
}
