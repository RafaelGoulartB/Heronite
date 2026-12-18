//! Finding the binary and reading Ludusavi's own `config.yaml`.

use std::path::Path;

use heronite_launch::probe::Probe;
use serde::{Deserialize, Serialize};

use super::runner::CommandRunner;
use crate::pathutil::{join, join_all};

/// `LudusaviDetectedConfig`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LudusaviDetected {
    pub binary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_path: Option<String>,
    /// Where Ludusavi restores from (`restore.path`), often another folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restore_path: Option<String>,
    /// 'zip' | 'simple'
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// 'none' | 'deflate' | 'bzip2' | 'zstd'
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compression: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// `yamlGet`: a scalar at a nested key path of the (indentation-only) config.
pub fn yaml_get(text: &str, keys: &[&str]) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut from = 0usize;
    let mut indent = 0usize;
    for (depth, key) in keys.iter().enumerate() {
        let needle = format!("{key}:");
        let mut next: Option<(usize, usize)> = None;
        let mut i = from;
        while i < lines.len() {
            let raw = lines[i];
            let trimmed = raw.trim_start();
            if raw.trim().is_empty() || trimmed.starts_with('#') {
                i += 1;
                continue;
            }
            let current = raw.chars().take_while(|c| *c == ' ').count();
            if i != from && current < indent {
                return None;
            }
            if current != indent || !trimmed.starts_with(&needle) {
                i += 1;
                continue;
            }
            let rest = trimmed[needle.len()..].trim();
            if depth == keys.len() - 1 {
                if rest.is_empty() || rest == "|" || rest == ">" {
                    return None;
                }
                // Ludusavi on Windows writes a picked folder double-quoted, its
                // backslashes escaped (`"D:\\Saves"`).
                let escaped = cfg!(windows) && rest.len() >= 2 && rest.starts_with('"') && rest.ends_with('"');
                let rest = rest.strip_prefix(['\'', '"']).unwrap_or(rest);
                let rest = rest.strip_suffix(['\'', '"']).unwrap_or(rest);
                return Some(if escaped { unescape_double_quoted(rest) } else { rest.to_string() });
            }
            next = Some((i + 1, current + 2));
            break;
        }
        let (f, ind) = next?;
        from = f;
        indent = ind;
    }
    None
}

fn unescape_double_quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('\\', Some(&next @ ('\\' | '"' | '/'))) => {
                out.push(next);
                chars.next();
            }
            _ => out.push(c),
        }
    }
    out
}

fn expand_home(value: Option<String>, home: &str) -> Option<String> {
    let v = value.filter(|v| !v.is_empty())?;
    if v == "~" {
        Some(home.to_string())
    } else if let Some(rest) = v.strip_prefix("~/") {
        Some(join(home, rest))
    } else {
        Some(v)
    }
}

/// `resolveBinary`: the preferred path, `$PATH`, then the usual places.
pub fn resolve_binary(probe: &dyn Probe, preferred: Option<&str>) -> Option<String> {
    let preferred = preferred.map(str::trim).filter(|p| !p.is_empty()).map(str::to_string);
    if cfg!(windows) {
        // A Scoop shim on `PATH` starts the real program: run that one, so a
        // timeout stops Ludusavi itself.
        let on_path = probe.which("ludusavi").map(|p| crate::detect::scoop_shim_target(&p).unwrap_or(p));
        return [preferred, on_path].into_iter().flatten().chain(windows_places(probe)).find(|p| probe.exists(p));
    }
    let home = probe.home();
    [
        preferred,
        probe.which("ludusavi"),
        Some("/usr/bin/ludusavi".into()),
        Some("/usr/local/bin/ludusavi".into()),
        Some(join(&home, ".local/bin/ludusavi")),
    ]
    .into_iter()
    .flatten()
    .find(|p| probe.exists(p))
}

fn var(probe: &dyn Probe, key: &str) -> Option<String> {
    probe.env_var(key).filter(|v| !v.is_empty())
}

