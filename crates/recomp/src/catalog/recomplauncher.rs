//! RecompLauncher's catalogue: one JSON file with every recomp, its newest release and the
//! checksum of each file of it.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::BufReader;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use heronite_i18n::tr;
use heronite_launch::net::Net;
use serde::{Deserialize, Deserializer};

use super::{consoles, Build, File, Os, Recomp, Ref, Source};
use crate::files;

pub(super) const LIST: &str = "https://recomplauncher.com/pc-catalog.json";
/// The list is 20 MB: many times that is not it.
const MOST: u64 = 256 * 1024 * 1024;

/// A value of another shape than expected counts as missing: one odd entry must not take the
/// whole list away.
fn lenient<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(d: D) -> Result<T, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Any<T> {
        Good(T),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Any::<T>::deserialize(d)? {
        Any::Good(v) => v,
        Any::Other(_) => T::default(),
    })
}

#[derive(Deserialize)]
struct List {
    apps: Vec<App>,
    /// Entries kept from RecompLauncher's older versions, grouped by the first version that has them.
    #[serde(default, deserialize_with = "lenient")]
    apps_min: Vec<Newer>,
    /// Entries that have another id now: the old one, then the new one.
    #[serde(default, deserialize_with = "lenient")]
    replaced: BTreeMap<String, String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Newer {
    #[serde(deserialize_with = "lenient")]
    apps: Vec<App>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct App {
    #[serde(deserialize_with = "lenient")]
    id: String,
    #[serde(deserialize_with = "lenient")]
    name: String,
    #[serde(deserialize_with = "lenient")]
    game: String,
    #[serde(deserialize_with = "lenient")]
    origin: String,
    #[serde(deserialize_with = "lenient")]
    repo: String,
    /// Another server than GitHub. For `forgejo`, `repo` starts with the server's own name.
    #[serde(deserialize_with = "lenient")]
    host: Option<String>,
    #[serde(deserialize_with = "lenient")]
    blurb: String,
    #[serde(deserialize_with = "lenient")]
    description: String,
    #[serde(deserialize_with = "lenient")]
    author: String,
    #[serde(deserialize_with = "lenient")]
    cover: String,
    #[serde(deserialize_with = "lenient")]
    hero: String,
    #[serde(deserialize_with = "lenient")]
    tags: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    released_at: String,
    #[serde(deserialize_with = "lenient")]
    players: u32,
    /// Announced: nothing to download yet.
    #[serde(deserialize_with = "lenient")]
    soon: bool,
    #[serde(deserialize_with = "lenient")]
    archived: bool,
    #[serde(deserialize_with = "lenient")]
    status: String,
    #[serde(deserialize_with = "lenient")]
    tag: String,
    #[serde(deserialize_with = "lenient")]
    linux_tag: String,
    #[serde(deserialize_with = "lenient")]
    windows_tag: String,
    /// The name of each system's file, `*` for what changes with the version.
    #[serde(deserialize_with = "lenient")]
    assets: BTreeMap<String, String>,
    #[serde(deserialize_with = "lenient")]
    files: BTreeMap<String, Release>,
    #[serde(deserialize_with = "lenient")]
    launcher: Launcher,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Release {
    #[serde(deserialize_with = "lenient")]
    name: String,
    #[serde(deserialize_with = "lenient")]
    sha256: String,
    /// VirusTotal's verdict: `green`, `yellow` (some engines flag it) or `pending`.
    #[serde(deserialize_with = "lenient")]
    scan: String,
    /// Somebody of the catalogue looked at a flagged file and found nothing wrong.
    #[serde(deserialize_with = "lenient")]
    reviewed: bool,
}

/// The part of a developer's `recomplauncher.json` Heronite uses.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Launcher {
    #[serde(deserialize_with = "lenient")]
    start: Start,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Start {
    #[serde(deserialize_with = "lenient")]
    program: Vec<String>,
}

/// Reads the catalogue, through a file in `dir`: it is too large to keep in memory twice.
pub(super) fn read(net: &dyn Net, dir: &Path) -> Result<Vec<Recomp>, String> {
    let file = dir.join("recomplauncher.part");
    let too_large = AtomicBool::new(false);
    let received = |got: u64, _: Option<u64>| too_large.store(got > MOST, Ordering::Relaxed);
    let result = net
        .download_progress(LIST, &file, &|| too_large.load(Ordering::Relaxed), &received)
        .and_then(|()| parse(BufReader::new(fs::File::open(&file).map_err(|e| e.to_string())?)));
    let _ = fs::remove_file(&file);
    result.map_err(|e| tr!("Could not reach {site}: {error}", site = "recomplauncher.com", error = e))
}

fn parse(list: impl std::io::Read) -> Result<Vec<Recomp>, String> {
    let list: List = serde_json::from_reader(list).map_err(|e| e.to_string())?;
    let mut before: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (old, new) in list.replaced {
        before.entry(new).or_default().push(old);
    }
    let listed = |a: &App| !a.soon && !a.id.is_empty() && !a.name.is_empty();
    let mut recomps: Vec<Recomp> = list.apps.into_iter().filter(listed).filter_map(recomp).collect();
    // Most of the newer ones are for phones only: those have nothing to install here.
    let mut ids: HashSet<String> = recomps.iter().map(|r| r.refs[0].id.clone()).collect();
    let newer = list.apps_min.into_iter().flat_map(|n| n.apps).filter(listed).filter_map(recomp);
    recomps.extend(newer.filter(|r| !r.builds.is_empty() && ids.insert(r.refs[0].id.clone())));
    for r in &mut recomps {
        let ids = before.remove(&r.refs[0].id).unwrap_or_default();
        r.refs.extend(ids.into_iter().map(|id| Ref { source: Source::RecompLauncher, id }));
    }
    Ok(recomps)
}

fn recomp(app: App) -> Option<Recomp> {
    let (owner, project) = app.repo.split_once('/')?;
    let word = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'));
    if !word(owner) || !word(project) {
        return None;
    }
    let address = match app.host.as_deref() {
        None | Some("github") => format!("https://github.com/{}", app.repo),
        Some("gitlab") => format!("https://gitlab.com/{}", app.repo),
        Some("forgejo") if owner.contains('.') && project.contains('/') => format!("https://{}", app.repo),
        Some(_) => return None,
    };
    // GitLab's files are at other addresses: none are offered.
    let gitlab = address.starts_with("https://gitlab.com/");
    let builds = [Os::Linux, Os::Windows].into_iter().filter(|_| !gitlab).filter_map(|os| build(&app, os, &address)).collect();
    Some(Recomp {
        refs: vec![Ref { source: Source::RecompLauncher, id: app.id.clone() }],
        pages: vec![(Source::RecompLauncher, format!("https://recomplauncher.com/game/{}", app.id))],
        repo: address,
        console: consoles::canonical(&app.origin).into(),
        about: if app.description.trim().is_empty() { app.blurb } else { app.description }.trim().into(),
        features: app.tags,
        released: chrono::DateTime::parse_from_rfc3339(&app.released_at).map_or(0, |t| t.timestamp()),
        ended: app.archived || app.status == "ended",
        name: app.name,
        game: app.game,
        developer: app.author,
        cover: app.cover,
        hero: app.hero,
        players: app.players,
        recommended: 0,
        builds,
        programs: app.launcher.start.program,
    })
}

/// `address` is the project's page.
fn build(app: &App, os: Os, address: &str) -> Option<Build> {
    let (key, own_tag) = match os {
        Os::Linux => ("linux", &app.linux_tag),
        Os::Windows => ("windows", &app.windows_tag),
    };
    let tag = if own_tag.is_empty() { &app.tag } else { own_tag };
    if tag.is_empty() {
        return None;
    }
    let file = match app.files.get(key).filter(|f| !f.name.is_empty()) {
        Some(f) => {
            let checked = f.scan == "green" || f.reviewed;
            let sha256 = f.sha256.to_ascii_lowercase();
            if !checked || sha256.len() != 64 || files::kind(&f.name, os).is_none() {
                return None;
            }
            // Forgejo's addresses have GitHub's shape.
            let url = format!("{address}/releases/download/{}/{}", encoded(tag), encoded(&f.name));
            File::Known { name: f.name.clone(), url, sha256 }
        }
        // Only GitHub is asked for a file the catalogue does not name.
        None if !address.starts_with("https://github.com/") => return None,
        None => {
            let pattern = app.assets.get(key).filter(|p| files::kind(&p.replace('*', "0"), os).is_some())?;
            File::GitHub { tag: tag.clone(), pattern: pattern.clone() }
        }
    };
    Some(Build { source: Source::RecompLauncher, os, version: tag.clone(), file })
}

/// `text` as a part of an address.
fn encoded(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b if b.is_ascii_alphanumeric() || b"-._~".contains(&b) => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_or_a_name_is_one_part_of_an_address() {
        assert_eq!(encoded("v0.7.3+2a/b c"), "v0.7.3%2B2a%2Fb%20c");
    }

    #[test]
    fn newer_entries_and_a_developers_own_server_are_read() {
        let files = serde_json::json!({"windows": {"name": "b.zip", "sha256": "ab".repeat(32), "scan": "green"}});
        let app = |id: &str, host: &str, repo: &str| serde_json::json!({"id": id, "name": id, "host": host, "repo": repo, "tag": "v1", "files": files});
        let list = serde_json::json!({
            "apps": [app("old", "github", "a/b")],
            "apps_min": [{"min": "9.0.0", "apps": [
                app("longshot", "forgejo", "git.example.dev/Dev/Longshot"),
                app("old", "github", "a/b"),
                {"id": "phone", "name": "Phone", "repo": "a/c", "tag": "v1", "assets": {"android": "*.apk"}},
            ]}],
        });
        let list = parse(list.to_string().as_bytes()).unwrap();
        assert_eq!(list.iter().map(|r| r.refs[0].id.as_str()).collect::<Vec<_>>(), ["old", "longshot"]);
        assert_eq!(list[1].repo, "https://git.example.dev/Dev/Longshot");
        let url = "https://git.example.dev/Dev/Longshot/releases/download/v1/b.zip";
        assert!(matches!(&list[1].builds[0].file, File::Known { url: u, .. } if u == url));
    }

    #[test]
    fn only_files_that_were_checked_are_offered() {
        let sha = "ab".repeat(32);
        let app = |scan: &str, reviewed: bool| {
            let list = serde_json::json!({"apps": [{
                "id": "soh", "name": "Ship of Harkinian", "repo": "HarbourMasters/Shipwright", "tag": "9.3.3", "origin": "n64",
                "released_at": "2026-12-19T22:06:39Z", "tags": "not a list", "unknown": {"a": 1},
                "assets": {"linux": "SoH-*.appimage", "windows": "SoH-*-Win64.zip", "macos": "SoH-*-Mac.zip"},
                "files": {"windows": {"name": "SoH-Win64.zip", "sha256": sha, "scan": scan, "reviewed": reviewed}},
            }, {"id": "x", "name": "Soon", "repo": "a/b", "soon": true}, {"id": "y", "name": "Odd", "repo": "a b/c"}],
                "replaced": {"shipwright-1": "soh", "gone": "nowhere"}});
            parse(list.to_string().as_bytes()).unwrap()
        };
        let list = app("green", false);
        assert_eq!(list.len(), 1);
        let soh = &list[0];
        assert_eq!((soh.released, soh.console.as_str(), soh.features.len()), (1_797_717_999, "n64", 0));
        assert!(soh.is(&Ref { source: Source::RecompLauncher, id: "shipwright-1".into() }));
        assert_eq!(soh.key(), "recomplauncher:soh");
        // The catalogue names no Linux file: GitHub is asked for it.
        assert_eq!(soh.builds[0].file, File::GitHub { tag: "9.3.3".into(), pattern: "SoH-*.appimage".into() });
        let url = "https://github.com/HarbourMasters/Shipwright/releases/download/9.3.3/SoH-Win64.zip";
        assert!(matches!(&soh.builds[1].file, File::Known { url: u, .. } if u == url));
        assert_eq!(app("yellow", true)[0].builds.len(), 2);
        for scan in ["yellow", "pending", "red", ""] {
            assert_eq!(app(scan, false)[0].builds.len(), 1, "{scan}");
        }
    }
}
