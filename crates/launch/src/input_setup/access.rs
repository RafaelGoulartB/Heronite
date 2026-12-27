//! Loading a profile is an administrator's action in InputPlumber. Its package
//! opens it to the `wheel` group only, which Debian and Ubuntu do not use.
use super::authorize;
use anyhow::Result;

const DIR: &str = "/etc/polkit-1/rules.d";
const MARK: &str = "// Managed by Heronite";
const ACTIONS: &[&str] = &[
    "org.shadowblip.Input.CompositeDevice.LoadProfileFromYaml",
    "org.shadowblip.Input.CompositeDevice.SetTargetDevices",
    "org.shadowblip.Input.CompositeDevice.Stop",
    "org.shadowblip.InputPlumber.SetGamepadOrder",
    "org.shadowblip.InputPlumber.SetManageAllDevices",
    "org.shadowblip.Output.ForceFeedback.Rumble",
    "org.shadowblip.Output.ForceFeedback.Stop",
];

/// The user who gave the password (`PKEXEC_UID`), at this computer, for what
/// Heronite calls and nothing else.
fn script() -> String {
    let actions = ACTIONS.iter().map(|a| format!("\"{a}\"")).collect::<Vec<_>>().join(", ");
    format!(
        r#"export PATH=/usr/sbin:/usr/bin:/sbin:/bin
user=$(id -nu "$PKEXEC_UID")
case "$user" in ''|root|*[!A-Za-z0-9._-]*) exit 1;; esac
dst={DIR}/49-heronite-inputplumber-$PKEXEC_UID.rules
mkdir -p {DIR}
test ! -L "$dst"
if test -e "$dst"; then grep -q '^{MARK}' "$dst"; fi
tmp=$(mktemp {DIR}/.heronite-XXXXXXXX)
trap 'rm -f -- "$tmp"' EXIT
cat >"$tmp" <<HERONITE_RULE
{MARK}: controller profiles change without a password.
polkit.addRule(function(action, subject) {{
  if (subject.user == "$user" && subject.local && subject.active && [{actions}].indexOf(action.id) >= 0) {{
    return polkit.Result.YES;
  }}
}});
HERONITE_RULE
chmod 644 "$tmp"
mv -f -T -- "$tmp" "$dst"
"#
    )
}

pub fn allow() -> Result<()> {
    authorize(&script())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn names_one_user_and_only_these_actions() {
        let temp = tempfile::tempdir().unwrap();
        let run = |uid: &str| {
            let script = script().replace(DIR, temp.path().to_str().unwrap());
            Command::new("/bin/sh").env("PKEXEC_UID", uid).args(["-ec", &script]).output().unwrap().status.success()
        };
        assert!(!run("0"));
        assert!(!run(""));
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
        // SAFETY: always succeeds.
        let uid = unsafe { libc::getuid() };
        if uid == 0 {
            return;
        }
        assert!(run(&uid.to_string()));
        let file = temp.path().join(format!("49-heronite-inputplumber-{uid}.rules"));
        let rule = std::fs::read_to_string(&file).unwrap();
        assert!(rule.contains("subject.user == \"") && !rule.contains("$user"));
        assert_eq!(rule.matches("org.shadowblip.").count(), ACTIONS.len());
        assert!(!rule.contains("SendKey"));
        assert!(run(&uid.to_string()));
        std::fs::write(&file, "custom").unwrap();
        assert!(!run(&uid.to_string()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "custom");
    }
}
