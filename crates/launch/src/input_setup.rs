//! Host-side InputPlumber setup. No shell fragments come from the host,
//! UI, library or network. Only the small set of pinned packages below
//! may be installed, with a separate, explicit desktop authorization.
mod access;
mod pads;
mod rule;
use crate::system_packages::{family, pretty_name, Family, SystemFacts};
pub use access::allow;
use anyhow::{bail, ensure, Result};
use heronite_data::proc::Run;
use heronite_i18n::tr;
use heronite_platform::flatpak;
pub use pads::PadRule;
pub use rule::JoyConPair;
use std::{process::Command, time::Duration};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub system: String,
    pub installed: bool,
    pub enabled: bool,
    /// The controllers that work without Heronite open.
    pub pads: Vec<PadRule>,
    /// Configurations of other rules that do the same.
    pub others: Vec<String>,
    pub joycons: bool,
    pub can_configure: bool,
    pub source: &'static str,
    pub reboot: bool,
    script: Option<String>,
}
impl Plan {
    pub fn automatic(&self) -> bool {
        self.script.is_some()
    }
    /// The rule of the controller with this "vendor:product".
    pub fn pad(&self, ids: &str) -> Option<&PadRule> {
        self.pads.iter().find(|p| p.ids == ids)
    }
    pub fn install(&self) -> Result<()> {
        let Some(script) = &self.script else { bail!("InputPlumber") };
        authorize(script)?;
        if !self.reboot {
            ensure!(heronite_input::inspect()?.is_some(), "InputPlumber: systemctl status inputplumber.service");
        }
        Ok(())
    }
}

/// InputPlumber takes this controller over by itself from now on.
pub fn adopt(ids: &str, output: &str) -> Result<()> {
    pads::adopt(ids, output)
}
pub fn forget(ids: &str) -> Result<()> {
    pads::forget(ids)
}

fn host(args: &[&str]) -> String {
    let mut cmd = Command::new(args[0]);
    cmd.args(&args[1..]);
    Run::new().timeout(Duration::from_secs(4)).run(&mut flatpak::host(cmd)).map(|o| o.stdout_text().trim().to_owned()).unwrap_or_default()
}
pub fn detect() -> Plan {
    let facts = SystemFacts {
        os_release: host(&["cat", "/etc/os-release"]),
        image_based: host(&["sh", "-c", "test -e /run/ostree-booted && echo yes"]) == "yes",
        ..Default::default()
    };
    let enabled = host(&["systemctl", "is-enabled", "inputplumber.service"]);
    let installed = !matches!(enabled.as_str(), "" | "not-found")
        || host(&["systemctl", "show", "inputplumber.service", "-p", "LoadState", "--value"]) == "loaded";
    let pkexec = host(&["sh", "-c", "test -x /usr/bin/pkexec && test -d /run/systemd/system && echo yes"]) == "yes";
    let mut plan = plan(family(&facts), std::env::consts::ARCH, installed);
    plan.system = pretty_name(&facts.os_release).unwrap_or_else(|| "Linux".into());
    plan.enabled = matches!(enabled.as_str(), "enabled" | "static" | "generated");
    if plan.source.ends_with(".deb") || plan.source.ends_with(".rpm") {
        // The upstream binaries link against GLIBC_2.39 on both architectures.
        // Check the host, especially when running in a Flatpak runtime.
        if !compatible_libc(&host(&["getconf", "GNU_LIBC_VERSION"])) {
            plan.script = None;
            plan.source = "InputPlumber 0.86.1 · glibc ≥ 2.39";
        }
    }
    if !pkexec {
        plan.script = None;
    }
    plan.can_configure = pkexec && installed && family(&facts) != Family::Nix;
    if installed {
        plan.pads = pads::installed();
        plan.others = pads::others();
        plan.joycons = JoyConPair.present();
    }
    plan
}

fn compatible_libc(version: &str) -> bool {
    let Some((major, minor)) = version.strip_prefix("glibc ").and_then(|v| v.split_once('.')) else {
        return false;
    };
    major.parse::<u32>().ok().zip(minor.parse::<u32>().ok()).is_some_and(|v| v >= (2, 39))
}

