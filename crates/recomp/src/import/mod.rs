//! Recomps that RecompLauncher and Quiver Launcher installed, brought into the Collection. What
//! those launchers keep is only read. A recomp stays in the folder it is in, and with the
//! launcher: Heronite follows the versions it gets there ([`follow`]) until the user updates it
//! here, which hands the folder over ([`Theirs`]).

mod quiver;
mod recomplauncher;

use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};

use anyhow::Result;
use chrono::{DateTime, SecondsFormat, Utc};
use heronite_data::models::LocalGameSession;
use heronite_data::sessions::session_from;
use heronite_data::{json_store, playtime, DataPaths};
use heronite_emulation::install::download;
use heronite_emulation::install::has_build;
use heronite_i18n::tr;
use heronite_import::collection::{add_sessions, raise_playtime};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use crate::install::add_to_library;
use crate::installed::{self, is_same, Brought, Installed};
use crate::{program, Catalog, Os, Recomp, Ref, Source};

/// A session of more seconds than this is a mistake in the launcher's file.
const LONGEST_SESSION: u64 = 30 * 24 * 3600;

/// The launcher whose catalogue `source` is, by the name it has.
pub fn launcher_name(source: Source) -> &'static str {
    match source {
        Source::RecompLauncher => "RecompLauncher",
        Source::Quiver => "Quiver Launcher",
    }
}

/// The data folders of the launchers on a computer.
#[derive(Clone, Debug, Default)]
pub struct Places(pub Vec<(Source, PathBuf)>);

impl Places {
    pub fn here() -> Self {
        let own = |id: &str| heronite_platform::dirs::data_of(id);
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|_| cfg!(windows));
        let quiver_3 = if cfg!(windows) { local.as_ref().map(|p| p.join("QuiverLauncher")) } else { own("QuiverLauncher") };
        let log = local.and_then(|p| std::fs::read(p.join("velopack").join("velopack_QuiverLauncher.log")).ok()).unwrap_or_default();
        let portable = quiver::portable_libraries(quiver::link_command().as_deref(), &String::from_utf8_lossy(&log));
        let mut places = vec![
            (Source::RecompLauncher, own("com.recomplauncher.app")),
            // Quiver's Flatpak shares the folder of the others.
            (Source::Quiver, own("com.quiverlauncher.app")),
        ];
        // An install adopted by Quiver 4 can still be in the old library. Prefer the new record.
        places.extend(portable.into_iter().map(|data| (Source::Quiver, Some(data))));
        places.push((Source::Quiver, quiver_3));
        if cfg!(target_os = "linux") {
            let flatpak = ".var/app/com.recomplauncher.RecompLauncher/data/com.recomplauncher.app";
            places.push((Source::RecompLauncher, heronite_platform::dirs::home().map(|h| h.join(flatpak))));
        }
        Self(places.into_iter().filter_map(|(source, folder)| Some((source, folder?))).filter(|(_, folder)| folder.is_dir()).collect())
    }
}

/// A recomp in a launcher's library.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    /// The launcher's name for it.
    id: String,
    /// What its catalogue calls it; `None` for one the player added by its project.
    reference: Option<Ref>,
    /// As [`Recomp::repo`]; empty when not known.
    repo: String,
    name: String,
    game: String,
    version: String,
    os: Os,
    folder: PathBuf,
    /// The program the launcher or the player picked.
    program: Option<PathBuf>,
    /// The programs its catalogue names, when none is picked.
    programs: Vec<String>,
    asset: String,
    sha256: String,
    /// The files the launcher put in the folder, relative to it with `/`; `None`: not known.
    files: Option<Vec<String>>,
    /// When it did, in seconds since 1970.
    at: i64,
    /// The Wine prefix it runs in.
    prefix: Option<PathBuf>,
    /// Seconds.
    played: u64,
    /// In seconds since 1970; 0: never.
    last_played: i64,
    sessions: Vec<(i64, u64)>,
}

impl Entry {
    /// The program that starts it, when it is there.
    fn find_program(&self, recomp: &Recomp) -> Option<PathBuf> {
        if let Some(picked) = &self.program {
            return Some(picked.clone()).filter(|p| is_clean(p) && p.is_file());
        }
        let hints: Vec<String> = self.programs.iter().chain(&recomp.programs).cloned().collect();
        program::find(&self.folder, self.os, &hints, &[&recomp.name, &recomp.game])
    }
}

