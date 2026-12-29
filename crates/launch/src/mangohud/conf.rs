//! Reads and writes MangoHud config files with `legacy_layout=0` (bare `key` = on, `key=0` for default-on off).

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::params;

pub const HEADER: &str = "# MangoHud settings, edited by Heronite (Settings → MangoHud). Rows show in the order of their lines.";

// Overlay-managed block preserved verbatim across edits; `no_display` terminates the block.
const BLOCK: &str = "# Heronite:";
const BLOCK_KEYS: [&str; 3] = ["fps_limit", "fps_limit_method", "no_display"];

fn block_key(line: &str) -> Option<&'static str> {
    let key = line.split(['=', '#']).next().unwrap_or_default().trim();
    BLOCK_KEYS.into_iter().find(|k| *k == key)
}

fn block_lines<'a, I: Iterator<Item = &'a str>>(lines: &mut std::iter::Peekable<I>) -> Vec<&'a str> {
    let mut out = Vec::new();
    while let Some(line) = lines.next_if(|l| block_key(l).is_some()) {
        out.push(line);
        if block_key(line) == Some("no_display") {
            break;
        }
    }
    out
}

const LEGACY_HIDDEN: [&str; 3] = ["custom_text", "custom_text_center", "exec"];
const BACKUPS: usize = 10;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conf {
    entries: Vec<(String, Option<String>)>,
    kept: Vec<String>,
    pub ours: bool,
}

impl Conf {
    /// Parses `text` with MangoHud semantics (last key wins for non-repeating keys; converts legacy layout into explicit rows).
    pub fn parse(text: &str) -> Conf {
        let mut conf = Conf { ours: text.lines().next().is_some_and(|l| l.trim() == HEADER), ..Default::default() };
        let mut lines = text.lines().peekable();
        while let Some(line) = lines.next() {
            let trimmed = line.trim();
            if trimmed.starts_with(BLOCK) {
                conf.kept.push(trimmed.to_string());
                conf.kept.extend(block_lines(&mut lines).into_iter().map(|l| l.trim().to_string()));
                continue;
            }
            let line = trimmed.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            let (key, value) = match line.split_once('=') {
                Some((k, v)) => (k.trim(), Some(v.trim().to_string())),
                None => (line, None),
            };
            if key.is_empty() {
                continue;
            }
            if (params::find(key).is_some() && !params::repeats(key)) || key == "legacy_layout" {
                match conf.entries.iter_mut().find(|(k, _)| k == key) {
                    Some(e) => e.1 = value,
                    None => conf.entries.push((key.to_string(), value)),
                }
            } else {
                conf.entries.push((key.to_string(), value));
            }
        }
        if conf.legacy_layout() {
            conf.leave_legacy_layout();
        }
        conf.entries.retain(|(k, _)| k != "legacy_layout");
        conf
    }

    pub fn load(path: &Path) -> std::io::Result<Conf> {
        Ok(Conf::parse(&read_text(path)?))
    }

    fn legacy_layout(&self) -> bool {
        self.value("legacy_layout").is_none_or(|v| number(v) != 0) && !self.is_on("fps_only")
    }

    fn leave_legacy_layout(&mut self) {
        for key in LEGACY_HIDDEN {
            while let Some(i) = self.entries.iter().position(|(k, _)| k == key) {
                let (k, v) = self.entries.remove(i);
                self.kept.push(format!("#{}", text_line(&k, v.as_deref())));
            }
        }
        let off: Vec<String> = self.entries.iter().filter(|(k, _)| params::is_row(k) && !self.is_on(k)).map(|(k, _)| k.clone()).collect();
        self.entries.retain(|(k, _)| !off.contains(k));
        for key in params::LEGACY_DEFAULTS {
            if self.get(key).is_none() && !off.iter().any(|k| k == key) {
                self.entries.push((key.to_string(), None));
            }
        }
        // The legacy layout ignores the lines' order.
        self.entries.sort_by_key(|(k, _)| params::rank(k).unwrap_or(usize::MAX));
    }

