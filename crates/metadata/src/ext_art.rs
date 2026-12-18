//! The pictures extensions give games (`games.setArt`), kept as the pictures
//! the user sets are: a file of `local_library/art/<runner_app>/` that the
//! game's `art.json` entry points at, so they come before what Heronite finds
//! on its own and no refresh replaces them. The entry also says which
//! extension gave which of them (`extArt`: `{ "<kind>": { "ext", "url" } }`):
//! a picture is the extension's while the entry still shows that very
//! address; anything else there is the user's own choice, which an extension
//! never replaces. The user choosing another picture, or Reset, replaces the
//! extension's as any picture.
//!
//! An extension's files are named `<kind>-ext-<ms>.<type>`. The one a call
//! replaces or takes back stays until the next picture of that kind, so the
//! call can be undone ([`restore`]).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::Result;
use heronite_data::json_store;
use heronite_data::models::{ArtFile, CollectionGameArt};
use heronite_data::paths::DataPaths;
use serde_json::{json, Value};

use crate::art::{art_key, display_url, file_from_url, is_managed};
use crate::types::ArtKind;
use crate::util::{folder_name, now_ms};

/// The key of a game's `art.json` entry that names the extension that gave
/// each of its pictures.
pub const EXT_ART_KEY: &str = "extArt";

/// The extension that gave the picture of `kind` `entry` shows, while it is
/// still the one it gave; `None` for a picture the user chose (or none).
pub fn giver(entry: &CollectionGameArt, kind: ArtKind) -> Option<&str> {
    let shown = kind.of_art(entry).filter(|u| !u.is_empty())?;
    let mark = entry.extra.get(EXT_ART_KEY)?.get(kind.as_str())?;
    (mark.get("url").and_then(Value::as_str) == Some(shown)).then(|| mark.get("ext").and_then(Value::as_str)).flatten()
}

/// Who has the picture of `kind` in `entry`: nobody (Heronite shows what it
/// found), the user, or an extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holder {
    Nobody,
    User,
    Extension(String),
}

/// See [`Holder`].
pub fn holder(entry: Option<&CollectionGameArt>, kind: ArtKind) -> Holder {
    let Some(entry) = entry.filter(|e| kind.of_art(e).is_some_and(|u| !u.is_empty())) else { return Holder::Nobody };
    match giver(entry, kind) {
        Some(ext) => Holder::Extension(ext.to_owned()),
        None => Holder::User,
    }
}

/// The `art.json` entry of a game as it is written (with what extensions gave).
pub fn entry(paths: &DataPaths, runner: &str, app_name: &str) -> Result<Option<CollectionGameArt>> {
    let file: ArtFile = json_store::read(&paths.art())?;
    Ok(file.games.get(&art_key(runner, app_name)).cloned())
}

fn ext_stem(kind: ArtKind) -> String {
    format!("{}-ext-", kind.file_stem())
}

/// Writes `bytes` (a picture of type `ext`: `png`, `jpg`...) as a new file of
/// the game's art folder, for [`apply`].
pub fn write_file(paths: &DataPaths, runner: &str, app_name: &str, kind: ArtKind, bytes: &[u8], ext: &str) -> Result<PathBuf> {
    let dir = paths.art_dir().join(folder_name(runner, app_name));
    fs::create_dir_all(&dir)?;
    let ms = now_ms();
    for n in 0..1000 {
        let name = match n {
            0 => format!("{}{ms}.{ext}", ext_stem(kind)),
            n => format!("{}{ms}-{n}.{ext}", ext_stem(kind)),
        };
        let path = dir.join(name);
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                let written = file.write_all(bytes).and_then(|()| file.sync_all());
                if let Err(e) = written {
                    let _ = fs::remove_file(&path);
                    return Err(e.into());
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    anyhow::bail!("no free file name for the picture in {}", dir.display())
}

/// One picture an extension gives a game (`file`, written by [`write_file`])
/// or takes back (`None`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub runner: String,
    pub app_name: String,
    pub kind: ArtKind,
    pub file: Option<PathBuf>,
}

/// What became of a [`Change`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The game shows the picture now, in place of `before` (this
    /// extension's earlier one; `None`: what Heronite found).
    Given { before: Option<String>, after: String },
    /// This extension's picture `before` was taken back: the game shows what
    /// Heronite finds again.
    Taken { before: String },
    /// Left as it is: the user chose the picture there.
    ChosenByHand,
    /// Left as it is: another extension gave the picture there.
    OtherExtension(String),
    /// `None` for a picture this extension did not give.
    NothingToTakeBack,
}

