//! Paths in a save set are portable, slash-separated and prefixed with the store's location name.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{bail, ensure, Context, Result};
use heronite_data::DataPaths;

use super::vault::{hash, plain, sync_parent, Vault};
use super::{Files, Item};

pub type Folders = BTreeMap<String, PathBuf>;

/// Reject both platforms' separators, Windows aliases, drive paths and alternate data streams, even on Linux.
pub fn valid_component(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    !name.is_empty()
        && !(name.starts_with(".heronite-save-") && name.ends_with(".tmp"))
        && !name.ends_with(['.', ' '])
        && !name.contains(['\\', '/', ':', '<', '>', '"', '|', '?', '*'])
        && !name.chars().any(char::is_control)
        && !matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !((base.starts_with("COM") || base.starts_with("LPT"))
            && matches!(&base[3..], "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
}

pub fn valid_relative(path: &str) -> bool {
    path.split('/').count() <= 64 && path.split('/').all(valid_component)
}

/// Wine can redirect a known folder such as Documents. A store-supplied suffix must never
/// follow a link out of that folder, including a junction partway through the suffix.
pub fn checked_subfolder(base: &Path, rel: &str) -> Result<PathBuf> {
    ensure!(base.is_absolute() && valid_relative(rel), "Invalid save subfolder");
    let mut path = base.to_owned();
    for part in rel.split('/') {
        // Wine uses Windows casing rules. Do not create a second, apparently
        // empty save directory next to an existing one with different spelling.
        #[cfg(unix)]
        let part = {
            let mut actual = None;
            if path.try_exists()? {
                let expected = part.to_lowercase();
                for entry in fs::read_dir(&path)? {
                    let name = entry?.file_name();
                    if name.to_str().is_some_and(|s| s.to_lowercase() == expected) {
                        ensure!(actual.is_none(), "Ambiguous save subfolder");
                        actual = Some(name);
                    }
                }
            }
            actual.unwrap_or_else(|| part.into())
        };
        path.push(part);
        if let Some(meta) = optional(&path)? {
            ensure!(meta.is_dir(), "Expected a save directory");
        }
    }
    Ok(path)
}

fn resolved(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute() && !path.components().any(|c| c == Component::ParentDir), "Invalid save folder");
    // A Wine prefix may redirect Documents. Resolve existing ancestors and pin the actual
    // destination, including the missing tail, before the player sees the comparison.
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => {
                let mut resolved = ancestor.canonicalize()?;
                ensure!(resolved.is_dir(), "Expected a save directory");
                // Windows canonical paths can be verbatim. Append native components,
                // never a slash-delimited suffix or an empty trailing separator.
                for component in path.strip_prefix(ancestor)?.components() {
                    let Component::Normal(part) = component else { bail!("Invalid save folder component") };
                    resolved.push(part);
                }
                return Ok(resolved);
            }
        }
    }
    bail!("No accessible parent for save folder")
}

/// Windows can report the spelling stored by NTFS instead of the one the store supplied.
fn path_key(path: &Path) -> Cow<'_, Path> {
    if cfg!(windows) {
        Cow::Owned(PathBuf::from(path.to_string_lossy().to_lowercase()))
    } else {
        Cow::Borrowed(path)
    }
}

pub(super) fn identity(roots: &Folders) -> Folders {
    roots.iter().map(|(name, path)| (name.clone(), path_key(path).into_owned())).collect()
}

pub(super) fn resolve(paths: &DataPaths, folders: &Folders) -> Result<Folders> {
    ensure!(!folders.is_empty(), "No save locations");
    let data = resolved(&paths.root)?;
    let home = resolved(Path::new(&crate::probe::dirs_home())).ok();
    let mut roots = Folders::new();
    let mut names = HashSet::new();
    for (name, path) in folders {
        ensure!(valid_component(name) && names.insert(name.to_lowercase()), "Invalid or ambiguous save location name");
        if let Some(meta) = optional(path)? {
            ensure!(meta.is_dir(), "Expected a save directory");
        }
        let root = resolved(path)?;
        let key = path_key(&root);
        ensure!(
            root.parent().and_then(Path::parent).is_some()
                && !path_key(&data).starts_with(&key)
                && !key.starts_with(path_key(&data))
                && !home.as_ref().is_some_and(|h| path_key(h).starts_with(&key))
                && !roots.values().any(|other| key.starts_with(path_key(other)) || path_key(other).starts_with(&key)),
            "Unsafe or overlapping save folders"
        );
        roots.insert(name.clone(), root);
    }
    Ok(roots)
}

