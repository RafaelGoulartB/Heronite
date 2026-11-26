//! The installed themes: `<data>/extensions/themes/<id>/` holds a theme's
//! files as they came and `install.json` ([`ThemeInstallRecord`]: when,
//! from where, the package's SHA-256, the list it came from). A folder is
//! replaced whole ([`heronite_package::store::atomic_install`]), so a crash
//! leaves the old theme or the new one, never half of each; [`recover`]
//! puts back what a crash interrupted.
//!
//! Switching themes is guarded too: [`mark_activating`] notes the theme
//! being applied before it is, [`clear_activating`] once it is drawn. A
//! note found at start ([`check_interrupted`]) means applying it did not
//! finish (it crashed the app): the app starts with its own look.

use std::path::{Path, PathBuf};

use heronite_data::paths::{AppPaths, DataPaths};
use heronite_data::temps::write_atomic;
use heronite_package::id::valid_id;
use heronite_package::store as folders;
use serde::{Deserialize, Serialize};

use crate::layout::LayoutTarget;
use crate::manifest::BaseScheme;
use crate::package::{self, ThemePackage, RECORD};
use crate::ThemeError;

/// `install.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ThemeInstallRecord {
    /// ISO 8601, UTC.
    pub installed_at: String,
    /// The file, folder or address it was installed from.
    pub from: String,
    /// [`ThemePackage::sha256`] of what was installed.
    pub sha256: String,
    pub version: String,
    /// The list it was installed from ([`crate::lists`]); none for a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<String>,
    /// Keys a later version wrote, kept as they are.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// What a package is, as the installer shows it before installing.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub license: Option<String>,
    pub homepage: Option<String>,
    pub tags: Vec<String>,
    pub base: BaseScheme,
    pub schemes: Vec<BaseScheme>,
    /// `(id, name)`.
    pub variants: Vec<(String, String)>,
    /// `(id, label)`.
    pub options: Vec<(String, String)>,
    pub layouts: Vec<LayoutTarget>,
    /// The families it brings.
    pub fonts: Vec<String>,
    /// It brings pictures (a background, images in layouts).
    pub has_images: bool,
    pub sha256: String,
    pub warnings: Vec<String>,
    /// The version installed now, if any.
    pub installed: Option<String>,
    pub action: InstallAction,
}

/// What installing a package would do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallAction {
    New,
    Upgrade,
    /// The same version again.
    Reinstall,
    /// An older version over a newer one.
    Downgrade,
}

impl InstallAction {
    /// Whether the user must confirm it.
    pub fn needs_confirmation(self) -> bool {
        matches!(self, Self::Reinstall | Self::Downgrade)
    }
}

/// What an install did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOutcome {
    pub id: String,
    pub version: String,
    pub dir: PathBuf,
    /// The version it replaced.
    pub replaced: Option<String>,
}

/// A theme installed, as found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledTheme {
    pub id: String,
    pub dir: PathBuf,
    /// From its manifest, or its record when the manifest no longer reads.
    pub name: String,
    pub version: String,
    pub record: Option<ThemeInstallRecord>,
    /// Why it no longer reads (a later build's theme, a file damaged).
    pub error: Option<String>,
}

impl InstalledTheme {
    /// The list it came from.
    pub fn list(&self) -> Option<&str> {
        self.record.as_ref()?.list.as_deref()
    }
}

pub fn root(paths: &DataPaths) -> PathBuf {
    paths.theme_extensions_dir()
}

pub fn read_record(dir: &Path) -> Option<ThemeInstallRecord> {
    serde_json::from_str(&std::fs::read_to_string(dir.join(RECORD)).ok()?).ok()
}

/// Puts back what an interrupted install left. Call it once at startup,
/// before the themes are listed.
pub fn recover(paths: &DataPaths) {
    folders::recover(&root(paths));
}