fn set_mark(entry: &mut CollectionGameArt, kind: ArtKind, mark: Option<(&str, &str)>) {
    let marks = entry.extra.entry(EXT_ART_KEY).or_insert_with(|| json!({}));
    if let Some(marks) = marks.as_object_mut() {
        match mark {
            Some((ext, url)) => {
                marks.insert(kind.as_str().to_owned(), json!({ "ext": ext, "url": url }));
            }
            None => {
                marks.remove(kind.as_str());
            }
        }
    }
    // Marks of pictures the user has replaced since say nothing any more.
    let stale: Vec<ArtKind> = ArtKind::ALL.into_iter().filter(|k| giver(entry, *k).is_none()).collect();
    if let Some(marks) = entry.extra.get_mut(EXT_ART_KEY).and_then(Value::as_object_mut) {
        for k in stale {
            marks.remove(k.as_str());
        }
        if marks.is_empty() {
            entry.extra.remove(EXT_ART_KEY);
        }
    }
}

fn is_empty(entry: &CollectionGameArt) -> bool {
    ArtKind::ALL.iter().all(|k| k.of_art(entry).is_none_or(str::is_empty))
}

/// Applies `changes` of `ext_id` in one write of `art.json`, checking each
/// against the entry as it is now: never in place of a picture the user
/// chose or another extension gave. The file of a change left out is
/// removed; so are this extension's older files of a kind it gives again
/// (the one it replaces stays, for [`restore`]).
pub fn apply(paths: &DataPaths, ext_id: &str, changes: &[Change]) -> Result<Vec<Outcome>> {
    let outcomes = json_store::update::<ArtFile, _>(&paths.art(), |file| {
        let mut out = Vec::with_capacity(changes.len());
        for c in changes {
            let key = art_key(&c.runner, &c.app_name);
            let held = holder(file.games.get(&key), c.kind);
            match held {
                Holder::User => {
                    out.push(Outcome::ChosenByHand);
                    continue;
                }
                Holder::Extension(other) if other != ext_id => {
                    out.push(Outcome::OtherExtension(other));
                    continue;
                }
                _ => {}
            }
            let before = (held != Holder::Nobody).then(|| file.games.get(&key).and_then(|e| c.kind.of_art(e)).map(str::to_owned)).flatten();
            match (&c.file, before) {
                (Some(path), before) => {
                    let url = display_url(paths, path);
                    let entry = file.games.entry(key).or_default();
                    *c.kind.of_art_mut(entry) = Some(url.clone());
                    set_mark(entry, c.kind, Some((ext_id, &url)));
                    out.push(Outcome::Given { before, after: url });
                }
                (None, Some(before)) => {
                    if let Some(entry) = file.games.get_mut(&key) {
                        *c.kind.of_art_mut(entry) = None;
                        set_mark(entry, c.kind, None);
                        if is_empty(entry) {
                            file.games.shift_remove(&key);
                        }
                    }
                    out.push(Outcome::Taken { before });
                }
                (None, None) => out.push(Outcome::NothingToTakeBack),
            }
        }
        Ok(out)
    })?;
    for (c, outcome) in changes.iter().zip(&outcomes) {
        match outcome {
            Outcome::Given { before, after } => {
                let keep: Vec<PathBuf> =
                    [Some(after.as_str()), before.as_deref()].into_iter().flatten().filter_map(|u| file_from_url(paths, Some(u))).collect();
                prune(paths, c, &keep);
            }
            Outcome::Taken { .. } | Outcome::NothingToTakeBack => {}
            _ => {
                if let Some(path) = &c.file {
                    remove_ext_file(paths, path);
                }
            }
        }
    }
    Ok(outcomes)
}

/// Removes the files of `c`'s kind an extension wrote for the game but `keep`.
fn prune(paths: &DataPaths, c: &Change, keep: &[PathBuf]) {
    let dir = paths.art_dir().join(folder_name(&c.runner, &c.app_name));
    let Ok(entries) = fs::read_dir(&dir) else { return };
    let stem = ext_stem(c.kind);
    for path in entries.flatten().map(|e| e.path()) {
        let ours = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&stem));
        if ours && !keep.contains(&path) {
            remove_ext_file(paths, &path);
        }
    }
}

/// Removes a file an extension's picture was (one of the art store's, named
/// as [`write_file`] names them; a link is removed, never followed).
fn remove_ext_file(paths: &DataPaths, path: &Path) {
    let named = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.contains("-ext-"));
    if !named || !is_managed(paths, path) || fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return;
    }
    if let Err(e) = fs::remove_file(path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            log::warn!("removing an extension's picture {}: {e}", path.display());
        }
    }
}

/// What undoing a [`Change`] puts back: the game's picture of `kind` was
/// `before` and the change made it `after`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restore {
    pub runner: String,
    pub app_name: String,
    pub kind: ArtKind,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// Puts back what each of `restores` of `ext_id` changed, in one write of
