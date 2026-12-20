//! Reading a Wine prefix's `Shell Folders` and `dosdevices` to resolve
//! Windows paths (`C:\users\steamuser\Documents\...`) to folders on this PC.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Folder names Win32 APIs and game configs use, and the registry value
/// (`Shell Folders` / `User Shell Folders`) that holds each one.
const KNOWN_FOLDERS: &[(&str, &str)] = &[
    ("roaming", "AppData"),
    ("local", "Local AppData"),
    ("locallow", "{A520A1A4-1780-4FF6-BD18-167343C5AF16}"),
    ("documents", "Personal"),
    ("saved_games", "{4C5C32FF-BB9D-43B0-B5B4-2D72E54EAAA4}"),
];

/// Decodes a Wine registry quoted string (`\\` -> `\`, `\"` -> `"`, `\n`...).
fn unescape_reg(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Reads a quoted string starting at `s[0] == '"'`; returns `(decoded, rest)`.
fn take_quoted(s: &str) -> Option<(String, &str)> {
    let mut chars = s.char_indices();
    let (_, first) = chars.next()?;
    if first != '"' {
        return None;
    }
    let start = first.len_utf8();
    let mut escaped = false;
    for (i, c) in s[start..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '"' => {
                let decoded = unescape_reg(&s[start..start + i]);
                return Some((decoded, &s[start + i + 1..]));
            }
            _ => {}
        }
    }
    None
}

/// `"name"=value`: a string (`"..."`), `str(N):"..."` or any other type,
/// which is skipped.
fn parse_value_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if !line.starts_with('"') {
        return None;
    }
    let (key, rest) = take_quoted(line)?;
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    let value = if rest.starts_with('"') {
        take_quoted(rest)?.0
    } else {
        let after = rest.strip_prefix("str(")?;
        let (_, quoted) = after.split_once("):")?;
        take_quoted(quoted.trim_start())?.0
    };
    Some((key, value))
}

/// All string values of the `Shell Folders` and `User Shell Folders` keys
/// (the expanded `Shell Folders` value wins; keys lowercased).
pub fn shell_folders(prefix: &Path) -> BTreeMap<String, String> {
    const SECTIONS: &[&str] = &[
        "software\\microsoft\\windows\\currentversion\\explorer\\shell folders",
        "software\\microsoft\\windows\\currentversion\\explorer\\user shell folders",
    ];
    let mut out = BTreeMap::new();
    for file in [prefix.join("user.reg"), prefix.join("pfx").join("user.reg")] {
        let Ok(text) = fs::read_to_string(&file) else { continue };
        let mut section = String::new();
        // User Shell Folders first (it is earlier in Wine's file): later
        // Shell Folders values overwrite its templates.
        for wanted in [SECTIONS[1], SECTIONS[0]] {
            let mut active = false;
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with('[') {
                    let name = unescape_reg(trimmed.trim_start_matches('[').split(']').next().unwrap_or("")).to_ascii_lowercase();
                    if name == wanted {
                        active = true;
                        section = name;
                        continue;
                    }
                    if active {
                        break;
                    }
                    continue;
                }
                if !active {
                    continue;
                }
                if let Some((key, value)) = parse_value_line(trimmed) {
                    out.insert(key.to_ascii_lowercase(), value);
                }
            }
            let _ = &section;
        }
        break;
    }
    out
}

fn env_value(name: &str, user: &str) -> Option<String> {
    let profile = format!("C:\\users\\{user}");
    Some(match name.to_ascii_lowercase().as_str() {
        "userprofile" => profile,
        "appdata" => format!("{profile}\\AppData\\Roaming"),
        "localappdata" => format!("{profile}\\AppData\\Local"),
        "username" | "user" => user.to_string(),
        "systemdrive" => "C:".into(),
        "systemroot" | "windir" => "C:\\windows".into(),
        _ => return None,
    })
}

