//! The latest GitHub release and the assets this build can install.

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::package::Package;
use crate::version::Version;

/// Architecture part of the AppImage names (`appimagetool`'s `ARCH`).
pub const ARCH: &str = if cfg!(target_arch = "aarch64") { "aarch64" } else { "x86_64" };

/// The largest API answer read (a release with its notes and assets is a few KB).
const MAX_API_BYTES: u64 = 1024 * 1024;

/// The release's list of every file's SHA-256 (`sha256sum`'s format), signed
/// once in [`CHECKSUMS_SIGNATURE`].
pub const CHECKSUMS: &str = "SHA256SUMS";
/// The minisign signature of [`CHECKSUMS`].
pub const CHECKSUMS_SIGNATURE: &str = "SHA256SUMS.minisig";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    pub name: String,
    pub url: String,
    /// Bytes as GitHub reports them (0 = unknown).
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    /// `X.Y.Z` (the tag without its `v`).
    pub version: String,
    /// Release title (`Heronite v0.1.4`).
    pub name: String,
    /// Release notes, Markdown (grouped commit list made by git-cliff).
    pub notes: String,
    pub page_url: String,
    /// RFC 3339 (`2026-10-11T12:00:00Z`).
    pub published_at: String,
    /// The AppImage for this architecture; `None` when the release has none.
    pub appimage: Option<Asset>,
    /// Its minisign signature; without one the app does not install it.
    pub signature: Option<Asset>,
    /// The system packages (.deb, .rpm, Arch) of the release and their
    /// `.minisig` signatures.
    #[serde(default)]
    pub packages: Vec<Asset>,
    /// The Windows setup and portable zip ([`WindowsAsset`]) and their
    /// `.minisig` signatures.
    #[serde(default)]
    pub windows: Vec<Asset>,
    /// [`CHECKSUMS`] and its signature, when the release has both.
    #[serde(default)]
    pub checksums: Option<Checksums>,
}

/// The signed list of the release's checksums.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checksums {
    pub list: Asset,
    pub signature: Asset,
}

/// What shows a download is the release's own file.
///
/// Releases up to 1.0 sign every file (`<file>.minisig`); later ones also
/// publish one signed [`CHECKSUMS`] list, which is checked first. The
/// per-file signatures stay for a while, for the versions that only read
/// them, and then go (the list alone is enough from then on).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Proof {
    /// The file's SHA-256 in the signed [`CHECKSUMS`].
    Checksums(Checksums),
    /// The file's own `.minisig`.
    Signature(Asset),
}

/// The Windows downloads of a release, found by their exact names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowsAsset {
    /// `Heronite-Setup-x86_64.exe`: the per-user installer.
    Setup,
    /// `Heronite-Portable-x86_64.zip`: the portable copy (`Heronite/` inside).
    Portable,
}

impl WindowsAsset {
    pub fn file_name(self) -> String {
        match self {
            WindowsAsset::Setup => format!("Heronite-Setup-{ARCH}.exe"),
            WindowsAsset::Portable => format!("Heronite-Portable-{ARCH}.zip"),
        }
    }

    fn of(name: &str) -> bool {
        let name = name.strip_suffix(".minisig").unwrap_or(name);
        [WindowsAsset::Setup, WindowsAsset::Portable].iter().any(|k| k.file_name() == name)
    }
}

impl Release {
    pub fn parsed_version(&self) -> Option<Version> {
        Version::parse(&self.version)
    }

    /// Newer than `current` (a release with an unreadable version never is).
    pub fn is_newer_than(&self, current: &Version) -> bool {
        self.parsed_version().is_some_and(|v| &v > current)
    }

    /// The app can download and swap it in by itself.
    pub fn installable(&self) -> bool {
        self.appimage_proof().is_some()
    }

    /// The signed list when the release has one, else the file's own
    /// signature `own`.
    fn proof(&self, own: Option<&Asset>) -> Option<Proof> {
        match (&self.checksums, own) {
            (Some(c), _) => Some(Proof::Checksums(c.clone())),
            (None, Some(sig)) => Some(Proof::Signature(sig.clone())),
            (None, None) => None,
        }
    }

    /// What proves [`Release::appimage`] (`None` without an AppImage).
    pub fn appimage_proof(&self) -> Option<Proof> {
        self.appimage.as_ref()?;
        self.proof(self.signature.as_ref())
    }

    /// What proves [`Release::package`] (`None` without that package).
    pub fn package_proof(&self, package: Package) -> Option<Proof> {
        self.package(package)?;
        self.proof(self.package_signature(package))
    }

