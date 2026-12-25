use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{App, Context};
use heronite_data::library::CollectionGame;
use heronite_data::{game_config, Library};
use heronite_i18n::{tr, trn};
use heronite_storage::{Build, Ctx};
use heronite_wine::prefixes::{self, Prefix};
use heronite_wine::{Source, WineInstallation, WineVersionInfo};

use super::prefixes::{home, Found};
use super::{View, WineManagerPage};
use crate::dialogs::settings_panel::logic::{display_wine_name, own_run_kind, wine_to_value, RunKind};
use crate::pages::shelf::GameArt;

/// What the builds and the prefixes are for: read off the UI thread, again
/// whenever the page is shown or changes one of them.
#[derive(Default)]
pub(super) struct Usage {
    /// It is of now: not while it is read again.
    pub(super) loaded: bool,
    /// The last read failed: nothing is known until the next.
    failed: bool,
    /// A read ended, well or not: the page has what it can show.
    pub(super) read_once: bool,
    /// Every build of this PC that can run games: Steam's and the system's too.
    pub(super) usable: Vec<WineInstallation>,
    /// The one games without a build of their own run on; `None` when there is none.
    pub(super) default: Option<WineInstallation>,
    /// Of each installed build, by its version.
    builds: HashMap<String, Users>,
}

/// What runs on a build.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Users {
    pub(super) default: bool,
    /// The store clients, then the games, by name.
    names: Vec<String>,
    /// Games hidden from the Collection: counted, never named.
    hidden: usize,
    steam: bool,
}

impl Users {
    /// `shown`: the library of the Collection, that knows the games hidden from it.
    fn of(build: &Build, all: &Library, shown: &Library) -> Self {
        let mut games = vec![];
        let mut hidden = 0;
        // A client stands for its games, and a Linux game runs on no build.
        let runs = |g: &&Arc<CollectionGame>| g.client().is_none_or(|c| !build.clients.contains(&c)) && own_run_kind(g) != RunKind::Native;
        for g in build.games.iter().filter_map(|k| all.get(k)).filter(runs) {
            if shown.leaves_out(&g.app_name) {
                hidden += 1;
            } else {
                games.push(g.title.clone());
            }
        }
        games.sort_by_key(|t| t.to_lowercase());
        let mut names: Vec<String> = build.clients.iter().map(|c| c.name().to_string()).collect();
        names.extend(games);
        Self { default: build.default, names, hidden, steam: build.steam }
    }

    /// "Used by Battle.net, Control and 3 more".
    pub(super) fn line(&self) -> String {
        match (used_by(&self.names, self.hidden), self.steam) {
            (Some(games), true) => format!("{games} \u{b7} {}", tr!("Used in Steam")),
            (Some(games), false) => games,
            (None, true) => tr!("Used in Steam").into(),
            (None, false) if self.default => tr!("Runs the games without a build of their own").into(),
            (None, false) => tr!("Nothing uses it").into(),
        }
    }

    /// What removing the build changes. `next`: the default build after it.
    pub(super) fn after_removal(&self, next: Option<&str>) -> String {
        let set = !self.names.is_empty() || self.hidden > 0;
        let mut said: Vec<String> = vec![];
        match next {
            None => said.push(tr!("It is the only build on this PC: Windows games will not start until you install another.").into()),
            Some(build) if self.default && set => said.push(tr!("{build} becomes the default, also for the games set to this one.", build)),
            Some(build) if self.default => said.push(tr!("{build} becomes the default.", build)),
            Some(build) if set => said.push(tr!("The games set to it will run on {build}, the default.", build)),
            Some(_) => {}
        }
        if self.steam {
            said.push(tr!("Steam runs games with it too: choose another compatibility tool for them there.").into());
        }
        if said.is_empty() {
            said.push(tr!("Nothing uses it").into());
        }
        said.join(" ")
    }
}

/// "Used by Control, Hollow Knight and 3 more"; `None` when nothing does.
/// `unnamed` more of them are only counted.
pub(super) fn used_by(names: &[String], unnamed: usize) -> Option<String> {
    let total = names.len() + unnamed;
    let named = &names[..names.len().min(3)];
    Some(match (named.len(), total) {
        (_, 0) => return None,
        (0, n) => trn!(n, "Used by {n} game", "Used by {n} games"),
        (named_n, n) if named_n == n => tr!("Used by {games}", games = named.join(", ")),
        (named_n, n) => tr!("Used by {games} and {count} more", games = named.join(", "), count = n - named_n),
    })
}

struct Read {
    /// The library was read: what uses the builds and the prefixes is known.
    known: bool,
    usable: Vec<WineInstallation>,
    default: Option<WineInstallation>,
    builds: HashMap<String, Users>,
    prefixes: Found,
}