/// Expands `%VAR%` in a Windows path. Unknown variables make it fail.
pub fn expand_env(value: &str, user: &str) -> Option<String> {
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::with_capacity(value.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            let start = i + 1;
            let mut end = start;
            while end < chars.len() && chars[end] != '%' {
                end += 1;
            }
            if end < chars.len() && end > start {
                let name: String = chars[start..end].iter().collect();
                out.push_str(&env_value(&name, user)?);
                i = end + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    Some(out)
}

fn split_win_components(path: &str) -> Vec<&str> {
    path.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".").collect()
}

/// Joins path components under `base`, matching existing directory names
/// case-insensitively (`Drive_c` vs `drive_c`), and collapsing `..`.
fn join_ci(base: &Path, components: &[&str]) -> PathBuf {
    let mut out = base.to_path_buf();
    let mut rest = components;
    while let Some((first, tail)) = rest.split_first() {
        match *first {
            "." | "" => {
                rest = tail;
                continue;
            }
            ".." => {
                out.pop();
                rest = tail;
                continue;
            }
            comp => {
                let direct = out.join(comp);
                if direct.exists() {
                    out = direct;
                    rest = tail;
                    continue;
                }
                let found = fs::read_dir(&out).ok().and_then(|rd| {
                    rd.filter_map(Result::ok).find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(comp)).map(|e| e.path())
                });
                match found {
                    Some(path) => {
                        out = path;
                        rest = tail;
                    }
                    None => {
                        out.push(comp);
                        out = join_ci_plain(&out, &tail.iter().map(|s| s.to_string()).collect::<Vec<_>>());
                        return out;
                    }
                }
            }
        }
    }
    out
}

fn join_ci_plain(base: &Path, rest: &[String]) -> PathBuf {
    let mut out = base.to_path_buf();
    for c in rest {
        out.push(c);
    }
    out
}

/// The user Wine runs the game as: `steamuser` (Proton), the only user, or
/// the login name.
pub fn prefix_user(prefix: &Path, login: Option<&str>) -> Option<String> {
    let root = if prefix.join("drive_c").is_dir() { prefix.to_path_buf() } else { prefix.join("pfx") };
    let mut users: Vec<String> = fs::read_dir(root.join("drive_c/users"))
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != "Public" && n != "Default")
        .collect();
    users.sort();
    if users.iter().any(|u| u == "steamuser") {
        return Some("steamuser".into());
    }
    if users.len() == 1 {
        return Some(users.remove(0));
    }
    if let Some(login) = login.filter(|l| users.iter().any(|u| u == l)) {
        return Some(login.to_string());
    }
    users.into_iter().next()
}

/// Resolves a Windows path (`C:\users\...`, `%APPDATA%\...`, `S:\...`) inside
/// `prefix` to a folder on this PC. A POSIX absolute path is returned as is.
pub fn resolve_windows_path(prefix: &Path, raw: &str, user: Option<&str>) -> Option<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with('/') {
        return Some(PathBuf::from(raw));
    }
    let guessed = user.map(str::to_string).or_else(|| prefix_user(prefix, None))?;
    let expanded = if raw.contains('%') { expand_env(raw, &guessed).or_else(|| expand_env(raw, "steamuser"))? } else { raw.to_string() };
    let normalized = expanded.replace('\\', "/");
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = normalized[2..].trim_start_matches('/');
        let comps = split_win_components(rest);
        let link = prefix.join("dosdevices").join(format!("{drive}:"));
        let base = if let Ok(target) = fs::read_link(&link) {
            if target.is_absolute() {
                target
            } else {
                prefix.join("dosdevices").join(target)
            }
        } else if link.exists() {
            fs::canonicalize(&link).unwrap_or(prefix.join("drive_c"))
        } else if drive == 'c' {
            let pfx = prefix.join("pfx");
            if prefix.join("drive_c").is_dir() {
                prefix.join("drive_c")
            } else if pfx.join("drive_c").is_dir() {
                pfx.join("drive_c")
            } else {
                prefix.join("drive_c")
            }
        } else {
            return None;
        };
        return Some(join_ci(&base, &comps));
    }
    // `drive_c/users/...` relative to the prefix.
    let comps = split_win_components(&normalized);
    if comps.first().is_some_and(|c| c.eq_ignore_ascii_case("drive_c")) {
        let pfx = if prefix.join("drive_c").is_dir() { prefix.to_path_buf() } else { prefix.join("pfx") };
        return Some(join_ci(&pfx, &comps));
    }
    None
}

