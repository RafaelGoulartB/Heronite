use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use heronite_data::DataPaths;

use crate::options::WRAP_NAME;

/// The variables match what the scripts get when this app launches a game (`HEROIC_GAME_SCRIPT_TYPE` & co.); Steam adds `SteamAppId`.
const SCRIPT: &str = r#"#!/bin/sh
# Written by Heronite. Runs a Steam game's scripts around it:
#   heronite-steam-wrap [--before SCRIPT] [--after SCRIPT] -- COMMAND...
before=
after=
while [ "$#" -gt 0 ]; do
  case "$1" in
    --before) before=$2; shift 2 ;;
    --after) after=$2; shift 2 ;;
    --) shift; break ;;
    *) break ;;
  esac
done
run_script() {
  HEROIC_GAME_SCRIPT_TYPE=$1 HERONITE_GAME_SCRIPT_TYPE=$1 HEROIC_GAME_RUNNER=steam HERONITE_GAME_RUNNER=steam "$2"
}
[ -n "$before" ] && run_script before "$before"
"$@"
status=$?
[ -n "$after" ] && run_script after "$after"
exit $status
"#;

/// `<data>/tools/bin/heronite-steam-wrap`; for a Steam in a sandbox, which does not see Heronite's
/// folder, a copy in the sandbox's home ([`crate::Snapshot::sandbox`]).
pub fn path(paths: &DataPaths, sandbox: Option<&Path>) -> PathBuf {
    match sandbox {
        Some(home) => home.join(".local/share/heronite").join(WRAP_NAME),
        None => paths.tools_dir().join("bin").join(WRAP_NAME),
    }
}

/// Writes the script when it is missing or out of date.
pub fn install(paths: &DataPaths, sandbox: Option<&Path>) -> io::Result<PathBuf> {
    let file = path(paths, sandbox);
    if fs::read_to_string(&file).is_ok_and(|t| t == SCRIPT) {
        return Ok(file);
    }
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    heronite_data::temps::write_atomic(&file, SCRIPT.as_bytes(), Some(0o755))?;
    Ok(file)
}

// The scripts are shell scripts.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn runs_the_scripts_around_the_command_and_keeps_its_status() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let wrap = install(&paths, None).unwrap();
        let log = dir.path().join("log");
        let script = |name: &str| {
            let f = dir.path().join(name);
            fs::write(&f, format!("#!/bin/sh\necho \"{name} $HERONITE_GAME_SCRIPT_TYPE\" >> '{}'\n", log.display())).unwrap();
            Command::new("chmod").arg("+x").arg(&f).status().unwrap();
            f
        };
        let (before, after) = (script("b.sh"), script("a.sh"));
        let status = Command::new(&wrap)
            .args(["--before".as_ref(), before.as_os_str(), "--after".as_ref(), after.as_os_str(), "--".as_ref()])
            .args(["sh", "-c", &format!("echo game >> '{}'; exit 3", log.display())])
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(3));
        assert_eq!(fs::read_to_string(&log).unwrap(), "b.sh before\ngame\na.sh after\n");
        let modified = fs::metadata(&wrap).unwrap().modified().unwrap();
        install(&paths, None).unwrap();
        assert_eq!(fs::metadata(&wrap).unwrap().modified().unwrap(), modified);

        let home = dir.path().join(".var/app/com.valvesoftware.Steam");
        let copy = install(&paths, Some(&home)).unwrap();
        assert!(copy.starts_with(&home));
        assert_eq!(fs::read(&copy).unwrap(), fs::read(&wrap).unwrap());
    }
}