fn info_of(paths: &DataPaths, pkg: &ThemePackage) -> ThemeInfo {
    let m = &pkg.manifest;
    let installed = installed_version(paths, &m.id);
    let action = match installed.as_deref().and_then(|v| semver::Version::parse(v).ok()) {
        None if installed.is_none() => InstallAction::New,
        None => InstallAction::Upgrade,
        Some(have) if m.version > have => InstallAction::Upgrade,
        Some(have) if m.version == have => InstallAction::Reinstall,
        Some(_) => InstallAction::Downgrade,
    };
    ThemeInfo {
        id: m.id.clone(),
        name: m.name.clone(),
        version: m.version.to_string(),
        author: m.author.clone(),
        description: m.description.clone(),
        license: m.license.clone(),
        homepage: m.homepage.clone(),
        tags: m.tags.clone(),
        base: m.base,
        schemes: m.schemes.clone(),
        variants: m.variants.iter().map(|v| (v.id.clone(), v.name.clone())).collect(),
        options: m.options.iter().map(|o| (o.id().to_owned(), o.label().to_owned())).collect(),
        layouts: pkg.layouts.keys().copied().collect(),
        fonts: m.fonts.specs().iter().map(|(_, s)| s.family.clone()).collect(),
        has_images: pkg.files.iter().any(|(n, _)| n.starts_with("images/")),
        sha256: pkg.sha256.clone(),
        warnings: pkg.warnings.clone(),
        installed,
        action,
    }
}

fn installed_version(paths: &DataPaths, id: &str) -> Option<String> {
    if !valid_id(id) {
        return None;
    }
    let dir = root(paths).join(id);
    if !dir.is_dir() {
        return None;
    }
    let from_manifest = std::fs::read_to_string(dir.join(package::MANIFEST))
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| t.get("version")?.as_str().map(str::to_owned));
    Some(from_manifest.or_else(|| read_record(&dir).map(|r| r.version)).unwrap_or_default())
}

/// Reads and checks the package at `path` (a folder or a zip) and says what
/// installing it would do. Nothing is written.
pub fn inspect(paths: &DataPaths, path: &Path) -> Result<ThemeInfo, ThemeError> {
    Ok(info_of(paths, &package::read(path)?))
}

/// What [`inspect`] says of a package already read.
pub fn inspect_package(paths: &DataPaths, pkg: &ThemePackage) -> ThemeInfo {
    info_of(paths, pkg)
}

/// Installs the package at `path` as a file the user chose. The same or an
/// older version than the installed one needs `confirmed`.
pub fn install(paths: &DataPaths, path: &Path, confirmed: bool) -> Result<InstallOutcome, ThemeError> {
    let pkg = package::read(path)?;
    install_package(paths, &pkg, &path.display().to_string(), None, confirmed)
}

/// Installs the package at `path` the user approved after [`inspect`]
/// showed `sha256`: refused when the file changed in between.
pub fn install_approved(paths: &DataPaths, path: &Path, sha256: &str) -> Result<InstallOutcome, ThemeError> {
    install_approved_as(paths, path, sha256, &path.display().to_string())
}

/// [`install_approved`], recording `from` as where the theme came from (a
/// repository's page, for a theme taken from one into the cache).
pub fn install_approved_as(paths: &DataPaths, path: &Path, sha256: &str, from: &str) -> Result<InstallOutcome, ThemeError> {
    let pkg = package::read(path)?;
    if pkg.sha256 != sha256 {
        return Err(ThemeError::Changed);
    }
    install_package(paths, &pkg, from, None, true)
}

/// Writes `pkg` as the installed theme of its id, replacing the one there.
/// `from`: where it came from; `list`: the list, if any.
pub fn install_package(
    paths: &DataPaths,
    pkg: &ThemePackage,
    from: &str,
    list: Option<&str>,
    confirmed: bool,
) -> Result<InstallOutcome, ThemeError> {
    let m = &pkg.manifest;
    if !m.supported() {
        return Err(ThemeError::NewerApi(m.api));
    }
    let info = info_of(paths, pkg);
    if info.action.needs_confirmation() && !confirmed {
        return Err(ThemeError::NeedsConfirmation { installed: info.installed.unwrap_or_default(), offered: info.version });
    }
    let record = ThemeInstallRecord {
        installed_at: heronite_metadata::util::now_iso(),
        from: from.to_owned(),
        sha256: pkg.sha256.clone(),
        version: m.version.to_string(),
        list: list.map(str::to_owned),
        extra: Default::default(),
    };
    let text = serde_json::to_string_pretty(&record).map_err(|e| ThemeError::Io(e.to_string()))?;
    let mut files = pkg.files.clone();
    files.retain(|(n, _)| n != RECORD);
    files.push((RECORD.to_owned(), text.into_bytes()));
    let dir = folders::atomic_install(&root(paths), &m.id, &files)?;
    Ok(InstallOutcome { id: m.id.clone(), version: m.version.to_string(), dir, replaced: info.installed })
}

