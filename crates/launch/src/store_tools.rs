//! The command-line tools behind the stores: `legendary` (Epic), `gogdl` (GOG downloads, cloud
//! saves), `nile` (Amazon Games login, library and downloads) and `comet` (GOG Galaxy's service for
//! GOG games' achievements, see [`crate::galaxy`]).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use heronite_data::DataPaths;

use crate::legendary_install::install_binary;
use crate::net::{Cancel, Net};
use crate::nixos::MARKER as NIXOS_MARKER;
use crate::plan::PlanContext;
use crate::probe::Probe;

/// One downloadable tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreTool {
    /// Binary name in `<data>/tools/bin` (plus `.exe` on Windows) and on `PATH`.
    pub name: &'static str,
    /// Variable that overrides everything (tests, fake tools).
    pub env: &'static str,
    /// Key of the global settings (`config.json` `defaultSettings`) holding a user-picked binary.
    pub setting: &'static str,
    repo: &'static str,
    version: &'static str,
    on_path: bool,
    assets: &'static [(&'static str, &'static str, &'static str, &'static str)],
}

/// Epic's client.
pub const LEGENDARY: StoreTool = StoreTool {
    name: "legendary",
    env: "HERONITE_LEGENDARY_BIN",
    setting: "altLegendaryBin",
    repo: "legendary-gl/legendary",
    version: "0.21.1",
    on_path: true,
    assets: &[
        ("linux", "x86_64", "legendary_linux_x64", "dbed33bbe96031e65858233e4badf0a1d401bb6cb0cc995d1237cf3a0c826a45"),
        ("linux", "aarch64", "legendary_linux_arm64", "e901cb52ada10d5cef6ffb2a0985099958124457bfb455a571023d1e042143d9"),
        ("windows", "x86_64", "legendary_windows_x64.exe", "6be77857dc0a6dd33ea7442ce8b5291944ec6da53757f81ca95b57ce794baf5b"),
        ("windows", "aarch64", "legendary_windows_arm64.exe", "5ca178d75713cb92ee24daa5df1905c75f05b8b403383669ca7aa32a5809fba3"),
    ],
};

/// GOG's downloader (on Linux a Python zipapp: it needs `python3`).
pub const GOGDL: StoreTool = StoreTool {
    name: "gogdl",
    env: "HERONITE_GOGDL_BIN",
    setting: "altGogdlBin",
    repo: "Heroic-Games-Launcher/heroic-gogdl",
    version: "v1.3.0",
    on_path: true,
    assets: &[
        ("linux", "x86_64", "gogdl_linux_x86_64", "cba013d42767c808237c437335ab1d56f58405d07e8f37b3324d264ea5c49655"),
        ("linux", "aarch64", "gogdl_linux_arm64", "c49e1519146523ec94f33e2d21eedcc9a167004d7da218621e6d5fb84a7a0f4c"),
        ("windows", "x86_64", "gogdl_windows_x86_64.exe", "69ea54467371803f681d6c39805992e3a4b8ddccb44ac8a1de7b1e3c80deaeec"),
        ("windows", "aarch64", "gogdl_windows_arm64.exe", "a3dbb818530d21caad40f56136d3520966c151c7b205dd835bdbd53b63467e73"),
    ],
};

/// The Amazon Games client.
pub const NILE: StoreTool = StoreTool {
    name: "nile",
    env: "HERONITE_NILE_BIN",
    setting: "altNileBin",
    repo: "imLinguin/nile",
    version: "v1.2.0",
    on_path: true,
    assets: &[
        ("linux", "x86_64", "nile_linux_x86_64", "d73519514df9d52c50c6feec629373cc3a0d9504e087b6c7372a8ca8a95e7bfe"),
        ("linux", "aarch64", "nile_linux_arm64", "197859c629c47e4e4d7ed1d2a290b7bef1e778f891ff8ca42ba65dbb020ba751"),
        ("windows", "x86_64", "nile_windows_x86_64.exe", "6531790c59f78cea4a8743bf0582d5afda7fb887f5c143391d7339ad0f42ab88"),
        // No Arm build: Windows on Arm runs x64 programs.
        ("windows", "aarch64", "nile_windows_x86_64.exe", "6531790c59f78cea4a8743bf0582d5afda7fb887f5c143391d7339ad0f42ab88"),
    ],
};