/// Windows games use the destination's existing spelling on NTFS and under Wine.
/// The original keys remain in each protected copy. Validation rejects ambiguous sets.
fn windows_names(source: &Files, target: &Files) -> Files {
    let mut names = HashMap::new();
    for key in target.keys() {
        for end in key.match_indices('/').map(|(i, _)| i).chain([key.len()]) {
            names.insert(key[..end].to_lowercase(), &key[..end]);
        }
    }
    source
        .iter()
        .map(|(key, file)| {
            let mut name = key.clone();
            for end in std::iter::once(key.len()).chain(key.rmatch_indices('/').map(|(i, _)| i)) {
                if let Some(existing) = names.get(&key[..end].to_lowercase()) {
                    name.replace_range(..end, existing);
                    break;
                }
            }
            (name, file.clone())
        })
        .collect()
}

pub(super) fn names_for<'a>(source: &'a Files, target: &Files) -> Cow<'a, Files> {
    if !target.is_empty() && !source.is_empty() && !source.keys().eq(target.keys()) {
        Cow::Owned(windows_names(source, target))
    } else {
        Cow::Borrowed(source)
    }
}

pub(super) fn same(a: &Files, b: &Files) -> bool {
    a == b || (a.len() == b.len() && names_for(a, b).as_ref() == b)
}

/// Equivalent paths on a case-insensitive drive cannot represent two different files.
pub(super) fn validate(roots: &Folders, files: &Files, include: &dyn Fn(&str) -> bool) -> Result<()> {
    ensure!(files.len() <= 100_000, "Too many save files");
    let mut names = HashSet::new();
    let mut dirs = HashMap::new();
    for key in files.keys() {
        let (location, rel) = key.split_once('/').context("Invalid save path")?;
        ensure!(roots.contains_key(location) && valid_relative(rel) && include(rel), "Unexpected file in save set: {key}");
        ensure!(names.insert(key.to_lowercase()), "Duplicate save file");
        for (index, _) in key.match_indices('/') {
            let dir = &key[..index];
            ensure!(dirs.insert(dir.to_lowercase(), dir).is_none_or(|d| d == dir), "Ambiguous save directory");
        }
    }
    ensure!(!dirs.keys().any(|dir| names.contains(dir)), "Save file also used as a folder");
    Ok(())
}

fn optional(path: &Path) -> Result<Option<fs::Metadata>> {
    match plain(path) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn read(path: &Path, vault: Option<&Vault>) -> Result<Option<Item>> {
    let Some(meta) = optional(path)? else { return Ok(None) };
    ensure!(meta.is_file(), "A folder is in the way of a save");
    let modified = meta.modified()?.duration_since(UNIX_EPOCH).ok().map(|t| t.as_secs() as i64);
    let input = File::open(path)?;
    let item = if let Some(vault) = vault {
        vault.put(input, modified)?
    } else {
        let (digest, size) = hash(input, io::sink())?;
        Item { digest, size, modified }
    };
    ensure!(item.size == meta.len() && plain(path)?.modified()? == meta.modified()?, "Save changed while reading");
    Ok(Some(item))
}

pub(super) fn scan(roots: &Folders, include: &dyn Fn(&str) -> bool, vault: Option<&Vault>) -> Result<Files> {
    let mut files = Files::new();
    for (location, root) in roots {
        if optional(root)?.is_none() {
            continue;
        }
        let mut stack = vec![(root.clone(), String::new())];
        while let Some((dir, prefix)) = stack.pop() {
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let path = entry.path();
                let name = entry.file_name().into_string().map_err(|_| anyhow::anyhow!("Non-UTF-8 save filename"))?;
                // A crash between staging and rename can leave a partial temporary file.
                if name.starts_with(".heronite-save-") && name.ends_with(".tmp") {
                    continue;
                }
                let rel = format!("{prefix}{name}");
                if entry.file_type()?.is_dir() {
                    let prefix = format!("{rel}/");
                    if include(&prefix) {
                        ensure!(valid_relative(&rel) && plain(&path)?.is_dir(), "Unsafe directory in save folder");
                        stack.push((path, prefix));
                    }
                } else if include(&rel) {
                    ensure!(valid_relative(&rel), "Unsafe filename in save folder");
                    ensure!(files.len() < 100_000, "Too many save files");
                    files.insert(format!("{location}/{rel}"), read(&path, vault)?.context("Save disappeared")?);
                }
            }
        }
    }
    validate(roots, &files, include)?;
    Ok(files)
}