/// Deletes the installed theme `id`; `false` when there was none.
pub fn remove(paths: &DataPaths, id: &str) -> Result<bool, ThemeError> {
    Ok(folders::delete(&root(paths), id)?)
}

/// Every installed theme, by id; one that no longer reads is listed with
/// why. Only reads (see [`recover`]).
pub fn list_installed(paths: &DataPaths) -> Vec<InstalledTheme> {
    folders::folders(&root(paths))
        .into_iter()
        .map(|(id, dir)| {
            let record = read_record(&dir);
            match package::read_installed(&dir) {
                Ok(pkg) if pkg.manifest.id == id => InstalledTheme {
                    id,
                    dir,
                    name: pkg.manifest.name.clone(),
                    version: pkg.manifest.version.to_string(),
                    record,
                    error: None,
                },
                other => {
                    let error = match other {
                        Ok(pkg) => format!("its folder is {id} but its id is \"{}\"", pkg.manifest.id),
                        Err(e) => e.to_string(),
                    };
                    let version = record.as_ref().map(|r| r.version.clone()).unwrap_or_default();
                    InstalledTheme { name: id.clone(), id, dir, version, record, error: Some(error) }
                }
            }
        })
        .collect()
}

/// Reads the installed theme `id`, checked as any package is.
pub fn load_installed(paths: &DataPaths, id: &str) -> Result<ThemePackage, ThemeError> {
    if !valid_id(id) {
        return Err(ThemeError::NotInstalled(id.to_owned()));
    }
    let dir = root(paths).join(id);
    if !dir.is_dir() {
        return Err(ThemeError::NotInstalled(id.to_owned()));
    }
    let pkg = package::read_installed(&dir)?;
    if pkg.manifest.id != id {
        return Err(ThemeError::Manifest(format!("the folder {id} holds the theme \"{}\"", pkg.manifest.id)));
    }
    Ok(pkg)
}

/// `theme-activating.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Activating {
    id: String,
    at: String,
}

/// Notes that the theme `id` is about to be applied (see the module).
pub fn mark_activating(app_paths: &AppPaths, id: &str) -> Result<(), ThemeError> {
    let file = app_paths.theme_activating();
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let note = Activating { id: id.to_owned(), at: heronite_metadata::util::now_iso() };
    let text = serde_json::to_string(&note).map_err(|e| ThemeError::Io(e.to_string()))?;
    write_atomic(&file, text.as_bytes(), None)?;
    Ok(())
}

/// The theme was applied: forgets the note.
pub fn clear_activating(app_paths: &AppPaths) {
    let _ = std::fs::remove_file(app_paths.theme_activating());
}