/// `art.json`, where the game's picture is still what the change made it (a
/// picture the user chose since stays): `before` when its file is still
/// there, else none (what Heronite finds). Gives whether each was put back.
pub fn restore(paths: &DataPaths, ext_id: &str, restores: &[Restore]) -> Result<Vec<bool>> {
    let done = json_store::update::<ArtFile, _>(&paths.art(), |file| {
        let mut done = Vec::with_capacity(restores.len());
        for r in restores {
            let key = art_key(&r.runner, &r.app_name);
            let entry = file.games.get(&key);
            let now = entry.and_then(|e| r.kind.of_art(e)).filter(|u| !u.is_empty());
            let still = match &r.after {
                Some(after) => now == Some(after.as_str()) && entry.and_then(|e| giver(e, r.kind)) == Some(ext_id),
                None => now.is_none(),
            };
            if !still {
                done.push(false);
                continue;
            }
            let back = r.before.as_deref().filter(|u| file_from_url(paths, Some(u)).is_some_and(|p| p.is_file()));
            let entry = file.games.entry(key.clone()).or_default();
            *r.kind.of_art_mut(entry) = back.map(str::to_owned);
            set_mark(entry, r.kind, back.map(|u| (ext_id, u)));
            if is_empty(entry) {
                file.games.shift_remove(&key);
            }
            done.push(true);
        }
        Ok(done)
    })?;
    for (r, put_back) in restores.iter().zip(&done) {
        if let Some(path) = r.after.as_deref().filter(|_| *put_back).and_then(|u| file_from_url(paths, Some(u))) {
            remove_ext_file(paths, &path);
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n-a-picture";

    fn setup() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        fs::create_dir_all(paths.local_library()).unwrap();
        (dir, paths)
    }

    fn give(paths: &DataPaths, ext: &str, kind: ArtKind) -> Outcome {
        let file = write_file(paths, "sideload", "g", kind, PNG, "png").unwrap();
        let change = Change { runner: "sideload".into(), app_name: "g".into(), kind, file: Some(file) };
        apply(paths, ext, &[change]).unwrap().remove(0)
    }

    fn take_back(paths: &DataPaths, ext: &str, kind: ArtKind) -> Outcome {
        let change = Change { runner: "sideload".into(), app_name: "g".into(), kind, file: None };
        apply(paths, ext, &[change]).unwrap().remove(0)
    }

    fn shown(paths: &DataPaths, kind: ArtKind) -> Option<String> {
        entry(paths, "sideload", "g").unwrap().and_then(|e| kind.of_art(&e).map(str::to_owned))
    }

    fn files(paths: &DataPaths) -> usize {
        fs::read_dir(paths.art_dir().join("sideload_g")).map(|d| d.count()).unwrap_or(0)
    }

    #[test]
    fn a_given_picture_is_the_game_s_own_and_marked_as_the_extension_s() {
        let (_d, paths) = setup();
        let Outcome::Given { before: None, after } = give(&paths, "migrate", ArtKind::Cover) else { panic!() };
        assert!(after.starts_with("localart://art/sideload_g/cover-ext-") && after.ends_with(".png"), "{after}");
        assert_eq!(fs::read(paths.resolve_localart(&after, None).unwrap()).unwrap(), PNG);
        let e = entry(&paths, "sideload", "g").unwrap().unwrap();
        assert_eq!(giver(&e, ArtKind::Cover), Some("migrate"));
        assert_eq!(holder(Some(&e), ArtKind::Hero), Holder::Nobody);
        // What the covers dialog shows: the same picture.
        let hydrated = crate::art::get_collection_game_art(&paths, "sideload", "g").unwrap();
        assert_eq!(hydrated.cover_url.as_deref(), Some(after.as_str()));
    }

    #[test]
    fn a_picture_the_user_chose_is_never_replaced_nor_taken_back() {
        let (dir, paths) = setup();
        let mine = dir.path().join("mine.png");
        fs::write(&mine, PNG).unwrap();
        let art = crate::art::set_collection_game_art(&paths, "sideload", "g", ArtKind::Hero, mine.to_str().unwrap()).unwrap();
        assert_eq!(give(&paths, "migrate", ArtKind::Hero), Outcome::ChosenByHand);
        assert_eq!(take_back(&paths, "migrate", ArtKind::Hero), Outcome::ChosenByHand);
        assert_eq!(shown(&paths, ArtKind::Hero), art.hero_url);
        assert_eq!(files(&paths), 1, "the file of the picture left out is removed");
    }

    #[test]
    fn the_user_choosing_another_picture_replaces_the_extension_s() {
        let (dir, paths) = setup();
        give(&paths, "migrate", ArtKind::Logo);
        let mine = dir.path().join("mine.png");
        fs::write(&mine, PNG).unwrap();
        let art = crate::art::set_collection_game_art(&paths, "sideload", "g", ArtKind::Logo, mine.to_str().unwrap()).unwrap();
        let e = entry(&paths, "sideload", "g").unwrap().unwrap();
        assert_eq!(holder(Some(&e), ArtKind::Logo), Holder::User, "the mark says nothing of the user's picture");
        assert_eq!(give(&paths, "migrate", ArtKind::Logo), Outcome::ChosenByHand);
        assert_eq!(shown(&paths, ArtKind::Logo), art.logo_url);
    }

    #[test]
    fn another_extension_s_picture_is_left_as_it_is() {
        let (_d, paths) = setup();
        give(&paths, "first", ArtKind::CoverSquare);
        assert_eq!(give(&paths, "second", ArtKind::CoverSquare), Outcome::OtherExtension("first".into()));
        assert_eq!(take_back(&paths, "second", ArtKind::CoverSquare), Outcome::OtherExtension("first".into()));
    }

    #[test]
    fn taking_back_leaves_what_heronite_finds_and_its_undo_brings_it_again() {
        let (_d, paths) = setup();
        let Outcome::Given { after, .. } = give(&paths, "migrate", ArtKind::Cover) else { panic!() };
        assert_eq!(take_back(&paths, "migrate", ArtKind::Cover), Outcome::Taken { before: after.clone() });
        assert!(entry(&paths, "sideload", "g").unwrap().is_none(), "an entry with no picture goes");
        assert_eq!(take_back(&paths, "migrate", ArtKind::Cover), Outcome::NothingToTakeBack);
        let undo =
            Restore { runner: "sideload".into(), app_name: "g".into(), kind: ArtKind::Cover, before: Some(after.clone()), after: None };
        assert_eq!(restore(&paths, "migrate", &[undo]).unwrap(), [true]);
        assert_eq!(shown(&paths, ArtKind::Cover), Some(after));
    }

    #[test]
    fn a_second_picture_keeps_the_first_for_its_undo_and_no_more() {
        let (_d, paths) = setup();
        let Outcome::Given { after: first, .. } = give(&paths, "migrate", ArtKind::Hero) else { panic!() };
        let Outcome::Given { before, after: second } = give(&paths, "migrate", ArtKind::Hero) else { panic!() };
        assert_eq!(before.as_deref(), Some(first.as_str()));
        let Outcome::Given { after: third, .. } = give(&paths, "migrate", ArtKind::Hero) else { panic!() };
        assert_eq!(files(&paths), 2, "the second (for the undo) and the third");
        let undo = Restore {
            runner: "sideload".into(),
            app_name: "g".into(),
            kind: ArtKind::Hero,
            before: Some(second.clone()),
            after: Some(third),
        };
        assert_eq!(restore(&paths, "migrate", &[undo]).unwrap(), [true]);
        assert_eq!(shown(&paths, ArtKind::Hero), Some(second.clone()));
        assert_eq!(files(&paths), 1, "the undone picture's file goes");
        // The first picture's file is gone: undoing the second call shows what Heronite finds.
        let undo =
            Restore { runner: "sideload".into(), app_name: "g".into(), kind: ArtKind::Hero, before: Some(first), after: Some(second) };
        assert_eq!(restore(&paths, "migrate", &[undo]).unwrap(), [true]);
        assert_eq!(entry(&paths, "sideload", "g").unwrap().map(|e| e.hero_url), None);
        assert_eq!(files(&paths), 0);
    }

    #[test]
    fn an_undo_leaves_a_picture_the_user_chose_since() {
        let (dir, paths) = setup();
        let Outcome::Given { after, .. } = give(&paths, "migrate", ArtKind::CoverWide) else { panic!() };
        let mine = dir.path().join("mine.png");
        fs::write(&mine, PNG).unwrap();
        let art = crate::art::set_collection_game_art(&paths, "sideload", "g", ArtKind::CoverWide, mine.to_str().unwrap()).unwrap();
        let undo = Restore { runner: "sideload".into(), app_name: "g".into(), kind: ArtKind::CoverWide, before: None, after: Some(after) };
        assert_eq!(restore(&paths, "migrate", &[undo]).unwrap(), [false]);
        assert_eq!(shown(&paths, ArtKind::CoverWide), art.cover_wide_url);
    }

    #[test]
    fn other_parts_of_the_entry_and_of_the_file_are_kept() {
        let (_d, paths) = setup();
        fs::write(
            paths.art(),
            json!({ "games": { "sideload:g": { "heroUrl": "https://example.org/h.png", "note": 1 } }, "future": 2 }).to_string(),
        )
        .unwrap();
        give(&paths, "migrate", ArtKind::Cover);
        let raw = json_store::read_value(&paths.art()).unwrap();
        assert_eq!((raw["future"].clone(), raw["games"]["sideload:g"]["note"].clone()), (json!(2), json!(1)));
        assert_eq!(raw["games"]["sideload:g"]["heroUrl"], "https://example.org/h.png");
    }
}