    /// `Some(None)` = bare key set without a value; `None` = unset.
    pub fn get(&self, key: &str) -> Option<Option<&str>> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_deref())
    }

    pub fn value(&self, key: &str) -> Option<&str> {
        self.get(key).flatten()
    }

    pub fn value_or_default(&self, key: &str) -> Option<&str> {
        self.value(key).or_else(|| params::default_of(key))
    }

    pub fn is_on(&self, key: &str) -> bool {
        match self.get(key) {
            Some(Some(v)) if params::listed_is_on(key) => !v.is_empty(),
            Some(None) => true,
            Some(Some(v)) => number(v) != 0,
            None => params::on_by_default(key),
        }
    }

    pub fn set_on(&mut self, key: &str, on: bool) {
        match (on, params::on_by_default(key)) {
            (true, _) => self.put(key, None),
            (false, true) => self.put(key, Some("0".into())),
            (false, false) => self.remove(key),
        }
    }

    /// Sets `key=value`, or removes `key` when `value` is empty.
    pub fn set(&mut self, key: &str, value: &str) {
        let value = value.trim();
        if value.is_empty() {
            self.remove(key);
        } else {
            self.put(key, Some(value.to_string()));
        }
    }

    pub fn remove(&mut self, key: &str) {
        self.entries.retain(|(k, _)| k != key);
    }

    pub fn set_rows(&mut self, rows: &[&str], details: &[&str]) {
        self.entries.retain(|(k, _)| !params::find(k).is_some_and(|p| p.group.is_element()));
        for key in rows.iter().chain(details) {
            self.put(key, None);
        }
    }

    fn put(&mut self, key: &str, value: Option<String>) {
        if let Some(e) = self.entries.iter_mut().find(|(k, _)| k == key) {
            e.1 = value;
            return;
        }
        let at = self.place_for(key);
        self.entries.insert(at, (key.to_string(), value));
    }

    fn place_for(&self, key: &str) -> usize {
        let Some(rank) = params::rank(key) else { return self.entries.len() };
        let ranks: Vec<Option<usize>> = self.entries.iter().map(|(k, _)| params::rank(k)).collect();
        if let Some(i) = ranks.iter().rposition(|r| r.is_some_and(|r| r < rank)) {
            return i + 1;
        }
        ranks.iter().position(|r| r.is_some_and(|r| r > rank)).unwrap_or(self.entries.len())
    }

    /// Unknown keys preserved verbatim when writing back.
    pub fn others(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.entries.iter().filter(|(k, _)| params::find(k).is_none()).map(|(k, v)| (k.as_str(), v.as_deref()))
    }

    pub fn shown(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for (k, _) in &self.entries {
            if params::is_row(k) && self.is_on(k) && !out.contains(&k.as_str()) {
                out.push(k);
            }
        }
        out
    }

    pub fn rows(&self) -> Vec<(&str, Option<&str>)> {
        self.entries
            .iter()
            .filter(|(k, _)| (params::is_row(k) && self.is_on(k)) || LEGACY_HIDDEN.contains(&k.as_str()))
            .map(|(k, v)| (k.as_str(), v.as_deref()))
            .collect()
    }

    pub fn to_text(&self) -> String {
        let mut out = format!("{HEADER}\nlegacy_layout=0\n");
        for (k, v) in &self.entries {
            out.push_str(&text_line(k, v.as_deref()));
            out.push('\n');
        }
        if !self.kept.is_empty() {
            out.push('\n');
            for line in &self.kept {
                out.push_str(line);
                out.push('\n');
            }
        }
        out
    }

    /// Writes `path`, backing up any pre-existing non-Heronite config first.
    pub fn save(&self, path: &Path) -> std::io::Result<String> {
        if !self.ours && path.is_file() {
            keep_copy(path)?;
        }
        let text = self.to_text();
        write_in_place(path, &text)?;
        Ok(text)
    }

    /// Resets `path` to [`HEADER`] only (so MangoHud's file watcher stays attached) after backing up any user file.
    pub fn reset(path: &Path) -> std::io::Result<String> {
        let text = read_text(path)?;
        if !text.is_empty() && !Conf::parse(&text).ours {
            keep_copy(path)?;
        }
        let text = format!("{HEADER}\n");
        write_in_place(path, &text)?;
        Ok(text)
    }
}

