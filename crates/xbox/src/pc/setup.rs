//! Explicit, cancellable builds only. Signing in never downloads code.

use std::process::Command;
use std::time::Duration;

use anyhow::{ensure, Result};
use heronite_data::proc::{Cancel, Run};
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_platform::flatpak;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Component {
    Client,
    Wine,
}

impl Component {
    pub fn build(self, paths: &DataPaths, cancel: &Cancel) -> Result<()> {
        let mut cmd = Command::new("bash");
        cmd.args(["-c", include_str!("install-xodus.sh"), "install-xodus.sh"])
            .env("HERONITE_DATA_DIR", std::path::absolute(&paths.root)?)
            .env("CARGO_BUILD_JOBS", "2");
        if self == Self::Wine {
            cmd.arg("--wine");
        }
        let result = Run::new().no_capture().cancel(cancel).grace(Duration::from_secs(10)).run(&mut flatpak::host(cmd))?;
        ensure!(result.success(), "{}", tr!("Could not build Xodus. Check the build requirements and available disk space."));
        Ok(())
    }
}