/// The theme whose applying did not finish last time, if any: the note
/// [`mark_activating`] left (an unreadable note names no theme but still
/// counts, as `""`). The note stays until [`clear_activating`].
pub fn check_interrupted(app_paths: &AppPaths) -> Option<String> {
    let text = std::fs::read_to_string(app_paths.theme_activating()).ok()?;
    Some(serde_json::from_str::<Activating>(&text).map(|a| a.id).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::tests::MINIMAL;

    fn theme(dir: &Path, version: &str) -> PathBuf {
        let path = dir.join(format!("nord-{version}"));
        std::fs::create_dir_all(path.join("layouts")).unwrap();
        std::fs::write(path.join("theme.toml"), MINIMAL.replace("1.0.0", version)).unwrap();
        path
    }

    #[test]
    fn install_replace_list_and_remove() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(tmp.path().join("data"));
        let v1 = theme(tmp.path(), "1.0.0");
        assert_eq!(inspect(&paths, &v1).unwrap().action, InstallAction::New);
        let out = install(&paths, &v1, false).unwrap();
        assert_eq!((out.id.as_str(), out.version.as_str(), out.replaced), ("nord", "1.0.0", None));
        assert_eq!(out.dir, paths.theme_extensions_dir().join("nord"));
        let record = read_record(&out.dir).unwrap();
        assert_eq!(record.version, "1.0.0");
        assert_eq!(record.list, None);
        assert!(heronite_package::id::is_sha256(&record.sha256));

        assert_eq!(inspect(&paths, &v1).unwrap().action, InstallAction::Reinstall);
        assert!(matches!(install(&paths, &v1, false), Err(ThemeError::NeedsConfirmation { .. })));
        install(&paths, &v1, true).unwrap();
        let v2 = theme(tmp.path(), "2.0.0");
        let info = inspect(&paths, &v2).unwrap();
        assert_eq!((info.action, info.installed.as_deref()), (InstallAction::Upgrade, Some("1.0.0")));
        assert_eq!(install(&paths, &v2, false).unwrap().replaced.as_deref(), Some("1.0.0"));
        assert_eq!(inspect(&paths, &v1).unwrap().action, InstallAction::Downgrade);

        let listed = list_installed(&paths);
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].id.as_str(), listed[0].version.as_str(), listed[0].error.as_ref()), ("nord", "2.0.0", None));
        let pkg = load_installed(&paths, "nord").unwrap();
        assert!(pkg.file(RECORD).is_none(), "the record is not one of the theme's files");
        assert!(matches!(load_installed(&paths, "missing"), Err(ThemeError::NotInstalled(_))));
        assert!(matches!(load_installed(&paths, "../etc"), Err(ThemeError::NotInstalled(_))));

        assert!(remove(&paths, "nord").unwrap());
        assert!(!remove(&paths, "nord").unwrap());
        assert!(list_installed(&paths).is_empty());
    }

    #[test]
    fn approving_installs_only_what_was_shown() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(tmp.path().join("data"));
        let v1 = theme(tmp.path(), "1.0.0");
        let shown = inspect(&paths, &v1).unwrap().sha256;
        std::fs::write(v1.join("README.md"), "changed").unwrap();
        assert_eq!(install_approved(&paths, &v1, &shown), Err(ThemeError::Changed));
        let shown = inspect(&paths, &v1).unwrap().sha256;
        assert!(install_approved(&paths, &v1, &shown).is_ok());
    }

    #[test]
    fn a_damaged_theme_is_listed_with_why_and_a_crash_is_recovered() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(tmp.path().join("data"));
        install(&paths, &theme(tmp.path(), "1.0.0"), false).unwrap();
        let dir = paths.theme_extensions_dir().join("nord");
        std::fs::write(dir.join("theme.toml"), "id = \"nord\"\napi = 9").unwrap();
        let listed = list_installed(&paths);
        assert!(listed[0].error.is_some());
        assert_eq!(listed[0].version, "1.0.0", "from the record");
        // A folder named for another id.
        std::fs::create_dir_all(paths.theme_extensions_dir().join("other")).unwrap();
        std::fs::write(paths.theme_extensions_dir().join("other/theme.toml"), MINIMAL).unwrap();
        assert!(list_installed(&paths)[1].error.as_ref().unwrap().contains("its id"));
        assert!(load_installed(&paths, "other").is_err());
        // An install that crashed between its renames is put back.
        std::fs::rename(&dir, paths.theme_extensions_dir().join(".old-nord-1-2")).unwrap();
        std::fs::create_dir_all(paths.theme_extensions_dir().join(".tmp-nord-1-2")).unwrap();
        recover(&paths);
        assert!(dir.is_dir());
        assert!(!paths.theme_extensions_dir().join(".tmp-nord-1-2").exists());
    }

    #[test]
    fn the_crash_guard() {
        let tmp = tempfile::tempdir().unwrap();
        let app = AppPaths { config: tmp.path().join("cfg"), cache: tmp.path().join("cache") };
        assert_eq!(check_interrupted(&app), None);
        mark_activating(&app, "neon-arcade").unwrap();
        assert_eq!(check_interrupted(&app).as_deref(), Some("neon-arcade"));
        assert_eq!(check_interrupted(&app).as_deref(), Some("neon-arcade"), "it stays until cleared");
        clear_activating(&app);
        assert_eq!(check_interrupted(&app), None);
        clear_activating(&app);
        std::fs::write(app.theme_activating(), "garbage").unwrap();
        assert_eq!(check_interrupted(&app).as_deref(), Some(""), "a damaged note still counts");
    }
}