fn read(ctx: &Ctx, shown: Option<Arc<Library>>) -> Read {
    let paths = &ctx.data_paths;
    let library = |hidden: bool| Library::load_with(paths, hidden).map_err(|e| log::warn!("wine manager: loading the library: {e:#}")).ok();
    // The Collection's may still be loading: without the hidden games then, as it starts.
    let shown = shown.or_else(|| library(false).map(Arc::new));
    let (mut known, mut builds, mut titles) = (false, HashMap::new(), HashMap::new());
    if let Some((all, shown)) = library(true).zip(shown.as_deref()) {
        known = true;
        let installed = heronite_storage::installed_builds(ctx, &all);
        builds = installed.iter().map(|b| (b.release.version.clone(), Users::of(b, &all, shown))).collect();
        let games = all.games.iter().filter(|g| g.installed && own_run_kind(g) == RunKind::Wine);
        titles = games.map(|g| (g.app_name.clone(), (!shown.leaves_out(&g.app_name)).then(|| g.title.clone()))).collect();
    }
    let list = prefixes::list(paths, &home());
    Read {
        known,
        usable: heronite_wine::list_installations(paths).into_iter().filter(heronite_wine::default::usable).collect(),
        default: heronite_wine::default::current(paths),
        builds,
        prefixes: Found { new_dir: prefixes::new_prefix_dir(paths, &home()), titles, veiled: veiled(&list, shown.as_deref()), list },
    }
}

/// The prefixes of `list` with the name of a game hidden from `shown`; before
/// it is read, every one a game is set to.
pub(super) fn veiled(list: &[Prefix], shown: Option<&Library>) -> HashSet<PathBuf> {
    let of_hidden = |p: &&Prefix| shown.map_or(!p.games.is_empty(), |lib| p.of_hidden_games(lib));
    list.iter().filter(of_hidden).map(|p| p.path.clone()).collect()
}

impl WineManagerPage {
    /// The library the Collection shows. When it is not the one the games were
    /// named with, one of them may be hidden now: the names go at once.
    pub(super) fn shown_library(&mut self, cx: &App) -> Option<Arc<Library>> {
        let shown = GameArt::library(cx);
        let read_with = shown.as_ref().map(Arc::downgrade).unwrap_or_default();
        if !read_with.ptr_eq(&self.usage_lib) {
            self.usage.loaded = false;
            self.usage.builds.clear();
            self.prefixes.forget_games(shown.as_deref());
            self.usage_lib = read_with;
        }
        shown
    }

