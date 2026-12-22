//! The user's programs or scripts that run when Heronite opens, closes, comes
//! to the front or leaves it, and when any game starts or ends: `hooks.json`,
//! and the `hooks` folder with the scripts Heronite made for them to edit.
//! Paths of this computer, so they stay with it (never synced).

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{json, Value};

use crate::json_store;
use crate::paths::AppPaths;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Hook {
    HeroniteStart,
    HeroniteStop,
    Foreground,
    Background,
    GameStart,
    GameStop,
}

impl Hook {
    pub const ALL: [Hook; 6] =
        [Hook::HeroniteStart, Hook::HeroniteStop, Hook::Foreground, Hook::Background, Hook::GameStart, Hook::GameStop];

    /// Its key in `hooks.json`, the name of its script and what the script reads in `HERONITE_HOOK`.
    pub const fn name(self) -> &'static str {
        match self {
            Hook::HeroniteStart => "heronite-start",
            Hook::HeroniteStop => "heronite-stop",
            Hook::Foreground => "heronite-foreground",
            Hook::Background => "heronite-background",
            Hook::GameStart => "game-start",
            Hook::GameStop => "game-stop",
        }
    }

    pub fn parse(name: &str) -> Option<Hook> {
        Hook::ALL.into_iter().find(|h| h.name() == name)
    }

    /// Whether it is about a game, which its script is told of.
    pub const fn is_game(self) -> bool {
        matches!(self, Hook::GameStart | Hook::GameStop)
    }

    /// When it runs, for the comment at the top of its script.
    const fn when(self) -> &'static str {
        match self {
            Hook::HeroniteStart => "Runs when Heronite opens.",
            Hook::HeroniteStop => "Runs when Heronite closes.",
            Hook::Foreground => "Runs when Heronite's window comes to the front.",
            Hook::Background => {
                "Runs when Heronite's window leaves the front: a game or another program covers it, or it is closed to the tray."
            }
            Hook::GameStart => "Runs when any game starts.",
            Hook::GameStop => "Runs when any game ends.",
        }
    }
}

const EXTENSION: &str = if cfg!(windows) { "ps1" } else { "sh" };

/// The program or script of each hook that has one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hooks(BTreeMap<Hook, String>);

impl Hooks {
    pub fn load(paths: &AppPaths) -> Self {
        let doc = json_store::read_value(&paths.hooks()).unwrap_or(Value::Null);
        let path = |hook: Hook| Some((hook, doc.get(hook.name())?.as_str()?.trim().to_string()));
        Self(Hook::ALL.into_iter().filter_map(path).filter(|(_, path)| !path.is_empty()).collect())
    }

    pub fn get(&self, hook: Hook) -> Option<&str> {
        self.0.get(&hook).map(String::as_str)
    }

    /// Sets the path of `hook` (empty: none) and saves it.
    pub fn set(&mut self, paths: &AppPaths, hook: Hook, path: &str) -> Result<()> {
        let path = path.trim();
        json_store::update_value(&paths.hooks(), |doc| {
            if !doc.is_object() {
                *doc = json!({});
            }
            let doc = doc.as_object_mut().expect("object");
            match path.is_empty() {
                true => doc.remove(hook.name()),
                false => doc.insert(hook.name().into(), path.into()),
            };
            Ok(())
        })?;
        match path.is_empty() {
            true => self.0.remove(&hook),
            false => self.0.insert(hook, path.to_string()),
        };
        Ok(())
    }
}

/// The script Heronite makes for `hook`.
pub fn script_path(paths: &AppPaths, hook: Hook) -> PathBuf {
    paths.hooks_dir().join(format!("{}.{EXTENSION}", hook.name()))
}

/// Makes the script of `hook`, which does nothing until the user edits it, and
/// gives its path. One already there is kept as it is.
pub fn create_script(paths: &AppPaths, hook: Hook) -> Result<PathBuf> {
    let path = script_path(paths, hook);
    std::fs::create_dir_all(paths.hooks_dir()).with_context(|| format!("creating {}", paths.hooks_dir().display()))?;
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut file) => {
            io::Write::write_all(&mut file, template(hook).as_bytes()).with_context(|| format!("writing {}", path.display()))?;
            drop(file);
            heronite_platform::fs::add_mode(&path, 0o755)?;
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("creating {}", path.display())),
    }
    Ok(path)
}

