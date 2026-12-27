//! Quiver's catalogue: a paged public API (`/openapi.json` describes it). It installs only the
//! releases its maintainers verified, each file with its checksum.

use std::collections::{BTreeMap, HashMap};

use heronite_i18n::tr;
use heronite_launch::net::{Net, RATE_LIMITED};
use serde::de::DeserializeOwned;
use serde::Deserialize;

use super::{consoles, Build, File, Os, Recomp, Ref, Source};
use crate::files;

pub(super) const API: &str = "https://api.quiverlauncher.com/api/v1";
/// The most pages of 100 read: far more than there are.
const MOST_PAGES: usize = 400;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    items: Vec<serde_json::Value>,
    #[serde(default)]
    next_cursor: Option<String>,
    #[serde(default)]
    is_done: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct App {
    id: String,
    catalog_id: String,
    slug: String,
    name: String,
    project_name: String,
    project_type: String,
    description: String,
    games: Vec<Game>,
    consoles: Vec<String>,
    based_on: BasedOn,
    developer: Developer,
    library_art: Art,
    artwork: String,
    tags: Vec<String>,
    #[serde(rename = "supportedOS")]
    supported_os: Vec<String>,
    release_formats: Vec<String>,
    recommended: u32,
    verified: Option<Verified>,
    launcher: Launcher,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Game {
    title: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct BasedOn {
    console: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Developer {
    name: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Art {
    capsule: String,
    hero: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Verified {
    version: String,
    /// Milliseconds since 1970.
    released_at: f64,
    /// Every file has a checksum.
    pinned: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Launcher {
    preferred_executables: BTreeMap<String, Vec<String>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Status {
    slug: String,
    provider: String,
    repository: String,
}

/// Every item of `path`, page after page. One that is not readable is left out.
fn pages<T: DeserializeOwned>(net: &dyn Net, path: &str) -> Result<Vec<T>, String> {
    let mut out = Vec::new();
    let mut cursor = String::new();
    for _ in 0..MOST_PAGES {
        let body = net.get_json(&format!("{API}{path}?limit=100{cursor}"))?;
        let page: Page = serde_json::from_value(body).map_err(|e| e.to_string())?;
        out.extend(page.items.into_iter().filter_map(|item| serde_json::from_value(item).ok()));
        match page.next_cursor.filter(|c| !page.is_done && !c.is_empty()) {
            Some(next) if next.chars().all(|c| c.is_ascii_graphic() && !matches!(c, '&' | '#' | '%' | '+')) => {
                cursor = format!("&cursor={next}");
            }
            _ => break,
        }
    }
    Ok(out)
}

pub(super) fn read(net: &dyn Net) -> Result<Vec<Recomp>, String> {
    let all = || -> Result<_, String> { Ok((pages::<App>(net, "/apps")?, pages::<Status>(net, "/release-status")?)) };
    let (apps, status) = all().map_err(|e| tr!("Could not reach {site}: {error}", site = "quiverlauncher.com", error = e))?;
    let repos: HashMap<String, Status> = status.into_iter().map(|s| (s.slug.clone(), s)).collect();
    // Its emulators, tools and games of their own are not recomps.
    let recomps = apps.into_iter().filter(|a| a.project_type == "port" && !a.catalog_id.is_empty() && !a.slug.is_empty());
    Ok(recomps.filter_map(|a| recomp(a, &repos)).collect())
}

fn recomp(app: App, repos: &HashMap<String, Status>) -> Option<Recomp> {
    let status = repos.get(&app.slug)?;
    let server = match status.provider.as_str() {
        "github" => "github.com",
        "gitlab" => "gitlab.com",
        _ => return None,
    };
    let verified = app.verified.unwrap_or_default();
    let has = |format: &str| app.release_formats.iter().any(|f| f == format);
    let build = |os: Os| {
        let (name, own) = match os {
            Os::Linux => ("linux", "appimage"),
            Os::Windows => ("windows", "exe"),
        };
        let here = app.supported_os.iter().any(|o| o == name) && (has("archive") || has(own));
        (here && verified.pinned && !verified.version.is_empty()).then(|| Build {
            source: Source::Quiver,
            os,
            version: verified.version.clone(),
            file: File::Quiver { slug: app.slug.clone() },
        })
    };
    let builds: Vec<Build> = [Os::Linux, Os::Windows].into_iter().filter_map(build).collect();
    if !app.supported_os.iter().any(|o| o == "linux" || o == "windows") {
        return None;
    }
    let console = Some(app.based_on.console.as_str()).filter(|c| !c.is_empty()).or(app.consoles.first().map(String::as_str));
    let game = app.games.into_iter().next().map(|g| g.title).filter(|t| !t.is_empty());
    let picture = |url: String| if url.starts_with("https://") { url } else { String::new() };
    let cover = Some(app.library_art.capsule).filter(|u| !u.is_empty()).unwrap_or(app.artwork);
    // Quiver keys installs.json by id. Keep catalogId first for games already in the Collection.
    let mut refs = vec![Ref { source: Source::Quiver, id: app.catalog_id }];
    if !app.id.is_empty() && app.id != refs[0].id {
        refs.push(Ref { source: Source::Quiver, id: app.id });
    }
    Some(Recomp {
        refs,
        pages: vec![(Source::Quiver, format!("https://quiverlauncher.com/apps/{}", app.slug))],
        repo: format!("https://{server}/{}", status.repository),
        name: if app.project_name.is_empty() { app.name.clone() } else { app.project_name },
        game: game.unwrap_or(app.name),
        console: consoles::canonical(console.unwrap_or_default()).into(),
        about: app.description.trim().into(),
        developer: app.developer.name,
        cover: picture(cover),
        hero: picture(app.library_art.hero),
        features: features(&app.tags),
        released: (verified.released_at / 1000.) as i64,
        players: 0,
        recommended: app.recommended,
        ended: false,
        builds,
        programs: app.launcher.preferred_executables.into_values().flatten().collect(),
    })
}

/// The tags that say what a recomp adds, worded like RecompLauncher's; the others name its console
/// and its kind.
fn features(tags: &[String]) -> Vec<String> {
    const FEATURES: [(&str, &str); 10] = [
        ("widescreen", "Widescreen"),
        ("ultrawide", "Ultrawide"),
        ("unlocked framerate", "High FPS"),
        ("increased internal resolution", "Upscaling"),
        ("controller support", "Controller"),
        ("keyboard and mouse", "Keyboard & Mouse"),
        ("mod support", "Mods"),
        ("online multiplayer", "Online"),
        ("split screen", "Split Screen"),
        ("hd textures", "HD Textures"),
    ];
    FEATURES.iter().filter(|(tag, _)| tags.iter().any(|t| t == tag)).map(|(_, name)| name.to_string()).collect()
}

/// A file of a verified release.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Asset {
    url: String,
    filename: String,
    os: String,
    architecture: String,
    size: f64,
    checksum: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Release {
    version: String,
    assets: Vec<Asset>,
}

/// A file to download: its name, address, size in bytes and SHA-256.
#[derive(Debug)]
pub(crate) struct ReleaseFile {
    pub version: String,
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

/// The file of the newest verified release of the app `slug` for `os`, one of the `programs` that
/// start it before the others. `None`: none of them can be installed.
pub(crate) fn release_files(net: &dyn Net, slug: &str, os: Os, programs: &[String]) -> Result<Option<ReleaseFile>, String> {
    let body = net.get_json(&format!("{API}/apps/{slug}/releases?limit=1")).map_err(|e| {
        let why = if e == RATE_LIMITED { tr!("Too many requests. Try again later.").to_string() } else { e };
        tr!("Could not reach {site}: {error}", site = "quiverlauncher.com", error = why)
    })?;
    let page: Page = serde_json::from_value(body).map_err(|e| e.to_string())?;
    let Some(release) = page.items.into_iter().next().and_then(|r| serde_json::from_value::<Release>(r).ok()) else {
        return Ok(None);
    };
    let sha256 = |a: &Asset| a.checksum.strip_prefix("sha256:").filter(|h| h.len() == 64).map(str::to_ascii_lowercase);
    let wanted = match os {
        Os::Linux => "linux",
        Os::Windows => "windows",
    };
    let rank = |a: &Asset| {
        let named = programs.iter().any(|p| files::fits(p, &a.filename));
        let bits = match a.architecture.as_str() {
            "x64" => 0,
            "x86" => 2,
            _ => 1,
        };
        // An AppImage before an archive on Linux, a folder before a lone `.exe` on Windows.
        let program = files::kind(&a.filename, os) == Some(files::Kind::Program);
        (bits, !named, program != (os == Os::Linux), a.filename.clone())
    };
    let fits = |a: &Asset| {
        a.os == wanted
            && matches!(a.architecture.as_str(), "x64" | "x86" | "unknown" | "universal" | "")
            && files::kind(&a.filename, os).is_some()
            && a.url.starts_with("https://")
            && sha256(a).is_some()
    };
    let best = release.assets.iter().filter(|a| fits(a)).min_by_key(|a| rank(a));
    Ok(best.map(|a| ReleaseFile {
        version: release.version.clone(),
        name: a.filename.clone(),
        url: a.url.clone(),
        size: a.size.max(0.) as u64,
        sha256: sha256(a).unwrap_or_default(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_launch::net::FakeNet;
    use serde_json::json;

    #[test]
    fn every_page_is_read_and_only_ports_for_a_pc_with_a_verified_release_can_be_installed() {
        let app = |slug: &str, kind: &str, os: &[&str], pinned: bool| {
            json!({"catalogId": format!("q_{slug}"), "slug": slug, "name": "Splosion Man", "projectName": "Splosion Man Recomp",
                "projectType": kind, "supportedOS": os, "releaseFormats": ["archive"], "games": [{"title": "'Splosion Man"}],
                "basedOn": {"console": "x360"}, "tags": ["recomp", "widescreen"], "description": " A port. ",
                "libraryArt": {"capsule": "https://cdn/x.webp", "hero": "http://cdn/y.webp"},
                "launcher": {"filesToAdd": [], "preferredExecutables": {"linux": ["S-*.AppImage"]}},
                "verified": {"version": "v2", "releasedAt": 1794682030000u64, "pinned": pinned}})
        };
        let status = |slug: &str| json!({"slug": slug, "provider": "github", "repository": format!("Dev/{slug}")});
        let net = FakeNet::online()
            .with_json(&format!("{API}/apps?limit=100"), json!({"items": [app("a", "port", &["linux", "android"], true), 7], "nextCursor": "n2", "isDone": false}))
            .with_json(
                &format!("{API}/apps?limit=100&cursor=n2"),
                json!({"items": [app("b", "tool", &["linux"], true), app("c", "port", &["android"], true), app("d", "port", &["windows"], false)], "nextCursor": "n3", "isDone": true}),
            )
            .with_json(&format!("{API}/release-status?limit=100"), json!({"items": [status("a"), status("b"), status("c"), status("d")], "isDone": true}));
        let list = read(&net).unwrap();
        assert_eq!(list.iter().map(|r| r.refs[0].id.as_str()).collect::<Vec<_>>(), ["q_a", "q_d"]);
        let a = &list[0];
        assert_eq!((a.name.as_str(), a.game.as_str(), a.console.as_str()), ("Splosion Man Recomp", "'Splosion Man", "x360"));
        assert_eq!((a.repo.as_str(), a.about.as_str(), a.hero.as_str()), ("https://github.com/Dev/a", "A port.", ""));
        assert_eq!((a.features.as_slice(), a.released), (["Widescreen".to_string()].as_slice(), 1_794_682_030));
        assert_eq!(a.builds.iter().map(|b| b.os).collect::<Vec<_>>(), [Os::Linux]);
        assert!(list[1].builds.is_empty(), "a release without checksums cannot be checked");
    }

    #[test]
    fn the_file_for_this_pc_is_picked_among_a_releases() {
        let asset = |name: &str, os: &str, arch: &str, checksum: &str| json!({"filename": name, "os": os, "architecture": arch, "size": 3, "checksum": checksum, "url": format!("https://github.com/{name}")});
        let sum = format!("sha256:{}", "AB".repeat(32));
        let files = |assets: Vec<serde_json::Value>| {
            FakeNet::online().with_json(&format!("{API}/apps/s/releases?limit=1"), json!({"items": [{"version": "v2", "assets": assets}]}))
        };
        let all = files(vec![
            asset("S-linux-arm64.tar.gz", "linux", "arm64", &sum),
            asset("S-linux-x86.AppImage", "linux", "x86", &sum),
            asset("S-linux-x64.tar.gz", "linux", "x64", &sum),
            asset("S-x86_64.AppImage", "linux", "x64", &sum),
            asset("S-x86_64.AppImage.version", "linux", "x64", &sum),
            asset("S-win.zip", "windows", "unknown", &sum),
        ]);
        let pick = |net: &FakeNet, os, programs: &[&str]| {
            let programs: Vec<String> = programs.iter().map(|p| p.to_string()).collect();
            release_files(net, "s", os, &programs).unwrap()
        };
        let f = pick(&all, Os::Linux, &[]).unwrap();
        assert_eq!((f.name.as_str(), f.version.as_str(), f.size, f.sha256), ("S-x86_64.AppImage", "v2", 3, "ab".repeat(32)));
        assert_eq!(pick(&all, Os::Linux, &["s-linux-*.tar.gz"]).unwrap().name, "S-linux-x64.tar.gz");
        assert_eq!(pick(&all, Os::Windows, &[]).unwrap().name, "S-win.zip");
        assert!(pick(&files(vec![asset("S-win.zip", "windows", "x64", "")]), Os::Windows, &[]).is_none());
        assert!(release_files(&FakeNet::offline(), "s", Os::Linux, &[]).unwrap_err().contains("quiverlauncher.com"));
    }
}