fn windows_places(probe: &dyn Probe) -> Vec<String> {
    let home = probe.home();
    let local = var(probe, "LOCALAPPDATA").unwrap_or_else(|| join_all(&home, &["AppData", "Local"]));
    let winget = join_all(&local, &["Microsoft", "WinGet"]);
    let packages = join(&winget, "Packages");
    let mut out = vec![join_all(&local, &["Programs", "Ludusavi", "ludusavi.exe"]), join_all(&winget, &["Links", "ludusavi.exe"])];
    let mut by_winget: Vec<String> = probe
        .list_dir(&packages)
        .into_iter()
        .filter(|name| name.to_ascii_lowercase().starts_with("mtkennerly.ludusavi_"))
        .map(|name| join_all(&packages, &[&name, "ludusavi.exe"]))
        .collect();
    by_winget.sort();
    out.extend(by_winget);
    let scoop = var(probe, "SCOOP").unwrap_or_else(|| join(&home, "scoop"));
    let scoop_global = var(probe, "SCOOP_GLOBAL").or_else(|| var(probe, "ProgramData").map(|d| join(&d, "scoop")));
    for root in [Some(scoop), scoop_global].into_iter().flatten() {
        out.push(join_all(&root, &["apps", "ludusavi", "current", "ludusavi.exe"]));
    }
    if let Some(program_files) = var(probe, "ProgramFiles") {
        out.push(join_all(&program_files, &["Ludusavi", "ludusavi.exe"]));
    }
    out
}

pub(super) fn windows_config_file(probe: &dyn Probe, binary: Option<&str>) -> String {
    let dir = binary.and_then(|b| Path::new(b).parent()).map(|d| d.to_string_lossy().into_owned()).filter(|d| !d.is_empty());
    if let Some(dir) = dir.filter(|d| probe.exists(&join(d, "ludusavi.portable"))) {
        return join(&dir, "config.yaml");
    }
    let appdata = var(probe, "APPDATA").unwrap_or_else(|| join_all(&probe.home(), &["AppData", "Roaming"]));
    join_all(&appdata, &["ludusavi", "config.yaml"])
}

/// Parses the `backup:` part of Ludusavi's `config.yaml`.
pub fn parse_config(yaml: &str, home: &str) -> (Option<String>, Option<String>, Option<String>) {
    let backup_path = expand_home(yaml_get(yaml, &["backup", "path"]), home);
    let format = yaml_get(yaml, &["backup", "format", "chosen"]).filter(|f| f == "zip" || f == "simple");
    let compression =
        yaml_get(yaml, &["backup", "format", "zip", "compression"]).filter(|c| matches!(c.as_str(), "none" | "deflate" | "bzip2" | "zstd"));
    (backup_path, format, compression)
}

/// The names of the custom games (`customGames:`) of Ludusavi's
/// `config.yaml` that it backs up: those marked `ignore: true` are left out.
pub fn parse_custom_games(yaml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    let mut item_indent: Option<usize> = None;
    let mut entry: Option<(Option<String>, bool)> = None;
    let mut flush = |entry: &mut Option<(Option<String>, bool)>| {
        if let Some((Some(name), false)) = entry.take() {
            if !name.is_empty() && !out.contains(&name) {
                out.push(name);
            }
        }
    };
    for raw in yaml.lines() {
        let trimmed = raw.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw.len() - trimmed.len();
        if indent == 0 {
            flush(&mut entry);
            // Some YAML writers put a list's items unindented under its key.
            if let Some(rest) = trimmed.strip_prefix("- ").filter(|_| inside && item_indent.is_none_or(|i| i == 0)) {
                item_indent = Some(0);
                entry = Some((None, false));
                read_field(rest, entry.as_mut());
            } else {
                inside = trimmed.starts_with("customGames:");
                item_indent = None;
            }
            continue;
        }
        if !inside {
            continue;
        }
        let item = *item_indent.get_or_insert(indent);
        if indent == item {
            if let Some(rest) = trimmed.strip_prefix("- ") {
                flush(&mut entry);
                entry = Some((None, false));
                read_field(rest, entry.as_mut());
            }
        } else if indent == item + 2 {
            read_field(trimmed, entry.as_mut());
        }
    }
    flush(&mut entry);
    out
}

fn read_field(line: &str, entry: Option<&mut (Option<String>, bool)>) {
    let Some(entry) = entry else { return };
    if let Some(value) = line.strip_prefix("name:") {
        entry.0 = Some(yaml_scalar(value.trim()));
    } else if let Some(value) = line.strip_prefix("ignore:") {
        entry.1 = value.trim() == "true";
    }
}

fn yaml_scalar(text: &str) -> String {
    if text.len() >= 2 && text.starts_with('\'') && text.ends_with('\'') {
        return text[1..text.len() - 1].replace("''", "'");
    }
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        return unescape_double_quoted(&text[1..text.len() - 1]);
    }
    text.to_string()
}

/// The custom games of the Ludusavi Heronite runs (`preferred`: the binary
/// set in Settings → Saves), read from its `config.yaml`.
pub fn custom_games(runner: &dyn CommandRunner, probe: &dyn Probe, preferred: Option<&str>) -> Vec<String> {
    let Some(config) = detect_ludusavi(runner, probe, preferred).and_then(|d| d.config_path) else { return Vec::new() };
    match std::fs::read_to_string(&config) {
        Ok(yaml) => parse_custom_games(&yaml),
        Err(e) => {
            log::warn!("Failed to read Ludusavi config {config}: {e}");
            Vec::new()
        }
    }
}