/// GOG Galaxy's communication service, open source (a Rust program).
pub const COMET: StoreTool = StoreTool {
    name: "comet",
    env: "HERONITE_COMET_BIN",
    setting: "altCometBin",
    repo: "imLinguin/comet",
    version: "v0.4.1",
    on_path: false,
    assets: &[
        ("linux", "x86_64", "comet-x86_64-unknown-linux-gnu", "868dd0b510f2c1c63a524b8e0466dd92bb2aecdb697217a690bf9effd04d3a5a"),
        ("linux", "aarch64", "comet-aarch64-unknown-linux-gnu", "33c52a7f4747e4e3340b1de955683679e33d01ba1a4fd2f9d79d7eb4dc229fc8"),
        ("windows", "x86_64", "comet-x86_64-pc-windows-msvc.exe", "35c8b1a7d82b9a03839bca9238ed1e68d1c2718ebeb1a0530b26c5f89885b876"),
        ("windows", "aarch64", "comet-aarch64-pc-windows-msvc.exe", "ef57dda0f5f1513a0b9f068818f58f8c29528b46d5290ad01f6260af30e04127"),
    ],
};

/// Why `bin` cannot start here, when what starts it is missing: the Linux builds of legendary and
/// gogdl are Python zipapps (`#!/usr/bin/env python3`), nile's a program for the usual Linux loader
/// (`/lib64/ld-linux-x86-64.so.2`), which NixOS has only with nix-ld.
pub(crate) fn missing_runtime(name: &str, bin: &str, probe: &dyn Probe) -> Option<String> {
    let head = probe.read_head(bin, 4096)?;
    let nixos = probe.exists(NIXOS_MARKER);
    if head.starts_with(b"#!") {
        let program = &missing_interpreter(&head, probe)?;
        let python = program.rsplit('/').next().unwrap_or(program).starts_with("python");
        let needs = if python { format!("{program} (Python 3)") } else { program.to_string() };
        let fix = if nixos {
            format!("add python3 to your NixOS packages, or install {name} from nixpkgs")
        } else {
            format!("install Python 3 from your system's packages, or {name} itself")
        };
        return Some(format!("{name} needs {needs}, which is not installed: {fix}"));
    }
    if head.starts_with(b"\x7fELF") {
        let interp = elf_interpreter(&head)?;
        if probe.exists(&interp) {
            return None;
        }
        let fix = if nixos {
            format!("enable programs.nix-ld in your NixOS configuration, or install {name} from nixpkgs")
        } else {
            format!("install {name} from your system's packages")
        };
        return Some(format!("{name} is a program for the usual Linux systems and needs {interp}, which this system does not have: {fix}"));
    }
    None
}

/// The program a script (its first bytes) starts with, when it is not here.
pub(crate) fn missing_interpreter(head: &[u8], probe: &dyn Probe) -> Option<String> {
    let line = head.strip_prefix(b"#!")?;
    let line = String::from_utf8_lossy(line.split(|&b| b == b'\n').next().unwrap_or_default()).into_owned();
    let mut words = line.split_whitespace();
    let first = words.next()?;
    let program = if first.ends_with("/env") { words.find(|w| !w.starts_with('-'))? } else { first };
    let found = if program.contains('/') { probe.exists(program) } else { probe.which(program).is_some() };
    (!found).then(|| program.to_string())
}

pub(crate) fn elf_interpreter(head: &[u8]) -> Option<String> {
    let at = head.windows(8).position(|w| w == b"ld-linux")?;
    let start = head[..at].iter().rposition(|&b| b == 0).map_or(0, |i| i + 1);
    let end = head[at..].iter().position(|&b| b == 0).map_or(head.len(), |i| at + i);
    let path = std::str::from_utf8(&head[start..end]).ok()?;
    path.starts_with('/').then(|| path.to_string())
}

fn busy(tool: &StoreTool) -> &'static Mutex<()> {
    static BUSY: [Mutex<()>; 4] = [Mutex::new(()), Mutex::new(()), Mutex::new(()), Mutex::new(())];
    let i = [LEGENDARY.name, GOGDL.name, NILE.name, COMET.name].iter().position(|n| *n == tool.name).unwrap_or(0);
    &BUSY[i]
}

