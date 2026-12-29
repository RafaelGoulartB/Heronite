pub mod history;
pub mod install;
pub mod package;
#[cfg(windows)]
pub mod portable;
pub mod prefs;
pub mod relaunch;
pub mod release;
#[cfg(windows)]
pub mod setup;
pub mod version;

pub use history::{History, ReleaseNotes};
pub use install::{InstallError, Progress, Target, Unsupported};
pub use package::Package;
#[cfg(windows)]
pub use portable::Portable;
pub use prefs::Prefs;
pub use release::{Asset, Checksums, Fetched, Proof, Release, WindowsAsset};
#[cfg(windows)]
pub use setup::Installer;
pub use version::Version;

/// GitHub API endpoint of the latest (non-draft, non-prerelease) release.
pub const LATEST_API: &str = "https://api.github.com/repos/RafaelGoulartB/Heronite/releases/latest";

/// GitHub API endpoint of every release, in pages.
pub const RELEASES_API: &str = "https://api.github.com/repos/RafaelGoulartB/Heronite/releases";

/// The project on GitHub (a star, issues, Discussions).
pub const REPO_PAGE: &str = "https://github.com/RafaelGoulartB/Heronite";

/// The releases page, for people who update by hand.
pub const RELEASES_PAGE: &str = "https://github.com/RafaelGoulartB/Heronite/releases/latest";

/// Public half of the release signing key (minisign, ed25519). The secret
/// half lives only in the repository secret `MINISIGN_SECRET_KEY`.
pub const PUBLIC_KEY: &str = "RWSE2jZR7ZDsOydCTZOZivDlm7+0a3fALyFTGewUjbVbWGb6V4A2CALD";

fn agent() -> &'static ureq::Agent {
    use std::sync::OnceLock;
    use std::time::Duration;
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(15)))
            .max_redirects(8)
            .user_agent(concat!("heronite-rs/", env!("CARGO_PKG_VERSION")))
            .build()
            .into()
    })
}

fn http_error(e: ureq::Error) -> anyhow::Error {
    match e {
        ureq::Error::StatusCode(c @ (403 | 429)) => {
            anyhow::anyhow!(heronite_i18n::tr!("GitHub rate limit reached (HTTP {status}), try again later", status = c))
        }
        ureq::Error::StatusCode(c) => anyhow::anyhow!("HTTP {c}"),
        e => anyhow::anyhow!("{e}"),
    }
}
