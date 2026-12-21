//! Which file of a project's GitHub releases to download, through GitHub's API.

use heronite_i18n::tr;
use heronite_launch::net::{Net, RATE_LIMITED};
use serde_json::Value;

use super::sources::{Channel, Download};

const API: &str = "https://api.github.com/";

/// The file of a release that a [`Download`] picks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub repo: String,
    /// The release's tag (`v2.4.0`).
    pub tag: String,
    /// The file's name.
    pub asset: String,
    /// Where it is downloaded from (HTTPS).
    pub url: String,
    /// Its size in bytes; 0 when GitHub did not say.
    pub size: u64,
    /// Its SHA-256 (lower-case hex), when GitHub gives it.
    pub sha256: Option<String>,
}

/// The API address of the release `download` wants.
pub fn api_url(download: &Download) -> String {
    let repo = download.repo;
    match download.channel {
        Channel::Latest => format!("{API}repos/{repo}/releases/latest"),
        Channel::Newest => format!("{API}repos/{repo}/releases?per_page=10"),
        Channel::Tag(tag) => format!("{API}repos/{repo}/releases/tags/{tag}"),
    }
}

/// Looks the release up and picks its one file that `download.asset` matches. `token`: a GitHub
/// token, sent to the API only (never to the download's host), against the anonymous rate limit.
/// The error is translated, for the user.
pub fn resolve(net: &dyn Net, download: &Download, token: Option<&str>) -> Result<Release, String> {
    let url = api_url(download);
    let auth = token.map(|t| format!("Bearer {t}"));
    let headers: Vec<(&str, &str)> = match &auth {
        Some(a) if url.starts_with(API) => vec![("Authorization", a.as_str())],
        _ => Vec::new(),
    };
    let body = net.get_json_with(&url, &headers).map_err(|e| {
        if e == RATE_LIMITED {
            tr!("GitHub's hourly limit for this network was reached. Try again later, or use another method.").to_string()
        } else {
            tr!("Could not reach GitHub: {error}", error = e)
        }
    })?;
    let release = match download.channel {
        Channel::Newest => body.as_array().and_then(|list| list.iter().find(|r| r["draft"] != Value::Bool(true))).cloned(),
        _ => Some(body).filter(|r| r.is_object()),
    };
    let Some(release) = release else {
        return Err(tr!("{repo} has no release to download.", repo = download.repo));
    };
    pick(&release, download)
}