const ENABLE: &str = "systemctl daemon-reload
systemctl enable --now inputplumber.service
systemctl is-active --quiet inputplumber.service";
fn plan(os: Family, arch: &str, installed: bool) -> Plan {
    let mut p = Plan {
        pads: vec![],
        others: vec![],
        joycons: false,
        can_configure: false,
        system: String::new(),
        installed,
        enabled: false,
        source: "systemd",
        reboot: false,
        script: None,
    };
    let mut script = String::from("export PATH=/usr/sbin:/usr/bin:/sbin:/bin\n");
    if os == Family::Nix {
        p.source = "services.inputplumber.enable = true;";
        return p;
    }
    if !installed {
        match os {
            Family::Arch => {
                p.source = "pacman · inputplumber";
                script.push_str("pacman -S --needed --noconfirm inputplumber\n");
            }
            Family::Debian | Family::Fedora | Family::Suse | Family::Atomic => {
                let (file, hash) = match (os == Family::Debian, arch) {
                    (true, "x86_64") => {
                        ("inputplumber_0.86.1-1_amd64.deb", "2a137eabeb5c105d4d4b5eb647f52a6b44284fcd5fbb765cda639c91c952a34c")
                    }
                    (true, "aarch64") => {
                        ("inputplumber_0.86.1-1_arm64.deb", "ebaa403cde70f71b57d11787822219ea48ee3a02d56b4776246471cf5bb0c159")
                    }
                    (false, "x86_64") => {
                        ("inputplumber-0.86.1-1.x86_64.rpm", "08961917910a1469de7b6984524e90b28c4502274bdcaffac53f43d8c38524c8")
                    }
                    (false, "aarch64") => {
                        ("inputplumber-0.86.1-1.aarch64.rpm", "d7cdea5466d175ea9979eb1e91d62b2653d4e7254194ae1826aa453879241c8a")
                    }
                    _ => return p,
                };
                p.source = file;
                p.reboot = os == Family::Atomic;
                let install = match os {
                    Family::Debian => "apt-get install --no-remove -y",
                    Family::Fedora => "dnf install -y",
                    Family::Suse => "zypper --non-interactive install",
                    _ => "rpm-ostree install",
                };
                script.push_str(&format!(
                    r#"dir=$(mktemp -d /var/tmp/heronite-input.XXXXXXXX)
trap 'rm -rf -- "$dir"' EXIT
cd "$dir"
url=https://github.com/ShadowBlip/InputPlumber/releases/download/v0.86.1/{file}
if command -v curl >/dev/null; then
    curl -q --fail --location --proto '=https' --max-time 120 --output {file} "$url"
else
    wget --no-config --https-only --timeout=120 -O {file} "$url"
fi
echo '{hash}  {file}' | sha256sum -c -
{install} "$dir/{file}"
"#
                ));
            }
            _ => {
                p.source = "InputPlumber";
                return p;
            }
        }
    }
    if !p.reboot {
        script.push_str(ENABLE);
    }
    p.script = Some(script);
    p
}

fn authorize(script: &str) -> Result<()> {
    let mut cmd = Command::new("/usr/bin/pkexec");
    cmd.args(["/bin/sh", "-ec", script]);
    let result = Run::new().timeout(Duration::from_secs(600)).run(&mut flatpak::host(cmd))?;
    if matches!(result.code, Some(126 | 127)) {
        bail!("{}", tr!("Cancelled"))
    }
    ensure!(result.success(), "InputPlumber: {}", result.stderr_text().trim().chars().take(500).collect::<String>());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_binaries_require_recent_glibc() {
        assert!(compatible_libc("glibc 2.39"));
        assert!(compatible_libc("glibc 2.41"));
        assert!(!compatible_libc("glibc 2.9"));
        assert!(!compatible_libc("glibc 2.38"));
        assert!(!compatible_libc(""));
    }
    #[test]
    fn package_verification_precedes_installation_and_activation() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path();
        let trace = bin.join("trace");
        // Only these utilities and our fake host commands are on PATH.
        for name in ["sha256sum", "mktemp", "rm"] {
            symlink(format!("/usr/bin/{name}"), bin.join(name)).unwrap();
        }
        for name in ["curl", "apt-get", "dnf", "zypper", "rpm-ostree", "systemctl"] {
            let file = bin.join(name);
            let body = if name == "curl" {
                r#"while [ "$1" != "--output" ]; do shift; done
printf abc > "$2""#
            } else {
                r#"echo "${0##*/} $1" >> "$TRACE""#
            };
            std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for (os, cmd) in [(Family::Debian, "apt-get"), (Family::Fedora, "dnf"), (Family::Suse, "zypper"), (Family::Atomic, "rpm-ostree")] {
            let script = plan(os, "x86_64", false).script.unwrap();
            let script = script.split_once('\n').unwrap().1.replace("/var/tmp/", &format!("{}/", bin.display()));
            let run = |s: &str| {
                Command::new("/bin/sh")
                    .env_clear()
                    .env("PATH", bin)
                    .env("TRACE", &trace)
                    .args(["-ec", s])
                    .output()
                    .unwrap()
                    .status
                    .success()
            };
            assert!(!run(&script));
            assert!(!trace.exists());
            let hash = script.split("echo '").nth(1).unwrap().split_whitespace().next().unwrap();
            assert!(run(&script.replace(hash, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")));
            let calls = std::fs::read_to_string(&trace).unwrap();
            assert!(calls.starts_with(cmd));
            assert_eq!(calls.contains("systemctl enable"), os != Family::Atomic);
            std::fs::remove_file(&trace).unwrap();
        }
    }
    #[test]
    fn only_verified_packages_and_no_reinstall() {
        for os in [Family::Debian, Family::Fedora, Family::Suse, Family::Atomic] {
            for arch in ["x86_64", "aarch64"] {
                let p = plan(os, arch, false);
                let script = p.script.unwrap();
                assert!(script.contains("sha256sum -c -"));
                assert_eq!(script.contains(ENABLE), os != Family::Atomic);
                assert!(script.contains(p.source));
                assert!(Command::new("sh").args(["-n", "-c", &script]).status().unwrap().success());
            }
        }
        assert!(!plan(Family::SteamOs, "x86_64", false).automatic());
        assert!(!plan(Family::Debian, "arm", false).automatic());
        assert!(plan(Family::Arch, "x86_64", false).script.unwrap().contains("pacman"));
        assert!(!plan(Family::Arch, "x86_64", true).script.unwrap().contains("pacman"));
    }
}