impl StoreTool {
    pub const fn version(&self) -> &'static str {
        self.version
    }

    /// Where a downloaded copy lives: `<data>/tools/bin/<name>` (`.exe` on Windows).
    pub fn data_bin(&self, paths: &DataPaths) -> PathBuf {
        paths.tools_dir().join("bin").join(format!("{}{}", self.name, std::env::consts::EXE_SUFFIX))
    }

    /// Release asset for this system and CPU, `None` where the tool has no build.
    pub fn asset_name(&self) -> Option<&'static str> {
        self.asset_for(std::env::consts::OS, std::env::consts::ARCH)
    }

    /// Release asset for a system and CPU (`std::env::consts` names).
    pub fn asset_for(&self, os: &str, arch: &str) -> Option<&'static str> {
        self.assets.iter().find(|(o, a, _, _)| *o == os && *a == arch).map(|(_, _, file, _)| *file)
    }

    fn pinned_sha256(&self) -> Option<&'static str> {
        let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
        self.assets.iter().find(|(o, a, _, _)| *o == os && *a == arch).map(|(_, _, _, sha)| *sha)
    }

    fn is_pinned_release(&self, bin: &Path) -> bool {
        self.pinned_sha256().is_some_and(|pin| crate::legendary_install::sha256_of(bin).is_ok_and(|sum| sum == pin))
    }

    pub fn download_url(&self, asset: &str) -> String {
        format!("https://github.com/{}/releases/download/{}/{asset}", self.repo, self.version)
    }

    /// Where the binary may live, in priority order (`HERONITE_*_BIN` overrides all, then the
    /// settings, then the data folder's copy).
    pub fn candidates(&self, ctx: &PlanContext, probe: &dyn Probe) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(p) = probe.env_var(self.env).filter(|s| !s.is_empty()) {
            out.push(p);
        }
        if let Some(p) = ctx.global.string(self.setting) {
            out.push(p);
        }
        out.push(self.data_bin(&ctx.paths).to_string_lossy().into_owned());
        out
    }

    /// First existing candidate, else the tool on `PATH` (`<name>.exe` on Windows).
    pub fn find(&self, ctx: &PlanContext, probe: &dyn Probe) -> Option<String> {
        let mut candidates = self.candidates(ctx, probe);
        let which = || if self.on_path { probe.which(self.name) } else { None };
        if probe.exists(NIXOS_MARKER) {
            if let Some(on_path) = which() {
                candidates.insert(candidates.len() - 1, on_path);
            }
        }
        candidates.into_iter().find(|p| probe.exists(p)).or_else(which)
    }

    /// The binary to run: an existing one, else a fresh download into the data folder.
    pub fn ensure(&self, paths: &DataPaths, probe: &dyn Probe, net: &dyn Net, cancel: Cancel) -> Result<PathBuf, String> {
        let _guard = busy(self).lock().unwrap_or_else(|e| e.into_inner());
        let target = self.data_bin(paths);
        let mut stale = false;
        if let Some(found) = self.find(&PlanContext::load(paths), probe) {
            // Where nothing is pinned, nothing was downloaded: a copy there was put by hand.
            stale = Path::new(&found) == target && self.pinned_sha256().is_some() && !self.is_pinned_release(&target);
            if !stale {
                if let Some(why) = missing_runtime(self.name, &found, probe) {
                    return Err(why);
                }
                return Ok(PathBuf::from(found));
            }
        }
        let asset = self
            .asset_name()
            .ok_or_else(|| format!("{} has no build for {} {}", self.name, std::env::consts::OS, std::env::consts::ARCH))?;
        if !net.is_online() {
            // A tool on `PATH` is the user's: it works without the internet.
            let on_path = stale.then(|| if self.on_path { probe.which(self.name) } else { None }).flatten();
            if let Some(on_path) = on_path.filter(|p| Path::new(p) != target) {
                if let Some(why) = missing_runtime(self.name, &on_path, probe) {
                    return Err(why);
                }
                return Ok(PathBuf::from(on_path));
            }
            if stale {
                return Err(format!(
                    "the {} in Heronite's data folder is not the release Heronite expects, and there is no internet connection to download it again",
                    self.name
                ));
            }
            return Err(format!("{} is not installed and there is no internet connection", self.name));
        }
        if stale {
            log::warn!("{} is not the pinned {} {}: downloading it again", target.display(), self.name, self.version);
        }
        let sha256 = self.pinned_sha256().ok_or_else(|| format!("{} has no pinned build for this system", self.name))?;
        install_binary(self.name, &self.download_url(asset), sha256, &target, net, cancel)?;
        log::info!("{} {} downloaded to {}", self.name, self.version, target.display());
        Ok(target)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::net::FakeNet;
    use crate::probe::FakeProbe;

    pub(crate) fn pinned_to(tool: StoreTool, body: &[u8]) -> StoreTool {
        use sha2::{Digest, Sha256};
        let sha: String = Sha256::digest(body).iter().map(|b| format!("{b:02x}")).collect();
        let asset = (std::env::consts::OS, std::env::consts::ARCH, tool.asset_name().unwrap(), &*Box::leak(sha.into_boxed_str()));
        StoreTool { assets: Box::leak(Box::new([asset])), ..tool }
    }

    pub(crate) fn fake_bin(ok: bool) -> Vec<u8> {
        if ok {
            std::fs::read(heronite_data::testing::fake_tool_program()).unwrap()
        } else {
            b"not a program\n".to_vec()
        }
    }

    #[test]
    fn every_build_is_pinned_with_a_sha256() {
        for tool in [LEGENDARY, GOGDL, NILE, COMET] {
            for (os, arch, file, sha) in tool.assets {
                let hex = sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
                assert!(hex, "{} {os} {arch} {file}: {sha}", tool.name);
            }
        }
        assert_eq!(NILE.assets[2].3, NILE.assets[3].3);
    }

    #[test]
    fn the_override_and_path_come_first() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("heronite"));
        let ctx = PlanContext::load(&paths);
        let probe = FakeProbe::default().with_env("HERONITE_NILE_BIN", "/opt/nile").with_path("/opt/nile");
        assert_eq!(NILE.find(&ctx, &probe).as_deref(), Some("/opt/nile"));
        let probe = FakeProbe::default().with_bin("gogdl", "/usr/bin/gogdl");
        assert_eq!(GOGDL.find(&ctx, &probe).as_deref(), Some("/usr/bin/gogdl"));
        assert_eq!(GOGDL.find(&ctx, &FakeProbe::default()), None);
        let probe = FakeProbe::default().with_bin("comet", "/usr/bin/comet").with_path(NIXOS_MARKER);
        assert_eq!(COMET.find(&ctx, &probe), None);
    }

    #[test]
    fn a_broken_download_is_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("heronite"));
        let tool = pinned_to(GOGDL, &fake_bin(false));
        let url = tool.download_url(tool.asset_name().unwrap());
        let net = FakeNet::online().with_file(&url, fake_bin(false));
        let err = tool.ensure(&paths, &FakeProbe::default(), &net, &|| false).unwrap_err();
        assert!(err.contains("gogdl does not run"), "{err}");
        assert!(!tool.data_bin(&paths).exists());
        assert!(FakeNet::offline().requests().is_empty());
        let err = NILE.ensure(&paths, &FakeProbe::default(), &FakeNet::offline(), &|| false).unwrap_err();
        assert!(err.contains("no internet"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn a_download_that_is_not_the_pinned_release_never_runs() {
        for tool in [LEGENDARY, GOGDL, NILE, COMET] {
            let dir = tempfile::tempdir().unwrap();
            let paths = DataPaths::at(dir.path().join("heronite"));
            let ran = dir.path().join("ran");
            let script = format!("#!/bin/sh\ntouch '{}'\n", ran.display());
            let net = FakeNet::online().with_file(&tool.download_url(tool.asset_name().unwrap()), script.into_bytes());
            let err = tool.ensure(&paths, &FakeProbe::default(), &net, &|| false).unwrap_err();
            assert!(!ran.exists(), "{} ran a download that is not the pinned release", tool.name);
            assert!(err.contains("not the expected file"), "{err}");
            assert!(!tool.data_bin(&paths).exists());
            assert!(!crate::legendary_install::part_file(&tool.data_bin(&paths)).exists());
        }
    }
}
