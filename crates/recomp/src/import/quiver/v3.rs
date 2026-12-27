//! Quiver 3 keeps its library in `apps.json`, including apps the player never installed.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::import::{is_clean, Entry};
use crate::{files, Os, Ref, Source};

fn json(path: &Path) -> Option<Value> {
    // Quiver 3 can write a UTF-8 byte order mark, particularly in settings.json.
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).ok()
}

/// Quiver 3 wrote both camelCase and PascalCase.
fn get<'a>(doc: &'a Value, key: &str) -> Option<&'a Value> {
    doc.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
}

fn field<'a>(doc: &'a Value, key: &str) -> Option<&'a str> {
    get(doc, key)?.as_str().map(str::trim).filter(|s| !s.is_empty())
}

/// Relative paths are based at the library or the Windows launcher's `current` folder.
fn resolve(data: &Path, path: &str) -> PathBuf {
    let folder = data.join(path);
    if cfg!(windows) && Path::new(path).is_relative() && !folder.is_dir() {
        return data.join("current").join(path);
    }
    folder
}

fn text(path: &Path) -> Option<String> {
    let contents = fs::read_to_string(path).ok()?;
    let value = contents.trim_start_matches('\u{feff}').trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// A choice in the game's folder is a hint, so a missing or invalid program still gets the usual search.
fn selected(folder: &Path) -> Option<String> {
    let path = folder.join(text(&folder.join("selected_executable.txt"))?);
    let relative = path.strip_prefix(folder).ok()?;
    (is_clean(&path) && path.is_file()).then(|| relative.to_string_lossy().replace('\\', "/"))
}

pub(super) fn read(data: &Path) -> Vec<Entry> {
    let library = json(&data.join("apps.json"));
    let Some(apps) = library.as_ref().and_then(|v| get(v, "apps")).and_then(Value::as_array) else { return vec![] };
    let settings = json(&data.join("settings.json")).unwrap_or_default();
    let configured = field(&settings, "appsPath").map(|p| resolve(data, p));
    let mut entries = Vec::new();
    for app in apps {
        let reference = field(app, "catalogEntryId").map(|id| Ref { source: Source::Quiver, id: id.into() });
        let source = field(app, "repositorySource").unwrap_or("github").to_ascii_lowercase();
        let repo = field(app, "repository").filter(|_| matches!(source.as_str(), "github" | "gitlab"));
        let Some(id) = reference.as_ref().map(|r| r.id.clone()).or_else(|| repo.map(|r| format!("{source}:{r}"))) else { continue };
        let repo = repo.map(|r| format!("https://{source}.com/{r}")).unwrap_or_default();
        for folder in folders(data, configured.as_deref(), app) {
            // Quiver 4 can update this copy in place, leaving the old version.txt behind.
            let version = text(&folder.join(".quiver-version")).or_else(|| text(&folder.join("version.txt")));
            entries.push(Entry {
                id: id.clone(),
                reference: reference.clone(),
                repo: repo.clone(),
                // As with Quiver 4, only a match in a catalogue identifies a recomp.
                name: String::new(),
                game: String::new(),
                version: version.filter(|v| !v.eq_ignore_ascii_case("unknown")).unwrap_or_default(),
                programs: selected(&folder).into_iter().collect(),
                folder,
                os: Os::THIS,
                program: None,
                asset: String::new(),
                sha256: String::new(),
                files: None,
                at: 0,
                prefix: None,
                played: 0,
                last_played: 0,
                sessions: Vec::new(),
            });
        }
    }
    entries
}

/// Changing AppsPath didn't move existing games. Try each location in order until one has a program.
fn folders(data: &Path, configured: Option<&Path>, app: &Value) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    if let Some(path) = field(app, "installPath").filter(|p| Path::new(p).file_name().is_some()) {
        folders.push(resolve(data, path));
    }
    if let Some(name) = field(app, "folderName").filter(|n| files::is_file_name(n)) {
        folders.extend(configured.map(|p| p.join(name)));
        folders.push(data.join("Apps").join(name));
    }
    folders.dedup();
    folders.retain(|dir| {
        is_clean(dir)
            && dir.is_dir()
            && !["install-incomplete.txt", "windows-installer.json", "flatpak-install.json"].iter().any(|name| dir.join(name).exists())
    });
    folders
}
