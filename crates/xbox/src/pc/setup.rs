//! Explicit, cancellable builds only. Signing in never downloads code.

use std::process::Command;
use std::time::Duration;

use anyhow::{ensure, Result};
use heronite_data::proc::{Cancel, Run};
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::xbox::pc::{client_ready, root, SIGNED_IN};
use heronite_platform::flatpak;

const INSTALL: &str = include_str!("install-xodus.sh");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Component {
    Client,
    Update,
    Wine,
}

/// Offer the keyring update before the first login attempt. The old pair
/// must still handle sign-out for a session it started.
pub fn client_setup(paths: &DataPaths) -> Option<Component> {
    if !client_ready(paths) {
        return Some(Component::Client);
    }
    let tools = paths.tools_dir();
    let dir = tools.join("xodus");
    let revision = dir.join("REVISION");
    let pinned = INSTALL.lines().find_map(|line| line.strip_prefix("client="))?;
    let absent = |path: std::path::PathBuf| path.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    let original = !dir.is_symlink()
        && revision.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() <= pinned.len() as u64 + 1)
        && std::fs::read_to_string(revision).is_ok_and(|rev| rev.trim_end_matches('\n') == pinned);
    (original && absent(root(paths).join(SIGNED_IN)) && absent(tools.join("xodus-original"))).then_some(Component::Update)
}

impl Component {
    pub fn build(self, paths: &DataPaths, cancel: &Cancel) -> Result<()> {
        let mut cmd = Command::new("bash");
        cmd.args(["-c", INSTALL, "install-xodus.sh"])
            .env("HERONITE_DATA_DIR", std::path::absolute(&paths.root)?)
            .env("CARGO_BUILD_JOBS", "2");
        cmd.args(match self {
            Self::Client => None,
            Self::Update => Some("--update"),
            Self::Wine => Some("--wine"),
        });
        let result = Run::new().no_capture().cancel(cancel).grace(Duration::from_secs(10)).run(&mut flatpak::host(cmd))?;
        ensure!(result.success(), "{}", tr!("Could not build Xodus. Check the build requirements and available disk space."));
        Ok(())
    }
}
