//! The newest MAKO Renderer release on GitHub, asked at most daily.
//!
//! The repository publishes two kinds of releases: `render-v<version>` (the
//! Renderer, which Heronite uses) and `plugin-v<version>` (the Steam Deck
//! plugin). `/releases/latest` may be a plugin release, so the list is read
//! and the newest Renderer release with a Linux archive is picked.

use heronite_data::DataPaths;
use heronite_i18n::tr;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::gfxmods::download::{fresh, https};
use crate::net::Net;

const RELEASES_URL: &str = "https://api.github.com/repos/eugeniosegala/MAKO/releases?per_page=30";
const TAG_PREFIX: &str = "render-v";

/// A MAKO Renderer release with its Linux archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// `5.5.0`.
    pub version: String,
    /// `render-v5.5.0`.
    pub tag: String,
    /// The archive (`MAKO-Renderer-v<version>-linux.tar.xz`).
    pub url: String,
    /// Bytes of the archive.
    pub size: u64,
    /// Lowercase hex; `None` when GitHub gave no digest.
    pub sha256: Option<String>,
    /// The release's page, with its notes.
    pub notes_url: String,
}

/// `5.10.0` sorts after `5.9.0`. `None`: not all numbers.
pub(super) fn version_key(v: &str) -> Option<Vec<u32>> {
    v.split('.').map(|p| p.parse().ok()).collect()
}

/// The newest usable Renderer release of a GitHub release list.
fn pick(list: &Value) -> Option<Release> {
    list.as_array()?.iter().filter_map(parse).max_by_key(|r| version_key(&r.version))
}

fn parse(r: &Value) -> Option<Release> {
    if r["draft"].as_bool() != Some(false) || r["prerelease"].as_bool() != Some(false) {
        return None;
    }
    let tag = r["tag_name"].as_str()?;
    let version = tag.strip_prefix(TAG_PREFIX)?;
    version_key(version)?;
    let name = format!("MAKO-Renderer-v{version}-linux.tar.xz");
    let asset = r["assets"].as_array()?.iter().find(|a| a["name"].as_str() == Some(name.as_str()))?;
    let url = asset["browser_download_url"].as_str().filter(|u| https(u).is_ok())?;
    let sha256 = asset["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(str::to_ascii_lowercase)
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    Some(Release {
        version: version.to_string(),
        tag: tag.to_string(),
        url: url.to_string(),
        size: asset["size"].as_u64().unwrap_or(0),
        sha256,
        notes_url: r["html_url"].as_str().unwrap_or_default().to_string(),
    })
}

/// The newest release (`force`: ask GitHub even within a day, and say when
/// it does not answer). Otherwise, offline or refused (GitHub's rate limit),
/// the last answer is used when there is one.
pub fn latest(paths: &DataPaths, net: &dyn Net, force: bool) -> Result<Release, String> {
    let file = super::dir(paths).join("latest.json");
    let cached: Option<Release> = heronite_data::json_store::read_value(&file).ok().and_then(|v| serde_json::from_value(v).ok());
    if let Some(c) = cached.as_ref().filter(|_| !force && fresh(&file)) {
        return Ok(c.clone());
    }
    let asked = net.get_json(RELEASES_URL).and_then(|list| pick(&list).ok_or_else(|| "no Linux release".to_string()));
    match (asked, cached) {
        (Ok(r), _) => {
            if let Err(e) = heronite_data::json_store::write(&file, &r) {
                log::warn!("MAKO release cache: {e:#}");
            }
            Ok(r)
        }
        (Err(e), Some(c)) if !force => {
            log::info!("MAKO releases not checked ({e}); using the last answer");
            Ok(c)
        }
        (Err(e), _) => Err(tr!("could not check the MAKO releases: {error}", error = e)),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::net::FakeNet;
    use serde_json::json;

    pub const URL: &str = RELEASES_URL;

    /// A Renderer release as GitHub lists it.
    pub fn render(version: &str, sha: Option<&str>) -> Value {
        let name = format!("MAKO-Renderer-v{version}-linux.tar.xz");
        json!({
            "tag_name": format!("render-v{version}"), "draft": false, "prerelease": false,
            "html_url": format!("https://github.com/eugeniosegala/MAKO/releases/tag/render-v{version}"),
            "assets": [
                {"name": format!("mako-renderer-bin-{version}-1-x86_64.pkg.tar.zst"), "size": 1,
                 "browser_download_url": "https://x/pkg"},
                {"name": name, "size": 9711516, "digest": sha.map(|s| format!("sha256:{s}")),
                 "browser_download_url": format!("https://x/{name}")}
            ]
        })
    }

    #[test]
    fn the_newest_renderer_release_with_a_linux_archive_wins() {
        let sha = "4F6D8A170738D4B5297FE76F254689FFC8128A6E36306AF59A44A55C45737DB2";
        let mut draft = render("9.0.0", None);
        draft["draft"] = json!(true);
        let mut pre = render("8.0.0", None);
        pre["prerelease"] = json!(true);
        let mut no_asset = render("7.0.0", None);
        no_asset["assets"] = json!([]);
        let plugin = json!({"tag_name": "plugin-v6.0.0", "draft": false, "prerelease": false,
            "assets": [{"name": "MAKO-Renderer-v6.0.0-linux.tar.xz", "browser_download_url": "https://x/p"}]});
        let list = json!([plugin, draft, pre, no_asset, render("5.9.0", None), render("5.10.0", Some(sha)), render("5.x", None)]);
        let r = pick(&list).unwrap();
        assert_eq!((r.version.as_str(), r.tag.as_str(), r.size), ("5.10.0", "render-v5.10.0", 9711516));
        assert_eq!(r.url, "https://x/MAKO-Renderer-v5.10.0-linux.tar.xz");
        assert_eq!(r.sha256.as_deref(), Some(sha.to_ascii_lowercase().as_str()));
        assert!(r.notes_url.ends_with("/tag/render-v5.10.0"));
        assert_eq!(pick(&json!([render("5.9.0", None)])).unwrap().sha256, None);
        assert_eq!(pick(&json!([])), None);
    }

    #[test]
    fn the_answer_is_kept_for_a_day_and_used_offline() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        assert!(latest(&paths, &FakeNet::offline(), false).unwrap_err().contains("MAKO"));
        let net = FakeNet::online().with_json(URL, json!([render("5.5.0", None)]));
        assert_eq!(latest(&paths, &net, false).unwrap().version, "5.5.0");
        assert_eq!(latest(&paths, &net, false).unwrap().version, "5.5.0");
        assert_eq!(net.requests().len(), 1, "cached within a day");
        assert_eq!(latest(&paths, &net, true).unwrap().version, "5.5.0");
        assert_eq!(net.requests().len(), 2, "forced");
        // Asked for and refused: said. A day later and refused: the last answer.
        assert!(latest(&paths, &FakeNet::offline(), true).is_err());
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 24 * 3600);
        std::fs::File::options().write(true).open(super::super::dir(&paths).join("latest.json")).unwrap().set_modified(old).unwrap();
        assert_eq!(latest(&paths, &FakeNet::offline(), false).unwrap().version, "5.5.0");
    }
}