/// Whether `path` is a script of the hooks folder, which opens in a text
/// editor; opening another file may run it.
pub fn is_own_script(paths: &AppPaths, path: &str) -> bool {
    let path = Path::new(path);
    path.parent() == Some(paths.hooks_dir().as_path()) && path.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

fn template(hook: Hook) -> String {
    let mut comments = vec![
        hook.when().to_string(),
        "Heronite does not wait for it. What it prints goes to hooks.log, beside Heronite's own logs.".into(),
    ];
    if hook.is_game() {
        let read = |name: &str| if cfg!(windows) { format!("$env:{name}") } else { format!("${name}") };
        let [title, app, runner] = ["HERONITE_GAME_TITLE", "HERONITE_GAME_APP_NAME", "HERONITE_GAME_RUNNER"].map(read);
        comments.push(format!("The game: {title}, {app} (its id) and {runner} (its store)."));
    }
    let example = match cfg!(windows) {
        true => ["Start-Process \"C:\\Path\\To\\Program.exe\"", "Stop-Process -Name \"Program\" -ErrorAction SilentlyContinue"],
        false => ["/path/to/program &", "pkill program"],
    };
    let mut lines: Vec<String> = Vec::new();
    if !cfg!(windows) {
        lines.push("#!/usr/bin/env bash".into());
    }
    lines.extend(comments.into_iter().map(|c| format!("# {c}")));
    lines.push("#".into());
    lines.push("# Remove the # of a line to use it:".into());
    lines.extend(example.map(|e| format!("# {e}")));
    let end = if cfg!(windows) { "\r\n" } else { "\n" };
    lines.join(end) + end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(dir: &Path) -> AppPaths {
        AppPaths { config: dir.join("cfg"), cache: dir.join("cache") }
    }

    #[test]
    fn a_path_is_kept_until_cleared_and_other_keys_stay() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        assert_eq!(Hooks::load(&p), Hooks::default());
        std::fs::create_dir_all(&p.config).unwrap();
        std::fs::write(p.hooks(), r#"{"future": 1, "game-stop": "", "heronite-start": 3}"#).unwrap();
        let mut hooks = Hooks::load(&p);
        assert_eq!(hooks, Hooks::default(), "an empty path or another type is none");
        hooks.set(&p, Hook::GameStart, " /s/start.sh ").unwrap();
        assert_eq!(hooks.get(Hook::GameStart), Some("/s/start.sh"));
        assert_eq!(Hooks::load(&p), hooks);
        hooks.set(&p, Hook::GameStart, "").unwrap();
        assert_eq!(hooks.get(Hook::GameStart), None);
        assert_eq!(Hooks::load(&p), hooks);
        assert_eq!(json_store::read_value(&p.hooks()).unwrap()["future"], 1);
    }

    #[test]
    fn a_script_is_made_once_and_never_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        for hook in Hook::ALL {
            let script = create_script(&p, hook).unwrap();
            assert_eq!(script, script_path(&p, hook));
            assert!(is_own_script(&p, &script.to_string_lossy()));
            let body = std::fs::read_to_string(&script).unwrap();
            assert!(body.lines().all(|l| l.starts_with('#')), "does nothing yet: {body}");
            assert_eq!(body.contains("HERONITE_GAME_TITLE"), hook.is_game());
        }
        let script = script_path(&p, Hook::GameStart);
        std::fs::write(&script, "mine").unwrap();
        create_script(&p, Hook::GameStart).unwrap();
        assert_eq!(std::fs::read_to_string(&script).unwrap(), "mine");
        assert!(!is_own_script(&p, "/elsewhere/game-start.sh"));
        assert!(!is_own_script(&p, &p.hooks_dir().join("tool.exe").to_string_lossy()));
    }

    #[test]
    fn names_are_unique_and_read_back() {
        for hook in Hook::ALL {
            assert_eq!(Hook::parse(hook.name()), Some(hook));
        }
        assert_eq!(Hook::parse("nope"), None);
    }
}
