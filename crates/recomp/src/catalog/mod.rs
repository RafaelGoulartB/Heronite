//! The catalogues' recomps as one list. Each catalogue is read whole now and then and kept in the
//! cache folder, reduced to what Heronite shows and installs; a project both list is one recomp.

pub mod consoles;
mod quiver;
mod recomplauncher;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use heronite_data::{json_store, AppPaths};
use heronite_i18n::tr;
use heronite_launch::net::Net;
use serde::{Deserialize, Serialize};

pub(crate) use quiver::release_files;

/// A list is read again once it is this old.
pub const FRESH: Duration = Duration::from_secs(6 * 3600);

/// A catalogue of recomps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    RecompLauncher,
    Quiver,
}

impl Source {
    pub const ALL: [Source; 2] = [Source::RecompLauncher, Source::Quiver];

    pub fn name(self) -> &'static str {
        match self {
            Source::RecompLauncher => "RecompLauncher",
            Source::Quiver => "Quiver",
        }
    }

    fn cache(self, app: &AppPaths) -> PathBuf {
        app.cache.join("recomps").join(match self {
            Source::RecompLauncher => "recomplauncher.json",
            Source::Quiver => "quiver.json",
        })
    }

    fn cache_format(self) -> u32 {
        match self {
            // The first format omitted the newer entries and developers' own servers.
            Source::RecompLauncher => 2,
            // The first format omitted the ids Quiver uses for installs.
            Source::Quiver => 2,
        }
    }

    fn read(self, net: &dyn Net, app: &AppPaths) -> Result<Vec<Recomp>, String> {
        match self {
            Source::RecompLauncher => recomplauncher::read(net, &app.cache.join("recomps")),
            Source::Quiver => quiver::read(net),
        }
    }
}

/// A system a build is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    Linux,
    Windows,
}

impl Os {
    pub const THIS: Os = if cfg!(windows) { Os::Windows } else { Os::Linux };

    pub fn name(self) -> &'static str {
        match self {
            Os::Linux => "Linux",
            Os::Windows => "Windows",
        }
    }
}

/// A recomp as one catalogue names it: what an installed one is found again by.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Ref {
    pub source: Source,
    pub id: String,
}

/// Where a build's file is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum File {
    /// The catalogue names the file and its checksum, and had it checked for viruses.
    Known { name: String, url: String, sha256: String },
    /// Quiver has the files of the release of the app with this slug.
    Quiver { slug: String },
    /// GitHub has the release: its file is the one that fits `pattern`.
    GitHub { tag: String, pattern: String },
}

/// The newest version of a recomp for a system, from one catalogue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Build {
    pub source: Source,
    pub os: Os,
    pub version: String,
    pub file: File,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Recomp {
    /// How the catalogues name it: never empty.
    pub refs: Vec<Ref>,
    pub name: String,
    /// The game it was made from.
    pub game: String,
    /// [`consoles::canonical`].
    pub console: String,
    /// What the catalogue says of it, in English.
    pub about: String,
    pub developer: String,
    /// The project's page (`https://github.com/owner/name`).
    pub repo: String,
    /// Its page in each catalogue.
    pub pages: Vec<(Source, String)>,
    /// Addresses of its pictures: a 2:3 cover and a wide one. Empty without one.
    pub cover: String,
    pub hero: String,
    /// What it adds to the game ("Widescreen", "Mods"), in English.
    pub features: Vec<String>,
    /// When its newest version came out, in seconds since 1970; 0: unknown.
    pub released: i64,
    /// Players the catalogue counted, then the players who recommend it: the most popular first.
    pub players: u32,
    pub recommended: u32,
    /// The project ended: no more versions.
    pub ended: bool,
    /// Every build Heronite can install, each catalogue's: an installed one is updated from its own.
    pub builds: Vec<Build>,
    /// The programs its developer or a catalogue says start it, for every system.
    pub programs: Vec<String>,
}

impl Recomp {
    /// Its first name in the catalogues ("recomplauncher:shipwright"), for lists and element ids.
    pub fn key(&self) -> String {
        self.refs.first().map(Ref::key).unwrap_or_default()
    }

    pub fn is(&self, r: &Ref) -> bool {
        self.refs.contains(r)
    }

    /// The builds to choose from on this system: its own first, then the Windows ones Wine runs.
    /// GitHub is asked itself only when no catalogue has the file.
    pub fn builds_here(&self, wine: bool) -> impl Iterator<Item = &Build> {
        let asks = |b: &Build| matches!(b.file, File::GitHub { .. });
        let of = move |os: Os| {
            let has_file = self.builds.iter().any(|b| b.os == os && !asks(b));
            self.builds.iter().filter(move |b| b.os == os && !(has_file && asks(b)))
        };
        of(Os::THIS).chain(of(Os::Windows).filter(move |_| Os::THIS != Os::Windows && wine))
    }

    /// `github.com/owner/name` in lower case: the same project in every catalogue.
    fn project(&self) -> String {
        self.repo.trim_start_matches("https://").trim_end_matches('/').to_ascii_lowercase()
    }