/// `restore.path` of Ludusavi's `config.yaml`.
pub fn parse_restore_path(yaml: &str, home: &str) -> Option<String> {
    expand_home(yaml_get(yaml, &["restore", "path"]), home)
}

/// `detectLudusavi`.
pub fn detect_ludusavi(runner: &dyn CommandRunner, probe: &dyn Probe, preferred: Option<&str>) -> Option<LudusaviDetected> {
    let binary = resolve_binary(probe, preferred)?;
    let home = probe.home();

    let version = runner.run(&binary, &["--version".into()]).ok().and_then(|o| {
        let text = if o.stdout.is_empty() { o.stderr } else { o.stdout };
        let re = regex::Regex::new(r"(?i)ludusavi\s+([\w.-]+)").unwrap();
        re.captures(&text).map(|c| c[1].to_string())
    });

    let config_path = runner
        .run(&binary, &["config".into(), "path".into()])
        .ok()
        .map(|o| o.stdout.trim().to_string())
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                windows_config_file(probe, Some(&binary))
            } else {
                join(&home, ".config/ludusavi/config.yaml")
            }
        });
    let exists = Path::new(&config_path).exists();
    let (mut backup_path, mut format, mut compression, mut restore_path) = (None, None, None, None);
    if exists {
        match std::fs::read_to_string(&config_path) {
            Ok(yaml) => {
                (backup_path, format, compression) = parse_config(&yaml, &home);
                restore_path = parse_restore_path(&yaml, &home);
            }
            Err(e) => log::error!("Failed to read Ludusavi config: {e}"),
        }
    }
    Some(LudusaviDetected { binary, config_path: exists.then_some(config_path), backup_path, restore_path, format, compression, version })
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::ludusavi::fake::{out, Fake};
    use heronite_launch::probe::FakeProbe;

    const YAML: &str = "runtime:\n  threads: ~\nbackup:\n  path: ~/Saves\n  ignoredGames:\n    - X\n  format:\n    chosen: zip\n    zip:\n      compression: zstd\n    compression:\n      deflate:\n        level: 6\nrestore:\n  path: /elsewhere\n";

    #[test]
    fn custom_games_are_read_from_the_config() {
        let yaml = "\
backup:
  path: ~/ludusavi-backup
customGames:
  - name: RetroArch Saves
    integration: override
    files:
      - \"~/.config/retroarch/saves\"
      - name: not a game
    registry: []
  - name: 'Eden''s Saves'
    ignore: false
    files: []
  - name: \"Old Emulator\"
    ignore: true
  - name: RetroArch Saves
restore:
  path: ~/ludusavi-backup
";
        assert_eq!(parse_custom_games(yaml), ["RetroArch Saves", "Eden's Saves"]);
        assert!(parse_custom_games("customGames: []\n").is_empty());
        assert!(parse_custom_games("backup:\n  path: /b\n").is_empty());
        assert_eq!(parse_custom_games("customGames:\n- name: A\n  files: []\n- name: B\nroots: []\n"), ["A", "B"]);
    }

    #[test]
    fn detection_reads_version_and_config() {
        let d = tempfile::tempdir().unwrap();
        let cfg = d.path().join("config.yaml");
        std::fs::write(&cfg, YAML).unwrap();
        let runner = Fake {
            replies: vec![
                ("--version".into(), out("ludusavi v0.30.0\n", "", 0)),
                ("config path".into(), out(&format!("{}\n", cfg.display()), "", 0)),
            ],
            ..Default::default()
        };
        let probe = FakeProbe::new("/home/u").with_bin("ludusavi", "/opt/bin/ludusavi");
        let det = detect_ludusavi(&runner, &probe, None).unwrap();
        assert_eq!(det.binary, "/opt/bin/ludusavi");
        assert_eq!(det.version.as_deref(), Some("v0.30.0"));
        assert_eq!(det.config_path.as_deref(), cfg.to_str());
        assert_eq!(det.backup_path, Some(join("/home/u", "Saves")));
        assert_eq!(det.restore_path.as_deref(), Some("/elsewhere"));
        assert_eq!(det.format.as_deref(), Some("zip"));
        assert_eq!(det.compression.as_deref(), Some("zstd"));
        let probe2 = FakeProbe::new("/home/u").with_path("/custom/lud");
        assert_eq!(detect_ludusavi(&runner, &probe2, Some(" /custom/lud ")).unwrap().binary, "/custom/lud");
        assert!(detect_ludusavi(&runner, &FakeProbe::new("/home/u"), None).is_none());
    }
}