fn text_line(key: &str, value: Option<&str>) -> String {
    match value {
        Some(v) => format!("{key}={v}"),
        None => key.to_string(),
    }
}

pub fn read_text(path: &Path) -> std::io::Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

// Overwrites in place rather than rename-replacing so MangoHud's inotify watch stays attached.
pub(crate) fn write_in_place(path: &Path, new: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
    let mut old = String::new();
    f.read_to_string(&mut old)?;
    if old == new {
        return Ok(());
    }
    let same = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b).count();
    f.seek(SeekFrom::Start(same as u64))?;
    f.write_all(&new.as_bytes()[same..])?;
    f.set_len(new.len() as u64)
}

/// `strtol(value, 0, 0)` as MangoHud reads a switch: the leading number, `0` when there is none.
fn number(value: &str) -> i64 {
    let v = value.trim();
    let (neg, digits) = match v.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, v.strip_prefix('+').unwrap_or(v)),
    };
    let n = match digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
        Some(hex) => {
            let end = hex.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(hex.len());
            i64::from_str_radix(&hex[..end], 16).unwrap_or(0)
        }
        None => {
            let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
            digits[..end].parse().unwrap_or(0)
        }
    };
    if neg {
        -n
    } else {
        n
    }
}

pub fn backup_paths(path: &Path) -> Vec<PathBuf> {
    (0..BACKUPS).map(|i| backup_path(path, i)).filter(|p| p.is_file()).collect()
}

fn backup_path(path: &Path, i: usize) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(if i == 0 { ".bak".to_string() } else { format!(".bak.{i}") });
    path.with_file_name(name)
}

fn keep_copy(path: &Path) -> std::io::Result<()> {
    let text = std::fs::read(path)?;
    let names: Vec<PathBuf> = (0..BACKUPS).map(|i| backup_path(path, i)).collect();
    if names.iter().any(|b| std::fs::read(b).is_ok_and(|t| t == text)) {
        return Ok(());
    }
    let free = names.iter().find(|b| !b.exists()).cloned();
    let target = free.unwrap_or_else(|| {
        names.iter().min_by_key(|b| std::fs::metadata(b).and_then(|m| m.modified()).ok()).cloned().unwrap_or_else(|| names[0].clone())
    });
    std::fs::write(target, text)
}

pub fn config_dir(probe: &dyn crate::probe::Probe) -> PathBuf {
    let config = probe.env_var("XDG_CONFIG_HOME").filter(|d| !d.is_empty()).unwrap_or_else(|| format!("{}/.config", probe.home()));
    PathBuf::from(config)
}

pub fn user_config_path(probe: &dyn crate::probe::Probe) -> PathBuf {
    config_dir(probe).join("MangoHud").join("MangoHud.conf")
}

/// Strips overlay-managed `# Heronite:` blocks from `text`.
pub fn without_blocks(text: &str) -> String {
    split_blocks(text).0
}

/// Extracts only the overlay-managed `# Heronite:` blocks from `text`.
pub fn blocks(text: &str) -> String {
    split_blocks(text).1
}

fn split_blocks(text: &str) -> (String, String) {
    let mut blocks = String::new();
    let mut out = String::with_capacity(text.len());
    let mut lines = text.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        if line.trim().starts_with(BLOCK) {
            blocks.push_str(line);
            for l in block_lines(&mut lines) {
                blocks.push_str(l);
            }
            continue;
        }
        out.push_str(line);
    }
    (out, blocks)
}

#[cfg(test)]
mod tests;