fn destination(roots: &Folders, key: &str) -> Result<PathBuf> {
    let (name, rel) = key.split_once('/').context("Invalid save path")?;
    ensure!(valid_relative(rel), "Invalid save path");
    let root = roots.get(name).context("Unknown save location")?;
    // An empty directory or one containing only excluded files has no entry in
    // the PC snapshot. Reuse its actual spelling instead of creating a Wine alias.
    let (parent, file) = match rel.rsplit_once('/') {
        Some((dir, file)) => (checked_subfolder(root, dir)?, file),
        None => (root.clone(), rel),
    };
    ensure!(path_key(&resolved(&parent)?) == path_key(&parent), "Save folder changed");
    // A first download may create the entire save folder. Persist each new
    // directory entry, including the root, before publishing files inside it.
    #[cfg(unix)]
    {
        let mut missing = Vec::new();
        for dir in parent.ancestors() {
            if optional(dir)?.is_some() {
                break;
            }
            missing.push(dir);
        }
        for dir in missing.into_iter().rev() {
            fs::create_dir(dir)?;
            sync_parent(dir)?;
        }
    }
    #[cfg(not(unix))]
    fs::create_dir_all(&parent)?;
    ensure!(path_key(&parent.canonicalize()?) == path_key(&parent), "Save folder changed");
    Ok(parent.join(file))
}

fn replace(
    vault: &Vault,
    roots: &Folders,
    key: &str,
    old: Option<&Item>,
    new: Option<&Item>,
    check: &dyn Fn() -> Result<()>,
) -> Result<PathBuf> {
    let dest = destination(roots, key)?;
    let staged = if let Some(item) = new {
        // A crash may leave this file behind. Stage at the stable location
        // root, outside any subdirectory that used to be a save file.
        let (location, _) = key.split_once('/').context("Invalid save path")?;
        let mut staged = tempfile::Builder::new().prefix(".heronite-save-").suffix(".tmp").tempfile_in(&roots[location])?;
        vault.copy_checked(item, &mut staged)?;
        if let Some(t) = item.modified.and_then(|n| u64::try_from(n).ok()).and_then(|t| UNIX_EPOCH.checked_add(Duration::from_secs(t))) {
            staged.as_file().set_modified(t)?;
        }
        staged.as_file().sync_all()?;
        Some(staged)
    } else {
        None
    };
    check()?;
    ensure!(destination(roots, key)? == dest && read(&dest, None)?.as_ref() == old, "Save changed before replacement");
    match staged {
        Some(file) if old.is_none() => drop(file.persist_noclobber(&dest)?),
        Some(file) => drop(file.persist(&dest)?),
        None => fs::remove_file(&dest)?,
    }
    Ok(dest)
}

fn parent_file<'a>(key: &'a str, files: &Files) -> Option<&'a str> {
    key.match_indices('/').map(|(i, _)| &key[..i]).find(|part| files.contains_key(*part))
}

fn obstructs(key: &str, files: &Files) -> bool {
    let prefix = format!("{key}/");
    parent_file(key, files).is_some() || files.range(prefix.clone()..).next().is_some_and(|(name, _)| name.starts_with(&prefix))
}

/// Remove only empty directories between a removed save and a file replacing
/// their parent. Never walk or recursively delete an untracked directory.
fn clear_parents(roots: &Folders, removed: &str, target: &Files) {
    let Some(stop) = parent_file(removed, target) else { return };
    let mut key = removed;
    while let Some((parent, _)) = key.rsplit_once('/') {
        let Some((name, rel)) = parent.split_once('/') else { break };
        let Some(root) = roots.get(name) else { break };
        let Ok(dir) = checked_subfolder(root, rel) else { break };
        // The interrupted write may have made only some of the ancestors.
        // Looking for them must not create directories during recovery.
        match optional(&dir) {
            Ok(None) => {}
            Ok(Some(meta)) if meta.is_dir() && dir.canonicalize().is_ok_and(|p| path_key(&p) == path_key(&dir)) => {
                if fs::remove_dir(dir).is_err() {
                    break;
                }
            }
            _ => break,
        }
        if parent == stop {
            break;
        }
        key = parent;
    }
}

/// An interrupted write may have created directories without publishing
/// a single file. A scan cannot see them. Use only paths from the journal,
/// and only when a restored file needs to occupy one of those directories.
pub(super) fn clear_interrupted_parents(roots: &Folders, attempted: &Files, target: &Files) {
    for key in names_for(attempted, target).keys() {
        clear_parents(roots, key, target);
    }
}

/// Each file switches atomically. Roll back what we wrote on failure, never a concurrent edit.
/// The durable pending journal also covers a crash and a failure of the rollback itself.
pub(super) fn apply(vault: &Vault, roots: &Folders, before: &Files, after: &Files, check: &dyn Fn() -> Result<()>) -> Result<()> {
    apply_with_sync(vault, roots, before, after, check, sync_parent)
}

