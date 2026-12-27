//! InputPlumber pairs devices only through a rule file.
//! Only remove files identical to the one shipped by Heronite.
use super::{authorize, host};
use anyhow::Result;

const PATH: &str = "/etc/inputplumber/devices.d/58-heronite-joycon2.yaml";
const YAML: &str = include_str!("joycon2.yaml");

/// The two halves of a pair of Joy-Con 2 as a single controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JoyConPair;

impl JoyConPair {
    /// The left and right halves, as "vendor:product".
    pub const HALVES: [&str; 2] = ["057e:2067", "057e:2066"];
    pub(super) fn present(self) -> bool {
        host(&["cat", PATH]) == YAML.trim()
    }
    fn script(self, on: bool) -> String {
        let change = if on {
            "chmod 644 \"$tmp\"\nln -T \"$tmp\" \"$dst\""
        } else {
            "test ! -L \"$dst\" && cmp -s \"$tmp\" \"$dst\" && rm -- \"$dst\""
        };
        format!(
            r#"export PATH=/usr/sbin:/usr/bin:/sbin:/bin
dst={PATH}
mkdir -p /etc/inputplumber/devices.d
tmp=$(mktemp /etc/inputplumber/devices.d/.heronite-XXXXXXXX)
trap 'rm -f -- "$tmp"' EXIT
cat >"$tmp" <<'HERONITE_RULE'
{YAML}HERONITE_RULE
{change}
"#
        )
    }
    pub fn configure(self, on: bool) -> Result<()> {
        authorize(&self.script(on))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};
    #[test]
    fn rules_never_replace_or_remove_custom_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_str().unwrap();
        let run = |on| {
            Command::new("/bin/sh")
                .args(["-ec", &JoyConPair.script(on).replace("/etc/inputplumber/devices.d", dir)])
                .output()
                .unwrap()
                .status
                .success()
        };
        let path = PATH.replace("/etc/inputplumber/devices.d", dir);
        assert!(run(true));
        assert_eq!(fs::read_to_string(&path).unwrap(), YAML);
        assert!(run(false));
        fs::write(&path, "custom").unwrap();
        assert!(!run(true));
        assert!(!run(false));
        assert_eq!(fs::read_to_string(&path).unwrap(), "custom");
    }
}
