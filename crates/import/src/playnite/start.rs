//! How a Playnite game starts without Playnite: its first play action, a
//! program (`File`) or one of Playnite's emulators (`Emulator`), the way
//! Playnite's `GenericPlayController` starts them.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{absolute, key, Install};
use crate::litedb::{Bson, Document};
use crate::transfer::{Rom, Start};

const PROGRAM_DEPTH: usize = 5;

#[derive(Debug, Clone, Default)]
pub(super) struct Vars(Vec<(&'static str, String)>);

impl Vars {
    pub(super) fn of(d: &Document, install: &Install, folder: Option<&Path>, platform: Option<&str>) -> Self {
        let text = |v: Option<&str>| v.unwrap_or_default().to_string();
        let mut vars = Vec::new();
        if let Some(folder) = folder {
            vars.push(("InstallDir", folder.to_string_lossy().into_owned()));
            vars.push(("InstallDirName", folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
        }
        vars.extend([
            ("PlayniteDir", install.program.to_string_lossy().into_owned()),
            ("Name", text(d.str("Name").map(str::trim))),
            ("Platform", text(platform)),
            ("GameId", text(d.str("GameId"))),
            ("DatabaseId", d.guid("_id").unwrap_or_default()),
            ("PluginId", d.guid("PluginId").unwrap_or_default()),
            ("Version", text(d.str("Version"))),
        ]);
        Vars(vars)
    }

    fn with_emulator(&self, dir: &str) -> Self {
        let mut vars = self.clone();
        vars.0.push(("EmulatorDir", dir.to_string()));
        vars
    }

    pub(super) fn expand(&self, text: &str) -> String {
        let mut out = text.trim().to_string();
        for (name, value) in &self.0 {
            out = out.replace(&format!("{{{name}}}"), value);
        }
        out
    }
}

fn resolved(path: &str) -> bool {
    !path.to_ascii_lowercase().contains("{installdir")
}

#[derive(Debug, Clone, Default)]
pub(super) struct Emulator {
    pub name: String,
    /// Its folder (`InstallDir`).
    pub dir: Option<PathBuf>,
    config: Option<String>,
    custom: Vec<Custom>,
    builtin: Vec<Builtin>,
}

#[derive(Debug, Clone)]
struct Custom {
    id: String,
    executable: String,
    arguments: String,
    /// Started by a script instead of its program.
    script: bool,
}

#[derive(Debug, Clone)]
struct Builtin {
    id: String,
    profile: String,
    /// `Some`: these arguments instead of the definition's.
    arguments: Option<String>,
}

fn id_of(d: &Document) -> Option<String> {
    d.str("_id").or_else(|| d.str("Id")).map(str::to_string)
}

fn documents<'a>(d: &'a Document, field: &str) -> impl Iterator<Item = &'a Document> {
    let items = match d.get(field) {
        Some(Bson::Array(items)) => items.as_slice(),
        _ => &[],
    };
    items.iter().filter_map(|b| match b {
        Bson::Document(d) => Some(d),
        _ => None,
    })
}

impl Emulator {
    pub(super) fn read(d: &Document, program: &Path) -> Self {
        let text = |d: &Document, k: &str| d.str(k).unwrap_or_default().to_string();
        Emulator {
            name: text(d, "Name"),
            dir: d.str("InstallDir").and_then(|dir| absolute(&dir.trim().replace("{PlayniteDir}", &program.to_string_lossy()))),
            config: d.str("BuiltInConfigId").map(str::to_string),
            custom: documents(d, "CustomProfiles")
                .filter_map(|p| {
                    Some(Custom {
                        id: id_of(p)?,
                        executable: text(p, "Executable"),
                        arguments: text(p, "Arguments"),
                        script: p.str("StartupScript").is_some_and(|s| !s.trim().is_empty()),
                    })
                })
                .collect(),
            builtin: documents(d, "BuiltinProfiles")
                .filter_map(|p| {
                    Some(Builtin {
                        id: id_of(p)?,
                        profile: p.str("BuiltInProfileName")?.to_string(),
                        arguments: (p.bool("OverrideDefaultArgs") == Some(true)).then(|| text(p, "CustomArguments")),
                    })
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Definition {
    executable: String,
    arguments: String,
}

pub(super) struct Resolver<'a> {
    install: &'a Install,
    pub emulators: HashMap<String, Emulator>,
    definitions: OnceCell<Vec<Value>>,
    programs: RefCell<HashMap<(PathBuf, String), Option<PathBuf>>>,
}

impl<'a> Resolver<'a> {
    pub(super) fn new(install: &'a Install, emulators: HashMap<String, Emulator>) -> Self {
        Resolver { install, emulators, definitions: OnceCell::new(), programs: RefCell::default() }
    }

    fn definition(&self, config: &str, profile: &str) -> Option<Definition> {
        let definitions = self.definitions.get_or_init(|| read_definitions(&self.install.program.join("Emulation").join("Emulators")));
        let def = definitions.iter().find(|d| d.get("Id").and_then(Value::as_str) == Some(config))?;
        let p = def.get("Profiles")?.as_array()?.iter().find(|p| p.get("Name").and_then(Value::as_str) == Some(profile))?;
        if p.get("ScriptStartup").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        let text = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
        Some(Definition { executable: text("StartupExecutable")?, arguments: text("StartupArguments").unwrap_or_default() })
    }

    fn program(&self, dir: &Path, pattern: &str) -> Option<PathBuf> {
        let key = (dir.to_path_buf(), pattern.to_string());
        if let Some(found) = self.programs.borrow().get(&key) {
            return found.clone();
        }
        let found = find_program(dir, pattern);
        self.programs.borrow_mut().insert(key, found.clone());
        found
    }

    pub(super) fn start(&self, d: &Document, vars: &Vars) -> Option<(usize, Start)> {
        let (index, play) = documents(d, "GameActions").enumerate().find(|(_, a)| a.bool("IsPlayAction") == Some(true))?;
        let start = match play.str("Type")? {
            "File" => program_start(play, vars)?,
            "Emulator" => self.emulator_start(play, d, vars)?,
            _ => return None,
        };
        Some((index, start))
    }

    fn emulator_start(&self, play: &Document, d: &Document, vars: &Vars) -> Option<Start> {
        let emulator = self.emulators.get(&play.guid("EmulatorId")?)?;
        let profile = play.str("EmulatorProfileId")?;
        let dir = emulator.dir.as_deref();
        let vars = vars.with_emulator(&dir.map(|d| d.to_string_lossy().into_owned()).unwrap_or_default());
        let (program, defaults) = if let Some(p) = emulator.custom.iter().find(|p| p.id == profile) {
            if p.script {
                return None;
            }
            (absolute(&vars.expand(&p.executable))?, p.arguments.clone())
        } else {
            let p = emulator.builtin.iter().find(|p| p.id == profile)?;
            let def = self.definition(emulator.config.as_deref()?, &p.profile)?;
            (self.program(dir?, &def.executable)?, p.arguments.clone().unwrap_or(def.arguments))
        };
        let args = if play.bool("OverrideDefaultArgs") == Some(true) {
            play.str("Arguments").unwrap_or_default().to_string()
        } else {
            [defaults.as_str(), play.str("AdditionalArguments").unwrap_or_default()]
                .iter()
                .map(|a| a.trim())
                .filter(|a| !a.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        };
        // A ROM's relative path is relative to the emulator's program, where
        // Playnite starts it.
        let from = program.parent().unwrap_or(Path::new(""));
        let roms: Vec<Rom> = documents(d, "Roms")
            .filter_map(|r| {
                let path = vars.expand(r.str("Path")?);
                if !resolved(&path) {
                    return None;
                }
                let path = absolute(&path).unwrap_or_else(|| from.join(path.trim()));
                Some(Rom {
                    name: r.str("Name").map(str::trim).filter(|n| !n.is_empty()).map(str::to_string),
                    path: path.to_string_lossy().into_owned(),
                })
            })
            .filter(|r| !r.path.trim().is_empty())
            .collect();
        if roms.is_empty() {
            return None;
        }
        Some(Start::Emulator {
            name: emulator.name.clone(),
            program: program.to_string_lossy().into_owned(),
            args: shlex_literal(&vars.expand(&args)),
            roms,
        })
    }
}

pub(super) fn link(d: &Document, vars: &Vars) -> Option<String> {
    let play = documents(d, "GameActions").find(|a| a.bool("IsPlayAction") == Some(true))?;
    if play.str("Type")? != "URL" {
        return None;
    }
    let url = vars.expand(play.str("Path")?);
    (url.contains("://") && !url.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'')).then_some(url)
}

pub(super) fn shlex_literal(text: &str) -> String {
    text.replace('\\', "\\\\")
}

fn program_start(play: &Document, vars: &Vars) -> Option<Start> {
    let working_dir = play.str("WorkingDir").map(|w| vars.expand(w)).filter(|w| resolved(w)).and_then(|w| absolute(&w));
    let path = vars.expand(play.str("Path")?);
    if !resolved(&path) {
        return None;
    }
    let path = match absolute(&path) {
        Some(p) => p,
        None => working_dir.as_ref()?.join(path.trim()),
    };
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "exe" | "bat" | "cmd") {
        return None;
    }
    let args = vars.expand(play.str("Arguments").unwrap_or_default());
    let working_dir = working_dir.filter(|w| path.parent().is_none_or(|p| key(p) != key(w))).map(|w| w.to_string_lossy().into_owned());
    Some(Start::Program { path: path.to_string_lossy().into_owned(), args, working_dir })
}

pub(super) fn play_index(d: &Document) -> Option<usize> {
    documents(d, "GameActions").position(|a| a.bool("IsPlayAction") == Some(true))
}

pub(super) fn other_actions(d: &Document, play: Option<usize>, vars: &Vars) -> Vec<heronite_data::game_actions::Action> {
    use heronite_data::game_actions::{Action, ActionKind};
    let actions = documents(d, "GameActions").enumerate().filter(|(i, _)| Some(*i) != play).filter_map(|(_, a)| {
        let name = a.str("Name").map(str::trim).filter(|n| !n.is_empty())?.to_string();
        let (kind, target, args) = match a.str("Type")? {
            "File" => match program_start(a, vars)? {
                Start::Program { path, args, .. } => (ActionKind::Program, path, args),
                Start::Emulator { .. } => return None,
            },
            "URL" => (ActionKind::Open, Some(vars.expand(a.str("Path")?)).filter(|u| resolved(u))?, String::new()),
            _ => return None,
        };
        let counts_as_playing = kind == ActionKind::Program && a.bool("IsPlayAction") == Some(true);
        Some(Action { id: String::new(), name, kind, target, args, counts_as_playing })
    });
    crate::transfer::with_ids(actions.filter(|a| !a.target.trim().is_empty()).collect())
}

fn read_definitions(dir: &Path) -> Vec<Value> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| {
            let file = e.path().join("emulator.yaml");
            let text = std::fs::read_to_string(&file).ok()?;
            serde_saphyr::from_str::<Value>(text.trim_start_matches('\u{feff}'))
                .inspect_err(|err| log::debug!("Reading {}: {err}", file.display()))
                .ok()
        })
        .collect()
}

fn find_program(dir: &Path, pattern: &str) -> Option<PathBuf> {
    let pattern = regex::RegexBuilder::new(pattern).case_insensitive(true).build().ok()?;
    let mut level = vec![dir.to_path_buf()];
    for _ in 0..PROGRAM_DEPTH {
        let mut next = Vec::new();
        for folder in &level {
            let Ok(entries) = std::fs::read_dir(folder) else { continue };
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let Ok(kind) = e.file_type() else { continue };
                if kind.is_dir() {
                    next.push(e.path());
                } else if pattern.is_match(&e.file_name().to_string_lossy()) {
                    return Some(e.path());
                }
            }
        }
        level = next;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_emulators_program_is_found_by_its_pattern() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("bin/x64")).unwrap();
        std::fs::write(d.path().join("readme.txt"), b"").unwrap();
        std::fs::write(d.path().join("bin/x64/DuckStation-Qt-x64-ReleaseLTCG.exe"), b"").unwrap();
        let found = find_program(d.path(), r"^duckstation-qt-x64-ReleaseLTCG\.exe$");
        assert_eq!(found, Some(d.path().join("bin/x64/DuckStation-Qt-x64-ReleaseLTCG.exe")));
        assert_eq!(find_program(d.path(), r"^retroarch\.exe$"), None);
        assert_eq!(find_program(d.path(), "(unclosed"), None);
    }
}