/// A full path that is what it says: the libraries are files anyone may edit.
fn is_clean(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|c| c == Component::ParentDir)
}

/// The value in the JSON file at `path`; a missing or odd one counts as empty.
fn json<T: DeserializeOwned + Default>(path: &Path) -> T {
    json_store::read(path).unwrap_or_else(|e| {
        log::warn!("recomps: {}: {e:#}", path.display());
        T::default()
    })
}

/// The second of the first pair whose first is a folder.
fn first_dir<const N: usize>(pairs: [(PathBuf, PathBuf); N]) -> Option<PathBuf> {
    pairs.into_iter().find(|(there, _)| there.is_dir()).map(|(_, dir)| dir)
}

fn read(launcher: Source, data: &Path) -> Vec<Entry> {
    let mut entries = match launcher {
        Source::RecompLauncher => recomplauncher::read(data),
        Source::Quiver => quiver::read(data),
    };
    entries.retain(|e| is_clean(&e.folder));
    entries
}

/// A recomp another launcher installed that the Collection does not have.
#[derive(Clone, Debug)]
pub struct Found {
    pub launcher: Source,
    /// The catalogues' recomp, or what the launcher knows of one they do not list.
    pub recomp: Recomp,
    /// The user was asked and left it.
    pub left: bool,
    program: PathBuf,
    data: PathBuf,
    entry: Entry,
}

impl Found {
    pub fn key(&self) -> String {
        Ref { source: self.launcher, id: self.entry.id.clone() }.key()
    }

    pub fn version(&self) -> &str {
        &self.entry.version
    }

    pub fn folder(&self) -> &Path {
        &self.entry.folder
    }

    /// `recomp` of the library is this one.
    pub fn is(&self, recomp: &Installed) -> bool {
        self.recomp.is(&recomp.from) || is_same(&recomp.folder, &self.entry.folder)
    }

    /// Minutes played in the launcher.
    pub fn minutes(&self) -> u64 {
        self.entry.played / 60
    }
}

/// The recomps the launchers at `places` have and the Collection does not, by name.
pub fn found(paths: &DataPaths, places: &Places, catalog: &Catalog) -> Vec<Found> {
    let ours = installed::list(paths);
    let library = json_store::read_value(&paths.sideload_library()).unwrap_or_default();
    let games = library["games"].as_array().map(Vec::as_slice).unwrap_or_default();
    // Added by hand before: a second game would start the same program.
    let started: Vec<&Path> = games
        .iter()
        .filter(|g| g["is_installed"] == json!(true))
        .filter_map(|g| g["install"]["executable"].as_str().map(Path::new))
        .collect();
    let left = left(paths);
    let before = installed::all(paths);
    let mut seen = HashSet::new();
    let mut out: Vec<Found> = Vec::new();
    for (launcher, data) in &places.0 {
        for entry in read(*launcher, data) {
            let listed = entry.reference.as_ref().and_then(|r| catalog.find(r)).or_else(|| catalog.of_project(&entry.repo));
            let Some(recomp) = listed.cloned().or_else(|| unlisted(&entry)) else { continue };
            // The launcher does not know which program is there now.
            let program = handed_over(&before, &entry.folder)
                .map(|i| i.program.clone())
                .filter(|p| p.is_file())
                .or_else(|| entry.find_program(&recomp));
            let Some(program) = program else { continue };
            // A working copy already added by hand also rules out older copies of this recomp.
            if !seen.insert(recomp.key()) || started.iter().any(|s| is_same(s, &program)) {
                continue;
            }
            let mut found = Found { launcher: *launcher, recomp, left: false, program, data: data.clone(), entry };
            found.left = left.contains(&found.key());
            if !ours.iter().any(|i| found.is(i)) {
                out.push(found);
            }
        }
    }
    out.sort_by_key(|f| f.recomp.name.to_lowercase());
    out
}

/// The newest of `records` on the launcher's `folder` when an update here took it over: Heronite
/// knows more of it than the launcher. Told by the folder, as a catalogue may not list it any more.
fn handed_over<'a>(records: &'a [Installed], folder: &Path) -> Option<&'a Installed> {
    let newest = records.iter().rfind(|r| r.kept_by().is_none() && is_same(&r.folder, folder));
    newest.filter(|_| has_build(folder))
}