/// Known Wine user folders resolved to folders on this PC, by name
/// (`roaming`, `local`, `locallow`, `documents`, `saved_games`).
pub fn known_folders(prefix: &Path, user: &str) -> BTreeMap<&'static str, PathBuf> {
    let reg = shell_folders(prefix);
    let mut out = BTreeMap::new();
    for (name, key) in KNOWN_FOLDERS {
        let value = reg.get(&key.to_ascii_lowercase()).cloned().and_then(|v| resolve_windows_path(prefix, &v, Some(user)));
        let fallback = match *name {
            "roaming" => Some(format!("drive_c/users/{user}/AppData/Roaming")),
            "local" => Some(format!("drive_c/users/{user}/AppData/Local")),
            "locallow" => Some(format!("drive_c/users/{user}/AppData/LocalLow")),
            "documents" => Some(format!("drive_c/users/{user}/Documents")),
            "saved_games" => Some(format!("drive_c/users/{user}/Saved Games")),
            _ => None,
        };
        if let Some(path) = value.or_else(|| fallback.map(|rel| prefix.join(rel))) {
            out.insert(*name, path);
        }
    }
    out
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn temp_prefix() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        fs::create_dir_all(prefix.join("drive_c/users/steamuser/AppData/Local")).unwrap();
        fs::create_dir_all(prefix.join("drive_c/users/steamuser/Documents/Game")).unwrap();
        fs::create_dir_all(prefix.join("dosdevices")).unwrap();
        std::os::unix::fs::symlink("../drive_c", prefix.join("dosdevices/c:")).unwrap();
        let other = dir.path().join("other");
        fs::create_dir_all(other.join("Saves")).unwrap();
        std::os::unix::fs::symlink(&other, prefix.join("dosdevices/s:")).unwrap();
        let reg = format!(
            "WINE REGISTRY Version 2\n\
             [Software\\\\Microsoft\\\\Windows\\\\CurrentVersion\\\\Explorer\\\\Shell Folders] 1\n\
             \"AppData\"=\"{}\"\n\
             \"Local AppData\"=\"{}\"\n\
             \"Personal\"=\"{}\"\n\
             \"{{4C5C32FF-BB9D-43B0-B5B4-2D72E54EAAA4}}\"=\"{}\"\n\
             [Software\\\\Microsoft\\\\Windows\\\\CurrentVersion\\\\Explorer\\\\User Shell Folders] 1\n\
             \"AppData\"=str(2):\"%USERPROFILE%\\\\AppData\\\\Roaming\"\n",
            r"C:\\users\\steamuser\\AppData\\Roaming",
            r"C:\\users\\steamuser\\AppData\\Local",
            r"C:\\users\\steamuser\\Documents",
            r"S:\\Saves",
        );
        fs::write(prefix.join("user.reg"), reg).unwrap();
        (dir, prefix)
    }

    #[test]
    fn reads_shell_folders_and_resolves_drive_letters() {
        let (_dir, prefix) = temp_prefix();
        let reg = shell_folders(&prefix);
        assert_eq!(reg.get("personal").map(String::as_str), Some(r"C:\users\steamuser\Documents"));
        let docs = resolve_windows_path(&prefix, r"C:\users\steamuser\Documents\Game", Some("steamuser")).unwrap();
        assert!(docs.ends_with("drive_c/users/steamuser/Documents/Game"));
        let mapped = resolve_windows_path(&prefix, r"S:\Saves\slot.dat", Some("steamuser")).unwrap();
        assert!(mapped.ends_with("other/Saves/slot.dat"));
        let env = resolve_windows_path(&prefix, r"%USERPROFILE%\AppData\Local\X", Some("steamuser")).unwrap();
        assert!(env.ends_with("drive_c/users/steamuser/AppData/Local/X"));
    }

    #[test]
    fn known_folders_fall_back_to_the_prefix() {
        let (_dir, prefix) = temp_prefix();
        let known = known_folders(&prefix, "steamuser");
        assert!(known["local"].ends_with("drive_c/users/steamuser/AppData/Local"));
        assert!(known["saved_games"].ends_with("other/Saves"));
    }
}
