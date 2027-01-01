use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
const TIMEOUT: Duration = Duration::from_secs(10);

/// PNG bytes of one output (`grim -o <name> -`) or of everything (`grim -`).
/// Uses its own reader threads instead of `heronite_data::proc::Run`, whose
/// stdout capture limit (4 MiB) would truncate large 4K PNGs.
pub fn capture_png(output: Option<&str>) -> Result<Vec<u8>, String> {
    capture(output.map(|name| ("-o", name)), TIMEOUT)
}

/// A specific game window, or its verified fullscreen output. Never ask
/// the portal or retry on another monitor for an automatic capture.
pub fn game_png(toplevel: Option<&str>, fullscreen_output: Option<&str>) -> Result<Vec<u8>, String> {
    let target = toplevel.map(|id| ("-T", id)).or_else(|| fullscreen_output.map(|name| ("-o", name)));
    let target = target.filter(|(_, value)| !value.is_empty()).ok_or("no game window")?;
    capture(Some(target), Duration::from_secs(2))
}

fn capture(target: Option<(&str, &str)>, timeout: Duration) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("grim");
    if let Some((flag, name)) = target {
        cmd.args([flag, name]);
    }
    cmd.arg("-");
    let mut cmd = heronite_platform::flatpak::host(cmd);
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("grim: {e}"))?;

    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_reader.join();
                let _ = err_reader.join();
                return Err("grim timed out".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_reader.join();
                let _ = err_reader.join();
                return Err(format!("grim: {e}"));
            }
        }
    };
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    if !status.success() {
        return Err(format!("grim failed ({status}): {}", stderr.trim()));
    }
    if stdout.is_empty() {
        return Err("grim returned an empty image".into());
    }
    if !stdout.starts_with(&PNG_MAGIC) {
        return Err("grim did not return a PNG".into());
    }
    Ok(stdout)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn a_game_window_uses_grim_t_once_and_never_falls_back_to_an_output() {
        if !heronite_testing::alone(concat!(module_path!(), "::a_game_window_uses_grim_t_once_and_never_falls_back_to_an_output")) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let grim = dir.path().join("grim");
        let png = dir.path().join("grim.png");
        image::RgbImage::new(2, 2).save(&png).unwrap();
        fs::write(&grim, "#!/bin/sh\necho \"$@\" >> \"$0.calls\"\nexec /bin/cat \"$0.png\"\n").unwrap();
        fs::set_permissions(&grim, fs::Permissions::from_mode(0o700)).unwrap();
        std::env::set_var("PATH", dir.path());

        let expected = fs::read(&png).unwrap();
        assert_eq!(game_png(Some("4294967350"), None).unwrap(), expected);
        assert_eq!(game_png(Some("hypr-id"), Some("DP-1")).unwrap(), expected);
        assert_eq!(game_png(None, Some("DP-2")).unwrap(), expected);
        assert!(game_png(None, None).is_err());
        assert!(game_png(Some(""), Some("DP-1")).is_err());
        fs::write(&png, b"bad image").unwrap();
        assert!(game_png(Some("17"), None).is_err());
        fs::remove_file(png).unwrap();
        assert!(game_png(Some("18"), Some("DP-3")).is_err());
        let calls = fs::read_to_string(dir.path().join("grim.calls")).unwrap();
        assert_eq!(calls.lines().collect::<Vec<_>>(), ["-T 4294967350 -", "-T hypr-id -", "-o DP-2 -", "-T 17 -", "-T 18 -"]);
    }
}
