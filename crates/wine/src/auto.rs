use heronite_data::DataPaths;

use crate::checks::{self, CheckMode, CheckOutcome, GitHub};
use crate::repos::{Repository, Source};
use crate::store;
use crate::types::WineVersionInfo;

/// The newest numbered GE-Proton that can be downloaded among `releases`.
pub fn newest_ge(releases: &[WineVersionInfo]) -> Option<&WineVersionInfo> {
    let kind = Repository::ProtonGe.kind();
    releases
        .iter()
        .filter(|r| r.kind == kind && !r.version.ends_with("-latest") && r.downloadable())
        .max_by(|a, b| a.date.cmp(&b.date).then_with(|| crate::default::natural_cmp(&a.version, &b.version)))
}

/// Brings the cached GE-Proton releases up to date when needed (one GitHub
/// call at most, none when the cache is recent) and gives the newest.
/// Blocking (network).
pub fn latest_ge(data_paths: &DataPaths) -> Result<WineVersionInfo, String> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let outcome = checks::check_source(data_paths, &GitHub, &Source::Builtin(Repository::ProtonGe), CheckMode::Auto, now);
    let releases = store::read_releases(data_paths);
    match (newest_ge(&releases), outcome) {
        (Some(info), _) => Ok(info.clone()),
        (None, CheckOutcome::Failed(e)) => Err(e),
        (None, CheckOutcome::RateLimited { .. }) => Err("GitHub asks to wait before listing the GE-Proton releases".into()),
        (None, _) => Err("No GE-Proton release to download".into()),
    }
}

fn installed_latest(r: &WineVersionInfo) -> bool {
    r.version.ends_with("-latest") && r.installed()
}

/// The sources with an installed `-latest` build: the only ones the
/// automatic update checks (including custom GitHub sources).
pub fn latest_sources(data_paths: &DataPaths, releases: &[WineVersionInfo]) -> Vec<Source> {
    let mut sources = Vec::new();
    for source in releases.iter().filter(|r| installed_latest(r)).filter_map(|r| Source::from_kind(data_paths, &r.kind)) {
        if !sources.contains(&source) {
            sources.push(source);
        }
    }
    sources
}

/// The installed `-latest` builds with a new release to download.
pub fn latest_updates(releases: &[WineVersionInfo]) -> Vec<WineVersionInfo> {
    releases.iter().filter(|r| installed_latest(r) && r.has_update() && r.downloadable()).cloned().collect()
}