    /// What proves [`Release::windows_asset`] (`None` without that file).
    pub fn windows_proof(&self, kind: WindowsAsset) -> Option<Proof> {
        self.windows_asset(kind)?;
        self.proof(self.windows_signature(kind))
    }

    /// The file of `package`'s format for this architecture.
    pub fn package(&self, package: Package) -> Option<&Asset> {
        let suffix = package.file_suffix()?;
        self.packages.iter().find(|a| a.name.starts_with("heronite") && a.name.ends_with(&suffix))
    }

    /// The own signature of [`Release::package`].
    fn package_signature(&self, package: Package) -> Option<&Asset> {
        let name = format!("{}.minisig", self.package(package)?.name);
        self.packages.iter().find(|a| a.name == name)
    }

    /// The Windows download `kind`.
    pub fn windows_asset(&self, kind: WindowsAsset) -> Option<&Asset> {
        let name = kind.file_name();
        self.windows.iter().find(|a| a.name == name)
    }

    /// The own signature of [`Release::windows_asset`].
    fn windows_signature(&self, kind: WindowsAsset) -> Option<&Asset> {
        let name = format!("{}.minisig", kind.file_name());
        self.windows.iter().find(|a| a.name == name)
    }

    /// `2026-10-11` from [`Release::published_at`].
    pub fn date(&self) -> &str {
        self.published_at.split('T').next().unwrap_or_default()
    }
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

impl From<&GhAsset> for Asset {
    fn from(a: &GhAsset) -> Self {
        Asset { name: a.name.clone(), url: a.browser_download_url.clone(), size: a.size }
    }
}

/// The AppImage to install: the fixed name first (`Heronite-x86_64.AppImage`),
/// else a versioned one (`Heronite-0.1.4-x86_64.AppImage`).
fn pick_appimage(assets: &[GhAsset]) -> Option<&GhAsset> {
    let fixed = format!("Heronite-{ARCH}.AppImage");
    let suffix = format!("-{ARCH}.AppImage");
    assets.iter().find(|a| a.name == fixed).or_else(|| assets.iter().find(|a| a.name.starts_with("Heronite-") && a.name.ends_with(&suffix)))
}

/// Parses `GET /repos/{repo}/releases/latest`.
pub fn parse_latest(json: &str) -> Result<Release> {
    let r: GhRelease = serde_json::from_str(json).context("unexpected GitHub release response")?;
    if r.draft || r.prerelease {
        bail!("the latest release is a draft or a pre-release");
    }
    let version = Version::parse(&r.tag_name).ok_or_else(|| anyhow!("the release tag {:?} is not a version", r.tag_name))?;
    let appimage = pick_appimage(&r.assets);
    let signature = appimage.and_then(|a| {
        let name = format!("{}.minisig", a.name);
        r.assets.iter().find(|s| s.name == name)
    });
    let named = |name: &str| r.assets.iter().find(|a| a.name == name).map(Asset::from);
    let checksums = named(CHECKSUMS).zip(named(CHECKSUMS_SIGNATURE)).map(|(list, signature)| Checksums { list, signature });
    Ok(Release {
        version: version.to_string(),
        name: r.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("Heronite {}", r.tag_name)),
        notes: r.body.unwrap_or_default().replace("\r\n", "\n"),
        page_url: r.html_url,
        published_at: r.published_at.unwrap_or_default(),
        appimage: appimage.map(Asset::from),
        signature: signature.map(Asset::from),
        packages: r
            .assets
            .iter()
            .filter(|a| {
                let name = a.name.strip_suffix(".minisig").unwrap_or(&a.name);
                [".deb", ".rpm", ".pkg.tar.zst"].iter().any(|ext| name.ends_with(ext))
            })
            .map(Asset::from)
            .collect(),
        windows: r.assets.iter().filter(|a| WindowsAsset::of(&a.name)).map(Asset::from).collect(),
        checksums,
    })
}

#[derive(Debug)]
pub enum Fetched {
    /// Same answer as for `etag`: the stored release is still the latest.
    NotModified,
    Latest {
        release: Box<Release>,
        etag: Option<String>,
    },
}

