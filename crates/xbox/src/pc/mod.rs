//! Xbox PC on Linux. Only Xodus handles Microsoft credentials. Its output
//! can contain account details, so retain only the outcome of each command.

mod catalog;
mod install;
mod library;
mod setup;

use std::fs;
use std::sync::RwLock;
use std::time::Duration;

use anyhow::{anyhow, ensure, Result};
use heronite_data::proc::{Run, RunOutput};
use heronite_data::{temps, DataPaths};
use heronite_i18n::tr;
use heronite_launch::xbox::pc::{client, root, SIGNED_IN};
use heronite_platform::flatpak;

pub use catalog::{game_pass, store_games, Product};
pub use heronite_launch::xbox::pc::client_ready;
pub use install::{forget, install, uninstall};
pub use library::{add, download_bytes, restore, sync};
pub use setup::{client_setup, Component};

// A long-running transfer must keep the account it started with.
static SESSION: RwLock<()> = RwLock::new(());

fn busy() -> anyhow::Error {
    anyhow!(tr!("Wait for the Xbox operation to finish."))
}

/// The CLI has one session and no status command. Remember a successful
/// login without accessing its keyring or contacting Microsoft on startup.
pub fn signed_in(paths: &DataPaths) -> bool {
    root(paths).join(SIGNED_IN).symlink_metadata().is_ok_and(|m| m.is_file())
}

pub fn gamertag(paths: &DataPaths) -> Option<String> {
    signed_in(paths).then(String::new)
}

fn checked(result: &RunOutput, error: &str) -> Result<()> {
    ensure!(result.code != Some(127), "{} · WebKitGTK 4.1, GTK 3, libsoup 3, D-Bus", tr!("Linux libraries are missing"));
    ensure!(result.success(), "{error}");
    Ok(())
}

fn account(paths: &DataPaths, login: bool) -> Result<()> {
    let mut cmd = client(paths)?;
    cmd.arg(if login { "login" } else { "logout" });
    let mut cancelled = false;
    let mut keyring = false;
    let mut fault = false;
    let mut login_panic = false;
    let mut empty_token = false;
    let mut status = |line: &str| {
        // Closing the window is a successful process exit in upstream Xodus.
        cancelled |= line.trim() == "Didn't log in";
        fault |= line.contains("User token exchange returned a fault");
        keyring |= line.contains("Unable to initialize credentials") || line.contains("Failed to init keychain");
        // The pinned CLI unwraps get_device_sts_token before opening WebKit.
        // A truncated HTTP response elsewhere is a different failure.
        login_panic |= line.contains("panicked at crates/xodus-cli/src/commands/login.rs:14:");
        empty_token |= line.contains(r#"Serde(Error("EOF while parsing a value", line: 1, column: 0))"#);
    };
    let result = Run::new()
        .timeout(Duration::from_secs(if login { 600 } else { 30 }))
        .on_line(&mut status)
        .no_capture()
        .run(&mut flatpak::host(cmd))?;
    ensure!(!keyring, "{}", tr!("Xodus could not open the system keyring."));
    if login && login_panic && empty_token && result.code == Some(101) {
        return Err(anyhow!(tr!("Xodus read an empty sign-in token from the system keyring.")));
    }
    ensure!(!fault, "{}", tr!("Xbox sign-in failed. Try again."));
    ensure!(!cancelled, "{}", tr!("Xbox sign-in cancelled."));
    checked(&result, if login { tr!("Xbox sign-in failed. Try again.") } else { tr!("Could not sign out of Xbox.") })
}

pub fn sign_in(paths: &DataPaths) -> Result<String> {
    let _session = SESSION.try_write().map_err(|_| busy())?;
    if !signed_in(paths) {
        fs::create_dir_all(root(paths))?;
        account(paths, true)?;
        if let Err(error) = temps::write_atomic(&root(paths).join(SIGNED_IN), b"", Some(0o600)) {
            // Don't leave a session with no sign-out button.
            account(paths, false)?;
            return Err(error.into());
        }
    }
    Ok(String::new())
}

pub fn sign_out(paths: &DataPaths) -> Result<()> {
    let _session = SESSION.try_write().map_err(|_| busy())?;
    if signed_in(paths) {
        account(paths, false)?;
        fs::remove_file(root(paths).join(SIGNED_IN))?;
    }
    Ok(())
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests;

#[cfg(all(test, target_arch = "x86_64"))]
#[test]
fn only_a_completed_login_creates_a_session_and_failed_logout_preserves_it() {
    use std::os::unix::fs::PermissionsExt;

    let _guard = tests::SESSION_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(temp.path());
    assert!(sign_in(&paths).is_err());
    let bin = paths.tools_dir().join("xodus");
    fs::create_dir_all(&bin).unwrap();
    let script = |name: &str, body: &str| {
        let path = bin.join(name);
        fs::write(&path, format!("#!/bin/sh\nset -eu\ntest \"$PATH\" = /dev/null\ntest \"$XODUS_LOG\" = off\ntest $# = 1\n{body}"))
            .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    };
    script("xodus-service", "exit 1");
    script("xodus-cli", "echo \"Didn't log in\" >&2");
    assert_eq!(sign_in(&paths).unwrap_err().to_string(), tr!("Xbox sign-in cancelled."));
    assert!(!signed_in(&paths));
    script("xodus-cli", "echo 'User token exchange returned a fault without inline auth'; echo \"Didn't log in\" >&2");
    assert_eq!(sign_in(&paths).unwrap_err().to_string(), tr!("Xbox sign-in failed. Try again."));
    script("xodus-cli", "echo 'private account data' >&2; exit 1");
    assert_eq!(sign_in(&paths).unwrap_err().to_string(), tr!("Xbox sign-in failed. Try again."));
    script("xodus-cli", "echo 'Unable to initialize credentials: private' >&2; exit 1");
    assert_eq!(sign_in(&paths).unwrap_err().to_string(), tr!("Xodus could not open the system keyring."));
    let panic = r#"echo "thread 'main' panicked at crates/xodus-cli/src/commands/login.rs:14:47:" >&2
echo 'private: Serde(Error("EOF while parsing a value", line: 1, column: 0))' >&2
exit 101"#;
    script("xodus-cli", panic);
    let error = sign_in(&paths).unwrap_err();
    assert_eq!(error.to_string(), tr!("Xodus read an empty sign-in token from the system keyring."));
    assert!(!signed_in(&paths));
    script("xodus-cli", &panic.replace("login.rs:14", "login.rs:40"));
    assert_eq!(sign_in(&paths).unwrap_err().to_string(), tr!("Xbox sign-in failed. Try again."));
    script("xodus-cli", "test \"$1\" = login");
    assert_eq!(sign_in(&paths).unwrap(), "");
    assert!(sign_out(&paths).is_err());
    assert!(signed_in(&paths));
    script("xodus-cli", "test \"$1\" = logout");
    sign_out(&paths).unwrap();
    assert_eq!(gamertag(&paths), None);
}
