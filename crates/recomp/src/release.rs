//! The file a build is downloaded from.

use heronite_emulation::install::release::Release;
use heronite_i18n::tr;
use heronite_launch::net::{Net, RATE_LIMITED};
use serde_json::Value;

use crate::catalog::release_files;
use crate::files::{self, fits};
use crate::{Build, File, Recomp};

fn no_file(recomp: &Recomp, tag: &str) -> String {
    tr!("No file of {repo}'s release {tag} fits this computer.", repo = recomp.name, tag = tag)
}

/// Finds the file of `build`: the catalogue names it, or it is asked for. The error is translated.
pub(crate) fn resolve(net: &dyn Net, recomp: &Recomp, build: &Build) -> Result<Release, String> {
    let release = |tag: &str, asset: String, url: String, size: u64, sha256: Option<String>| Release {
        repo: recomp.repo.clone(),
        tag: tag.to_string(),
        asset,
        url,
        size,
        sha256,
    };
    let found = match &build.file {
        File::Known { name, url, sha256 } => release(&build.version, name.clone(), url.clone(), 0, Some(sha256.clone())),
        File::Quiver { slug } => {
            let f = release_files(net, slug, build.os, &recomp.programs)?.ok_or_else(|| no_file(recomp, &build.version))?;
            release(&f.version, f.name, f.url, f.size, Some(f.sha256))
        }
        File::GitHub { tag, pattern } => {
            let repo = recomp.repo.trim_start_matches("https://github.com/");
            let body = net.get_json(&format!("https://api.github.com/repos/{repo}/releases/tags/{tag}")).map_err(|e| {
                if e == RATE_LIMITED {
                    tr!("GitHub's hourly limit for this network was reached. Try again later, or use another method.").to_string()
                } else {
                    tr!("Could not reach GitHub: {error}", error = e)
                }
            })?;
            let text = |a: &Value, key: &str| a[key].as_str().unwrap_or_default().to_string();
            let assets = body["assets"].as_array().map(Vec::as_slice).unwrap_or_default();
            let asset = assets
                .iter()
                .find(|a| fits(pattern, &text(a, "name")) && files::kind(&text(a, "name"), build.os).is_some())
                .ok_or_else(|| no_file(recomp, tag))?;
            let sha256 = text(asset, "digest").strip_prefix("sha256:").map(str::to_ascii_lowercase).filter(|h| h.len() == 64);
            release(tag, text(asset, "name"), text(asset, "browser_download_url"), asset["size"].as_u64().unwrap_or(0), sha256)
        }
    };
    if !found.url.starts_with("https://") || files::kind(&found.asset, build.os).is_none() {
        return Err(no_file(recomp, &found.tag));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Os, Source};
    use heronite_launch::net::FakeNet;
    use serde_json::json;

    #[test]
    fn github_is_asked_for_a_file_no_catalogue_names() {
        let recomp = Recomp { name: "Banjo".into(), repo: "https://github.com/BanjoRecomp/BanjoRecomp".into(), ..Default::default() };
        let build = |pattern: &str| Build {
            source: Source::RecompLauncher,
            os: Os::Linux,
            version: "v1".into(),
            file: File::GitHub { tag: "v1".into(), pattern: pattern.into() },
        };
        let asset = |name: &str| json!({"name": name, "browser_download_url": format!("https://github.com/x/{name}"), "size": 4, "digest": format!("sha256:{}", "CD".repeat(32))});
        let net = FakeNet::online().with_json(
            "https://api.github.com/repos/BanjoRecomp/BanjoRecomp/releases/tags/v1",
            json!({"tag_name": "v1", "assets": [asset("Banjo-v1-Windows.zip"), asset("Banjo-v1-Linux-X64.tar.gz")]}),
        );
        let r = resolve(&net, &recomp, &build("Banjo-*-Linux-X64.tar.gz")).unwrap();
        assert_eq!((r.asset.as_str(), r.size, r.sha256), ("Banjo-v1-Linux-X64.tar.gz", 4, Some("cd".repeat(32))));
        assert!(resolve(&net, &recomp, &build("Banjo-*.AppImage")).unwrap_err().contains("Banjo"));
        assert!(resolve(&FakeNet::offline(), &recomp, &build("*")).unwrap_err().contains("GitHub"));
        let odd = Build { file: File::Known { name: "a.zip".into(), url: "http://x/a.zip".into(), sha256: "0".repeat(64) }, ..build("") };
        assert!(resolve(&net, &recomp, &odd).is_err());
    }
}