    /// Takes in what another catalogue has on the same project.
    fn take_in(&mut self, other: Recomp) {
        self.refs.extend(other.refs);
        self.pages.extend(other.pages);
        self.builds.extend(other.builds);
        self.programs.extend(other.programs);
        self.players = self.players.max(other.players);
        self.recommended = self.recommended.max(other.recommended);
        for (mine, theirs) in [
            (&mut self.game, other.game),
            (&mut self.about, other.about),
            (&mut self.developer, other.developer),
            (&mut self.cover, other.cover),
            (&mut self.hero, other.hero),
        ] {
            if mine.is_empty() {
                *mine = theirs;
            }
        }
        if self.features.is_empty() {
            self.features = other.features;
        }
        if self.console == consoles::OTHER {
            self.console = other.console;
        }
    }
}

impl Ref {
    pub fn key(&self) -> String {
        let source = match self.source {
            Source::RecompLauncher => "recomplauncher",
            Source::Quiver => "quiver",
        };
        format!("{source}:{}", self.id)
    }
}

/// The recomps of every catalogue, the most popular first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalog {
    pub recomps: Vec<Recomp>,
}

impl Catalog {
    /// Puts the catalogues' lists together (in the order of [`Source::ALL`]). A project with
    /// several entries in one of them is left as it is: which is which is not known.
    fn merged(lists: Vec<Vec<Recomp>>) -> Self {
        let mut recomps: Vec<Recomp> = Vec::new();
        for list in lists {
            let count = |list: &[Recomp]| {
                let mut n: HashMap<String, usize> = HashMap::new();
                for r in list {
                    *n.entry(r.project()).or_default() += 1;
                }
                n
            };
            let (had, new) = (count(&recomps), count(&list));
            let at: HashMap<String, usize> = recomps.iter().enumerate().map(|(i, r)| (r.project(), i)).collect();
            for r in list {
                let project = r.project();
                match at.get(&project).filter(|_| had[&project] == 1 && new[&project] == 1) {
                    Some(&i) => recomps[i].take_in(r),
                    None => recomps.push(r),
                }
            }
        }
        recomps.sort_by(|a, b| {
            (b.players, b.recommended)
                .cmp(&(a.players, a.recommended))
                .then_with(|| b.released.cmp(&a.released))
                .then_with(|| a.name.cmp(&b.name))
        });
        Self { recomps }
    }

    pub fn find(&self, r: &Ref) -> Option<&Recomp> {
        self.recomps.iter().find(|x| x.is(r))
    }

    /// The recomp of the project at `repo` ([`Recomp::repo`]), when it is the only one of it.
    pub(crate) fn of_project(&self, repo: &str) -> Option<&Recomp> {
        let project = Recomp { repo: repo.into(), ..Default::default() }.project();
        let mut all = self.recomps.iter().filter(|x| !project.is_empty() && x.project() == project);
        all.next().filter(|_| all.next().is_none())
    }

    /// The recomp with this [`Recomp::key`].
    pub fn by_key(&self, key: &str) -> Option<&Recomp> {
        self.recomps.iter().find(|x| x.refs.iter().any(|r| r.key() == key))
    }
}

/// What the cache has of one catalogue.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Cached {
    format: u32,
    /// Seconds since 1970.
    read_at: i64,
    recomps: Vec<Recomp>,
}

fn cached(path: &Path, format: u32) -> Option<Cached> {
    let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let list: Cached = serde_json::from_reader(file).ok()?;
    // Format 1 still works offline while a refresh is unavailable.
    ((list.format == format || list.format == 1) && !list.recomps.is_empty()).then_some(list)
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// What [`load`] found.
#[derive(Clone, Debug, Default)]
pub struct Loaded {
    pub catalog: Catalog,
    /// The catalogues that could not be read now, and why (translated). Their recomps are the ones
    /// read before, if any.
    pub problems: Vec<(Source, String)>,
}

/// The recomps, from the cache while it is not older than `max_age` and else from the catalogues.
/// One that cannot be reached does not take the other's recomps away.
pub fn load(net: &dyn Net, app: &AppPaths, max_age: Duration) -> Loaded {
    let read = |source: Source| {
        let path = source.cache(app);
        let format = source.cache_format();
        let old = cached(&path, format);
        let age = |c: &Cached| now().checked_sub(c.read_at).filter(|a| *a >= 0);
        if let Some(c) = old.as_ref().filter(|c| c.format == format && age(c).is_some_and(|a| a < max_age.as_secs() as i64)) {
            return (c.recomps.clone(), None);
        }
        let result = source.read(net, app).and_then(|list| {
            // An empty answer is a broken one: the list before it is worth more.
            (!list.is_empty()).then_some(list).ok_or_else(|| tr!("The list is empty.").to_string())
        });
        match result {
            Ok(recomps) => {
                log::info!("recomps: {} from {}", recomps.len(), source.name());
                let list = Cached { format, read_at: now(), recomps };
                if let Err(e) = json_store::write(&path, &list) {
                    log::warn!("recomps: keeping the list of {}: {e:#}", source.name());
                }
                (list.recomps, None)
            }
            Err(why) => {
                log::warn!("recomps: reading {}: {why}", source.name());
                (old.map(|c| c.recomps).unwrap_or_default(), Some((source, why)))
            }
        }
    };
    let results: Vec<_> = std::thread::scope(|s| {
        let read = &read;
        let threads: Vec<_> = Source::ALL.into_iter().map(|source| s.spawn(move || read(source))).collect();
        threads.into_iter().map(|t| t.join().unwrap_or_default()).collect()
    });
    let (lists, problems): (Vec<_>, Vec<_>) = results.into_iter().unzip();
    Loaded { catalog: Catalog::merged(lists), problems: problems.into_iter().flatten().collect() }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