/// What a launcher knows of a recomp no catalogue lists.
fn unlisted(entry: &Entry) -> Option<Recomp> {
    let reference = entry.reference.clone().filter(|_| !entry.name.is_empty())?;
    Some(Recomp {
        refs: vec![reference],
        name: entry.name.clone(),
        game: entry.game.clone(),
        console: crate::catalog::consoles::OTHER.into(),
        repo: entry.repo.clone(),
        ..Default::default()
    })
}

/// A game [`import`] made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Imported {
    pub app_name: String,
    pub name: String,
    /// It is new in the library.
    pub added: bool,
    /// A Windows program: on Linux it needs its Wine settings, with this prefix when there is one.
    pub wine: Option<Option<PathBuf>>,
}

/// Brings `recomp` into the library with its play time. The files stay where they are.
pub fn import(paths: &DataPaths, found: &Found) -> Result<Imported> {
    if installed::list(paths).iter().any(|i| found.is(i)) {
        anyhow::bail!(tr!("It is in your library already."));
    }
    let Found { recomp, entry, .. } = found;
    let records = installed::all(paths);
    let known = handed_over(&records, &entry.folder);
    let before = known.cloned().or_else(|| installed::of_recomp(paths, recomp));
    let of_launcher = recomp.refs.iter().find(|r| r.source == found.launcher).or(recomp.refs.first());
    let from = known.map(|b| &b.from).or(of_launcher);
    let os = known.map_or(entry.os, |b| b.os);
    let prefix = entry.prefix.clone().or_else(|| before.as_ref()?.brought.as_ref()?.prefix.clone());
    let mut record = Installed {
        app_name: before.as_ref().map(|b| b.app_name.clone()).unwrap_or_default(),
        from: from.cloned().unwrap_or_else(|| Ref { source: found.launcher, id: entry.id.clone() }),
        name: recomp.name.clone(),
        repo: recomp.repo.clone(),
        os,
        version: known.map_or(&entry.version, |b| &b.version).clone(),
        listed: known.map(|b| b.listed.clone()).unwrap_or_default(),
        file: known.map_or(&entry.asset, |b| &b.file).clone(),
        sha256: known.map_or(&entry.sha256, |b| &b.sha256).clone(),
        folder: entry.folder.clone(),
        program: found.program.clone(),
        installed: true,
        wine: os == Os::Windows || before.as_ref().is_some_and(|b| b.wine),
        offered: String::new(),
        brought: Some(Brought {
            launcher: found.launcher,
            data: found.data.clone(),
            id: entry.id.clone(),
            prefix: prefix.clone(),
            handed_over: has_build(&entry.folder),
        }),
        broken: false,
        rest: before.as_ref().map(|b| b.rest.clone()).unwrap_or_default(),
    };
    let added = add_to_library(paths, recomp, before.as_ref(), &mut record)?;
    installed::save(paths, &record)?;
    if let Err(e) = bring_play_time(paths, &record, found) {
        log::warn!("recomps: the play time of {}: {e:#}", record.name);
    }
    log::info!("recomps: {} {} of {} in {}", record.name, record.version, launcher_name(found.launcher), record.folder.display());
    Ok(Imported { app_name: record.app_name, name: record.name, added, wine: (os == Os::Windows).then_some(prefix) })
}

fn bring_play_time(paths: &DataPaths, record: &Installed, found: &Found) -> Result<()> {
    let entry = &found.entry;
    let at = |seconds: i64| DateTime::<Utc>::from_timestamp(seconds, 0).filter(|_| seconds > 0);
    let source = match found.launcher {
        Source::RecompLauncher => "recomplauncher",
        Source::Quiver => "quiver",
    };
    let tomorrow = Utc::now().timestamp() + 24 * 3600;
    let sound = |(start, seconds): &&(i64, u64)| *start < tomorrow && *seconds < LONGEST_SESSION;
    let sessions = entry.sessions.iter().filter(sound).filter_map(|(start, seconds)| Some(session_from(at(*start)?, *seconds, source)));
    let sessions: Vec<LocalGameSession> = sessions.collect();
    let first = sessions.iter().map(|s| s.started_at.clone()).min();
    let last = at(entry.last_played).map(|t| t.to_rfc3339_opts(SecondsFormat::Millis, true));
    let minutes = entry.played / 60;
    if minutes == 0 && last.is_none() {
        return Ok(());
    }
    add_sessions(paths, &BTreeMap::from([(record.app_name.clone(), sessions)]))?;
    raise_playtime(paths, &[(record.app_name.clone(), minutes, last, first)])?;
    if minutes > 0 {
        playtime::promote_after_edit(paths, &record.app_name, "sideload", &record.name, minutes);
    }
    Ok(())
}