    /// Reads what the builds and prefixes are for. The latest call wins.
    pub(super) fn load_usage(&mut self, cx: &mut Context<Self>) {
        self.usage.loaded = false;
        self.usage.failed = false;
        self.usage_seq += 1;
        let seq = self.usage_seq;
        let ctx = Ctx::new(self.ctx.data_paths.clone(), self.ctx.app.clone());
        let shown = self.shown_library(cx);
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async move { read(&ctx, shown) }).await;
            this.update(cx, |this, cx| {
                if this.usage_seq != seq {
                    return;
                }
                this.usage = Usage {
                    loaded: found.known,
                    failed: !found.known,
                    read_once: true,
                    usable: found.usable,
                    default: found.default,
                    builds: found.builds,
                };
                this.set_prefixes(found.prefixes);
                if this.view == View::Prefixes {
                    this.measure_prefixes(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The installed builds, the default one first.
    pub(super) fn installed(&self) -> Vec<&WineVersionInfo> {
        let mut out: Vec<&WineVersionInfo> = self.releases.iter().filter(|r| r.installed()).collect();
        out.sort_by_key(|r| !self.is_default(r));
        out
    }

    pub(super) fn is_default(&self, r: &WineVersionInfo) -> bool {
        let dir = r.install_dir.as_deref().filter(|d| !d.is_empty());
        let default = self.usage.default.as_ref().map(|w| std::path::Path::new(&w.bin));
        r.installed() && dir.zip(default).is_some_and(|(dir, bin)| bin.starts_with(dir))
    }

    /// What runs on the build `r`; `None` until it was read.
    pub(super) fn users_of(&self, r: &WineVersionInfo) -> Option<&Users> {
        self.usage.builds.get(&r.version)
    }

    /// What a question says before it is known what a yes changes: there is no
    /// yes until then.
    pub(super) fn unknown_note(&self) -> &'static str {
        if self.usage.failed {
            tr!("Could not read what uses it: try again.")
        } else {
            tr!("Looking for what uses it\u{2026}")
        }
    }

    /// A question is about to be asked: reads again what it needs when that
    /// failed before.
    pub(super) fn retry_usage(&mut self, cx: &mut Context<Self>) {
        if self.usage.failed {
            self.load_usage(cx);
        }
    }

    /// What removing `r` changes, for the question before it; `None` until it
    /// is known.
    pub(super) fn removal_note(&self, r: &WineVersionInfo) -> Option<String> {
        let usage = &self.usage;
        if !usage.loaded {
            return None;
        }
        let Some(users) = self.users_of(r) else {
            // Its folder is gone: what is true of any build.
            return Some(tr!("Games set to it will run on the default build.").into());
        };
        let dir = r.install_dir.as_deref().unwrap_or_default();
        let stays = |w: &&WineInstallation| !std::path::Path::new(&w.bin).starts_with(dir);
        let others: Vec<WineInstallation> = usage.usable.iter().filter(stays).cloned().collect();
        // As `heronite_wine::default::ensure_default` picks it.
        let next = usage.default.as_ref().filter(stays).or_else(|| heronite_wine::default::best(&others));
        Some(users.after_removal(next.map(|w| display_wine_name(&w.name)).as_deref()))
    }

    /// Makes `w` the build of the games without one of their own.
    pub(super) fn set_default(&mut self, w: WineInstallation, cx: &mut Context<Self>) {
        self.default_open = false;
        let before = self.usage.default.replace(w.clone());
        let paths = self.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let value = wine_to_value(&w);
                    game_config::set_global_setting(&paths, &home(), "wineVersion", value)
                })
                .await;
            this.update(cx, |this, cx| {
                if let Err(e) = res {
                    this.usage.default = before;
                    this.toast(tr!("Could not save the setting: {error}", error = format!("{e:#}")), true, cx);
                }
                this.load_usage(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The source a new setup starts from: GE-Proton where it is offered.
    pub(super) fn first_source(&self) -> Source {
        let ge = heronite_wine::Repository::ProtonGe.kind();
        self.sources.iter().find(|s| s.kind() == ge).unwrap_or(&self.sources[0]).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn users(names: &[&str], hidden: usize) -> Users {
        Users { names: names.iter().map(|n| n.to_string()).collect(), hidden, ..Default::default() }
    }

    // On Windows no game runs on a build.
    #[cfg(not(windows))]
    #[test]
    fn hidden_games_are_counted_and_never_named() {
        use heronite_data::DataPaths;
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let write = |p: std::path::PathBuf, v: serde_json::Value| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, v.to_string()).unwrap();
        };
        let game = |app: &str| json!({ "app_name": app, "title": app, "runner": "sideload", "is_installed": true, "install": {} });
        write(paths.root.join("sideload_apps/library.json"), json!({ "games": [game("Seen"), game("Secret")] }));
        write(paths.store_config(), json!({ "games": { "hidden": [{ "appName": "Secret", "title": "Secret" }] } }));
        let (all, shown) = (Library::load_with(&paths, true).unwrap(), Library::load(&paths).unwrap());
        let build = Build {
            release: WineVersionInfo::default(),
            dir: dir.path().into(),
            default: false,
            games: vec!["sideload_Secret".into(), "sideload_Seen".into()],
            clients: vec![],
            steam: false,
        };
        assert_eq!(Users::of(&build, &all, &shown).line(), "Used by Seen and 1 more");
        assert_eq!(Users::of(&build, &all, &all).line(), "Used by Secret, Seen", "while the Collection shows them");
        let prefix = |name: &str, games: &[&str]| Prefix {
            path: name.into(),
            name: name.into(),
            kind: prefixes::PrefixKind::Proton,
            games: games.iter().map(|g| g.to_string()).collect(),
            default: false,
        };
        let list = [prefix("Secret", &["Secret"]), prefix("Both", &["Secret", "Seen"]), prefix("Free", &[])];
        assert_eq!(veiled(&list, Some(&shown)), HashSet::from(["Secret".into()]));
        assert_eq!(veiled(&list, Some(&all)), HashSet::new());
        assert_eq!(users(&["A", "B", "C", "D"], 1).line(), "Used by A, B, C and 2 more");
        assert_eq!(users(&[], 2).line(), "Used by 2 games");
        assert_eq!(users(&[], 0).line(), "Nothing uses it");
    }

    #[test]
    fn removing_a_build_says_what_it_changes() {
        let next = Some("GE");
        assert_eq!(users(&[], 0).after_removal(next), "Nothing uses it");
        assert_eq!(users(&["A"], 0).after_removal(next), "The games set to it will run on GE, the default.");
        assert_eq!(users(&[], 1).after_removal(next), users(&["A"], 0).after_removal(next), "a hidden game counts");
        let default = Users { default: true, ..users(&["A"], 0) };
        assert_eq!(default.after_removal(next), "GE becomes the default, also for the games set to this one.");
        assert!(default.after_removal(None).starts_with("It is the only build"));
        assert!(Users { steam: true, ..users(&[], 0) }.after_removal(next).starts_with("Steam runs games with it"));
    }
}