fn apply_with_sync(
    vault: &Vault,
    roots: &Folders,
    before: &Files,
    after: &Files,
    check: &dyn Fn() -> Result<()>,
    sync: impl Fn(&Path) -> Result<()>,
) -> Result<()> {
    let after = names_for(after, before);
    // Most removals wait for all the new files. A file changing into a directory
    // (or vice versa) is the only exception. Its original is already in the vault.
    let (first, last): (Vec<_>, Vec<_>) = before.keys().filter(|k| !after.contains_key(*k)).partition(|key| obstructs(key, &after));
    let mut written: Vec<&str> = Vec::new();
    for key in first.into_iter().chain(after.keys()).chain(last) {
        let (old, new) = (before.get(key), after.get(key));
        if old == new {
            continue;
        }
        let result = check().and_then(|()| replace(vault, roots, key, old, new, check)).and_then(|dest| {
            // The rename already happened. A failed directory flush must roll
            // back this file as well as the earlier successful replacements.
            written.push(key);
            sync(&dest)
        });
        if let Err(error) = result {
            if old.is_none() {
                clear_parents(roots, key, before);
            }
            for key in written.into_iter().rev() {
                let rollback = replace(vault, roots, key, after.get(key), before.get(key), &|| Ok(())).and_then(|dest| sync(&dest));
                if let Err(e) = rollback {
                    log::warn!("rolling back cloud save {key}: {e:#}");
                }
                if !before.contains_key(key) {
                    clear_parents(roots, key, before);
                }
            }
            return Err(error);
        }
        if new.is_none() {
            clear_parents(roots, key, &after);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_junctions_are_not_plain_directories() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        fs::create_dir(&real).unwrap();
        fs::write(real.join("slot"), b"original").unwrap();
        let out =
            std::process::Command::new("cmd").current_dir(dir.path()).args(["/D", "/C", "mklink", "/J", "alias", "real"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert!(plain(&real).unwrap().is_dir());
        assert!(plain(&dir.path().join("alias")).is_err());
        assert!(checked_subfolder(dir.path(), "alias/saves").is_err());
        assert_eq!(fs::read(real.join("slot")).unwrap(), b"original");
    }

    #[test]
    fn a_failed_directory_flush_rolls_back_the_just_published_file_too() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let root = dir.path().join("pc");
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        fs::write(root.join("a"), b"original").unwrap();
        let folders = [("slot".into(), root.clone())].into();
        let scope = crate::cloud::LocalScope::new(None, &folders).unwrap();
        let vault = Vault::open(&paths, "fixture", &scope).unwrap();
        let before = scan(&folders, &|_| true, Some(&vault)).unwrap();
        let item = vault.put(&b"replacement"[..], None).unwrap();
        let after = [("slot/a".into(), item.clone()), ("slot/nested/b".into(), item)].into();
        let fail = std::cell::Cell::new(true);
        let result = apply_with_sync(&vault, &folders, &before, &after, &|| Ok(()), |path| {
            if path.ends_with(Path::new("nested").join("b")) && fail.replace(false) {
                assert_eq!(fs::read(path)?, b"replacement");
                bail!("directory flush failed");
            }
            sync_parent(path)
        });
        assert!(result.is_err() && !fail.get());
        assert_eq!(fs::read(root.join("a")).unwrap(), b"original");
        assert!(!root.join("nested").join("b").exists());
        assert_eq!(scan(&folders, &|_| true, None).unwrap(), before);

        // A second failed flush after undoing a file-to-directory change
        // must not strand the old slot behind an empty directory.
        let after = [("slot/a/nested/b".into(), after["slot/a"].clone())].into();
        let result = apply_with_sync(&vault, &folders, &before, &after, &|| Ok(()), |path| {
            ensure!(!path.ends_with("b"), "flush failed for both rename and rollback");
            sync_parent(path)
        });
        assert!(result.is_err());
        assert_eq!(fs::read(root.join("a")).unwrap(), b"original");
    }

    #[test]
    fn windows_uses_existing_file_and_parent_spelling_for_replacement_and_new_slots() {
        let files = |names: &[&str]| -> Files {
            names.iter().map(|name| (name.to_string(), Item { digest: "content".into(), size: 7, modified: None })).collect()
        };
        let pc = files(&["saves/Slot/Save.dat"]);
        let cloud = files(&["saves/slot/save.dat", "saves/slot/Next.sav"]);
        assert_eq!(windows_names(&cloud, &pc), files(&["saves/Slot/Save.dat", "saves/Slot/Next.sav"]));
    }
}