/// Takes in what the launchers did to the recomps that are still theirs: an update may have moved
/// the program. `true` when a game changed.
pub fn follow(paths: &DataPaths, catalog: &Catalog) -> bool {
    let mut changed = false;
    // Quiver 3 keeps a version file in each game's folder. Read each library just once per check.
    let mut libraries = BTreeMap::new();
    for before in installed::list(paths) {
        let Some(brought) = before.kept_by() else { continue };
        let key = (brought.launcher, brought.data.clone());
        let entries = libraries.entry(key).or_insert_with(|| read(brought.launcher, &brought.data));
        let known = catalog.find(&before.from).cloned();
        let recomp = known.unwrap_or_else(|| Recomp { name: before.name.clone(), repo: before.repo.clone(), ..Default::default() });
        let mut candidates = entries.iter().filter(|e| e.id == brought.id);
        let Some((entry, program)) = candidates.find_map(|e| Some((e, e.find_program(&recomp)?))) else { continue };
        if (&entry.version, &entry.folder, &program) == (&before.version, &before.folder, &before.program) {
            continue;
        }
        let mut now = Installed {
            version: entry.version.clone(),
            file: entry.asset.clone(),
            sha256: entry.sha256.clone(),
            folder: entry.folder.clone(),
            os: entry.os,
            program,
            ..before.clone()
        };
        match add_to_library(paths, &recomp, Some(&before), &mut now).and_then(|_| installed::save(paths, &now)) {
            Ok(()) => changed = true,
            Err(e) => log::warn!("recomps: following {}: {e:#}", before.name),
        }
    }
    changed
}

/// Heronite can update `record` where the launcher that keeps it put it.
pub(crate) fn can_take_over(record: &Installed) -> bool {
    let inside = |name: &Path| name.components().all(|c| matches!(c, Component::Normal(_)));
    record.kept_by().is_some() && is_clean(&record.folder) && record.program.strip_prefix(&record.folder).is_ok_and(inside)
}

/// What is known of the build of a launcher whose folder an update takes over.
pub(crate) struct Theirs<'a> {
    record: &'a Installed,
    files: Option<Vec<String>>,
    at: i64,
}

impl<'a> Theirs<'a> {
    pub(crate) fn of(record: &'a Installed) -> Self {
        let entry = record
            .kept_by()
            .and_then(|b| read(b.launcher, &b.data).into_iter().find(|e| e.id == b.id && is_same(&e.folder, &record.folder)));
        let at = entry.as_ref().map_or(0, |e| e.at);
        Self { record, files: entry.and_then(|e| e.files).filter(|files| !files.is_empty()), at }
    }

    pub(crate) fn build(&self) -> download::Theirs<'_> {
        let Installed { repo, version, program, .. } = self.record;
        download::Theirs { repo, tag: version, program, files: self.files.as_deref(), at: self.at }
    }
}

fn left(paths: &DataPaths) -> Vec<String> {
    let doc = json_store::read_value(&paths.recomps()).unwrap_or_default();
    doc["left"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
}

/// The user does not want these ([`Found::key`]) now: they are not offered by themselves again.
pub fn leave(paths: &DataPaths, keys: &[String]) -> Result<()> {
    let mut list = left(paths);
    list.extend(keys.iter().filter(|k| !left(paths).contains(k)).cloned());
    json_store::update_value(&paths.recomps(), |doc| {
        if !doc.is_object() {
            *doc = json!({});
        }
        doc["left"] = json!(list);
        Ok(())
    })
}

#[cfg(test)]
mod tests;