/// The asset of `release` that `download` wants: exactly one must match, so a change of names
/// upstream is reported rather than the wrong file installed.
fn pick(release: &Value, download: &Download) -> Result<Release, String> {
    let repo = download.repo;
    let tag = release["tag_name"].as_str().unwrap_or_default().to_string();
    let assets = release["assets"].as_array().map(Vec::as_slice).unwrap_or_default();
    let matching: Vec<&Value> = assets.iter().filter(|a| a["name"].as_str().is_some_and(|n| download.asset.matches(n))).collect();
    let asset = match matching.as_slice() {
        [one] => *one,
        [] => return Err(tr!("No file of {repo}'s release {tag} fits this computer.", repo = repo, tag = tag)),
        many => {
            let names: Vec<&str> = many.iter().filter_map(|a| a["name"].as_str()).collect();
            return Err(tr!(
                "Several files of {repo}'s release {tag} fit this computer ({files}): Heronite does not know which one to install.",
                repo = repo,
                tag = tag,
                files = names.join(", ")
            ));
        }
    };
    let url = asset["browser_download_url"].as_str().unwrap_or_default();
    if !url.starts_with("https://") {
        return Err(tr!("No file of {repo}'s release {tag} fits this computer.", repo = repo, tag = tag));
    }
    let sha256 = asset["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(str::to_ascii_lowercase)
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    Ok(Release {
        repo: repo.into(),
        tag,
        asset: asset["name"].as_str().unwrap_or_default().into(),
        url: url.into(),
        size: asset["size"].as_u64().unwrap_or(0),
        sha256,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::sources::{Asset, Package};
    use heronite_launch::net::FakeNet;
    use serde_json::json;

    const D: Download = Download {
        repo: "PCSX2/pcsx2",
        channel: Channel::Latest,
        asset: Asset { suffix: ".AppImage", all: &["linux", "x64"], none: &[] },
        package: Package::File,
    };

    fn asset(name: &str) -> Value {
        json!({"name": name, "browser_download_url": format!("https://github.com/PCSX2/pcsx2/releases/download/v2/{name}"), "size": 42, "digest": format!("sha256:{}", "AB".repeat(32))})
    }

    #[test]
    fn the_latest_release_and_its_one_matching_file() {
        let net = FakeNet::online().with_json(
            "https://api.github.com/repos/PCSX2/pcsx2/releases/latest",
            json!({"tag_name": "v2", "assets": [asset("pcsx2-v2-linux-appimage-x64-Qt.AppImage"), asset("pcsx2-v2-windows-x64-Qt.7z"), asset("pcsx2-v2-linux-appimage-x64-Qt.AppImage.zsync")]}),
        );
        let r = resolve(&net, &D, None).unwrap();
        assert_eq!(r.tag, "v2");
        assert_eq!(r.asset, "pcsx2-v2-linux-appimage-x64-Qt.AppImage");
        assert_eq!(r.url, "https://github.com/PCSX2/pcsx2/releases/download/v2/pcsx2-v2-linux-appimage-x64-Qt.AppImage");
        assert_eq!(r.size, 42);
        assert_eq!(r.sha256, Some("ab".repeat(32)));
    }

    #[test]
    fn newest_skips_drafts_and_tags_are_asked_by_name() {
        let newest = Download { channel: Channel::Newest, ..D };
        let net = FakeNet::online().with_json(
            "https://api.github.com/repos/PCSX2/pcsx2/releases?per_page=10",
            json!([{"draft": true, "tag_name": "v4", "assets": []}, {"draft": false, "prerelease": true, "tag_name": "v3", "assets": [{"name": "x-linux-x64.AppImage", "browser_download_url": "https://example.com/a", "size": 1}]}]),
        );
        let r = resolve(&net, &newest, None).unwrap();
        assert_eq!((r.tag.as_str(), r.sha256), ("v3", None));
        let tagged = Download { channel: Channel::Tag("continuous"), ..D };
        assert_eq!(api_url(&tagged), "https://api.github.com/repos/PCSX2/pcsx2/releases/tags/continuous");
        let err = resolve(
            &FakeNet::online().with_json("https://api.github.com/repos/PCSX2/pcsx2/releases?per_page=10", json!([])),
            &newest,
            None,
        );
        assert!(err.unwrap_err().contains("PCSX2/pcsx2"));
    }

    #[test]
    fn none_or_several_matching_files_name_the_release() {
        let url = "https://api.github.com/repos/PCSX2/pcsx2/releases/latest";
        let none = FakeNet::online().with_json(url, json!({"tag_name": "v2", "assets": [asset("pcsx2-v2-windows-x64-Qt.7z")]}));
        let err = resolve(&none, &D, None).unwrap_err();
        assert!(err.contains("PCSX2/pcsx2") && err.contains("v2"), "{err}");
        let two = FakeNet::online()
            .with_json(url, json!({"tag_name": "v2", "assets": [asset("a-linux-x64.AppImage"), asset("b-linux-x64.AppImage")]}));
        let err = resolve(&two, &D, None).unwrap_err();
        assert!(err.contains("a-linux-x64.AppImage, b-linux-x64.AppImage"), "{err}");
    }

    #[test]
    fn the_rate_limit_is_explained() {
        struct Limited;
        impl Net for Limited {
            fn is_online(&self) -> bool {
                true
            }
            fn get_json(&self, _: &str) -> Result<Value, String> {
                Err(RATE_LIMITED.into())
            }
            fn download(&self, _: &str, _: &std::path::Path, _: heronite_launch::net::Cancel) -> Result<(), String> {
                Err("no".into())
            }
        }
        assert!(resolve(&Limited, &D, Some("t")).unwrap_err().contains("hourly limit"));
        assert!(resolve(&FakeNet::online(), &D, None).unwrap_err().contains("404"));
    }
}