/// Asks `api_url` for the latest release. With the ETag of the last answer
/// GitHub replies 304 when nothing changed (no body to read or parse).
pub fn fetch_latest(api_url: &str, etag: Option<&str>) -> Result<Fetched> {
    let mut req = crate::agent()
        .get(api_url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .config()
        .timeout_global(Some(Duration::from_secs(30)))
        .build();
    if let Some(etag) = etag.filter(|e| !e.is_empty()) {
        req = req.header("If-None-Match", etag);
    }
    let mut resp = req.call().map_err(crate::http_error).with_context(|| format!("checking {api_url}"))?;
    if resp.status() == 304 {
        return Ok(Fetched::NotModified);
    }
    let etag = resp.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_owned);
    let body = resp.body_mut().with_config().limit(MAX_API_BYTES).read_to_string().map_err(|e| anyhow!("{e}"))?;
    Ok(Fetched::Latest { release: Box::new(parse_latest(&body)?), etag })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gh(tag: &str, assets: &[&str]) -> String {
        let assets: Vec<_> =
            assets.iter().map(|n| serde_json::json!({"name": n, "browser_download_url": format!("https://dl/{n}"), "size": 42})).collect();
        serde_json::json!({
            "tag_name": tag,
            "name": format!("Heronite {tag}"),
            "body": "### Features\r\n- Something new",
            "html_url": format!("https://github.com/x/y/releases/tag/{tag}"),
            "published_at": "2026-10-11T12:00:00Z",
            "draft": false,
            "prerelease": false,
            "assets": assets,
        })
        .to_string()
    }

    #[test]
    fn prefers_the_fixed_name_and_finds_its_signature() {
        let json = gh(
            "v0.1.4",
            &[
                "Heronite-0.1.4-x86_64.AppImage",
                "Heronite-0.1.4-x86_64.AppImage.minisig",
                "Heronite-x86_64.AppImage",
                "Heronite-x86_64.AppImage.minisig",
                "Heronite-x86_64.AppImage.zsync",
                "heronite_0.1.4_amd64.deb",
                "heronite_0.1.4_amd64.deb.minisig",
                "heronite-0.1.4-1.x86_64.rpm",
                "heronite-0.1.4-1-x86_64.pkg.tar.zst",
            ],
        );
        let r = parse_latest(&json).unwrap();
        assert_eq!(r.packages.len(), 4);
        if ARCH == "x86_64" {
            assert_eq!(r.package(Package::Deb).unwrap().name, "heronite_0.1.4_amd64.deb");
            assert_eq!(r.package_signature(Package::Deb).unwrap().name, "heronite_0.1.4_amd64.deb.minisig");
            assert!(r.package_signature(Package::Rpm).is_none());
            assert_eq!(r.package(Package::Rpm).unwrap().name, "heronite-0.1.4-1.x86_64.rpm");
            assert_eq!(r.package(Package::Arch).unwrap().name, "heronite-0.1.4-1-x86_64.pkg.tar.zst");
        }
        assert!(r.package(Package::Aur).is_none(), "the AUR's package is not a release file");
        assert!(r.package(Package::Copr).is_none(), "the COPR's package is not a release file");
        assert!(r.package(Package::Nix).is_none(), "Nix builds it from the flake");
        assert_eq!(r.version, "0.1.4");
        assert_eq!(r.date(), "2026-10-11");
        assert_eq!(r.notes, "### Features\n- Something new");
        if ARCH == "x86_64" {
            assert_eq!(r.appimage.as_ref().unwrap().name, "Heronite-x86_64.AppImage");
            assert_eq!(r.signature.as_ref().unwrap().url, "https://dl/Heronite-x86_64.AppImage.minisig");
            assert!(r.installable());
        }
        assert!(r.is_newer_than(&Version::parse("0.1.3").unwrap()));
        assert!(!r.is_newer_than(&Version::parse("0.1.4").unwrap()));
    }

    #[test]
    fn versioned_asset_without_signature_is_not_installable() {
        let r = parse_latest(&gh("v0.2.0", &["Heronite-0.2.0-x86_64.AppImage", "Heronite-0.2.0-x86_64.AppImage.sha256"])).unwrap();
        if ARCH == "x86_64" {
            assert_eq!(r.appimage.as_ref().unwrap().name, "Heronite-0.2.0-x86_64.AppImage");
        }
        assert!(r.signature.is_none());
        assert!(!r.installable());
        let none = parse_latest(&gh("v0.2.0", &["notes.txt"])).unwrap();
        assert!(none.appimage.is_none());
        assert!(none.package(Package::Deb).is_none());
    }

    #[test]
    fn rejects_bad_tags_and_prereleases() {
        assert!(parse_latest(&gh("nightly", &[])).is_err());
        let mut v: serde_json::Value = serde_json::from_str(&gh("v1.0.0", &[])).unwrap();
        v["prerelease"] = true.into();
        assert!(parse_latest(&v.to_string()).is_err());
        assert!(parse_latest("{").is_err());
    }

    #[test]
    fn finds_the_windows_assets_by_their_exact_names() {
        let json = gh(
            "v0.3.0",
            &[
                "Heronite-Setup-x86_64.exe",
                "Heronite-Setup-x86_64.exe.minisig",
                "Heronite-Portable-x86_64.zip",
                "Heronite-Portable-0.3.0-x86_64.zip",
                "Heronite-Portable-x86_64.zip.sha256",
                "Heronite-x86_64.AppImage",
            ],
        );
        let r = parse_latest(&json).unwrap();
        if ARCH == "x86_64" {
            assert_eq!(r.windows.len(), 3);
            assert_eq!(r.windows_asset(WindowsAsset::Setup).unwrap().url, "https://dl/Heronite-Setup-x86_64.exe");
            assert_eq!(r.windows_signature(WindowsAsset::Setup).unwrap().name, "Heronite-Setup-x86_64.exe.minisig");
            assert_eq!(r.windows_asset(WindowsAsset::Portable).unwrap().size, 42);
            // Unsigned: not installable, only announced.
            assert!(r.windows_signature(WindowsAsset::Portable).is_none());
        }
        let none = parse_latest(&gh("v0.3.0", &["Heronite-x86_64.AppImage"])).unwrap();
        assert!(none.windows.is_empty() && none.windows_asset(WindowsAsset::Setup).is_none());
    }

    #[test]
    fn the_signed_checksums_come_first_and_the_own_signatures_stay_a_fallback() {
        let both = [
            "Heronite-x86_64.AppImage",
            "Heronite-x86_64.AppImage.minisig",
            "heronite_1.1.0-1_amd64.deb",
            "Heronite-Setup-x86_64.exe",
            "SHA256SUMS",
            "SHA256SUMS.minisig",
        ];
        let r = parse_latest(&gh("v1.1.0", &both)).unwrap();
        let list = Checksums {
            list: Asset { name: CHECKSUMS.into(), url: "https://dl/SHA256SUMS".into(), size: 42 },
            signature: Asset { name: CHECKSUMS_SIGNATURE.into(), url: "https://dl/SHA256SUMS.minisig".into(), size: 42 },
        };
        assert_eq!(r.checksums.as_ref(), Some(&list));
        if ARCH == "x86_64" {
            assert_eq!(r.appimage_proof(), Some(Proof::Checksums(list.clone())));
            // No .minisig of their own: the list is enough.
            assert_eq!(r.package_proof(Package::Deb), Some(Proof::Checksums(list.clone())));
            assert_eq!(r.windows_proof(WindowsAsset::Setup), Some(Proof::Checksums(list)));
        }
        assert_eq!(r.package_proof(Package::Rpm), None, "no such file");
        assert_eq!(r.package_proof(Package::Aur), None, "the AUR's helper installs it");
        assert_eq!(r.package_proof(Package::Copr), None, "dnf installs it from the COPR");
        assert_eq!(r.package_proof(Package::Nix), None, "Nix builds it from the flake");

        // Up to 1.0: only the own signatures.
        let old = parse_latest(&gh("v1.0.0", &both[..3])).unwrap();
        assert!(old.checksums.is_none());
        if ARCH == "x86_64" {
            let sig = Asset {
                name: "Heronite-x86_64.AppImage.minisig".into(),
                url: "https://dl/Heronite-x86_64.AppImage.minisig".into(),
                size: 42,
            };
            assert_eq!(old.appimage_proof(), Some(Proof::Signature(sig)));
            assert_eq!(old.package_proof(Package::Deb), None, "unsigned");
        }
        // A list without its signature proves nothing.
        let unsigned = parse_latest(&gh("v1.1.0", &["Heronite-x86_64.AppImage", "SHA256SUMS"])).unwrap();
        assert!(unsigned.checksums.is_none() && !unsigned.installable());
    }

    #[test]
    fn stored_release_without_packages_still_reads() {
        let r = parse_latest(&gh("v0.1.4", &["Heronite-x86_64.AppImage"])).unwrap();
        let mut v = serde_json::to_value(&r).unwrap();
        v.as_object_mut().unwrap().remove("packages");
        v.as_object_mut().unwrap().remove("windows");
        v.as_object_mut().unwrap().remove("checksums");
        let back: Release = serde_json::from_value(v).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn stored_release_round_trips() {
        let r = parse_latest(&gh("v0.1.4", &["Heronite-x86_64.AppImage"])).unwrap();
        let back: Release = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
    }
}
