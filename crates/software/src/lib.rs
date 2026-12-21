//! The programs installed on this computer, for the user to pick software
//! tools from (`heronite_data::software`), and their icons.
//!
//! Nothing is added by itself: a scan only lists.

mod blacklist;
mod gaming;
pub mod icons;
mod scan;

use std::collections::{HashMap, HashSet};

use heronite_data::fuzzy::fold;
use heronite_data::software::{canonical_path, Launch};
use heronite_data::Library;

/// A program found on the computer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Program {
    /// The id its tool gets when added ([`Launch::id`]).
    pub id: String,
    pub name: String,
    /// Who made it, what it is, or where it is: the line under its name.
    pub detail: String,
    pub launch: Launch,
    /// Linux: the icon its menu entry names.
    pub icon: Option<String>,
    /// One of the programs people run beside their games.
    pub gaming: bool,
}

/// A menu entry as it was read.
#[derive(Clone, Debug, Default)]
struct Candidate {
    name: String,
    launch: Launch,
    /// The publisher (Windows) or the entry's comment (Linux).
    detail: Option<String>,
    install_dir: Option<String>,
    icon: Option<String>,
    /// The menu entry says it is a game and nothing else.
    game: bool,
}

/// The games already in the Collection, whose menu entries are not software.
#[derive(Clone, Debug, Default)]
pub struct Games {
    dirs: Vec<String>,
    app_ids: HashSet<String>,
}

impl Games {
    /// The games a store, client or launcher installed. The ones added by
    /// hand are left out: people add their tools that way too.
    pub fn of(lib: &Library) -> Self {
        let mut out = Self::default();
        for g in &lib.games {
            let kind = g.launch_kind.as_deref();
            let theirs = kind == Some("steam-uri") || kind == Some(heronite_data::launchers::LAUNCH_KIND) || g.client().is_some();
            if g.is_xbox() {
                out.app_ids.extend(g.meta.as_deref().and_then(|m| m.launcher_args.as_deref()).map(str::to_lowercase));
            } else if g.runner == "sideload" && !theirs {
                continue;
            }
            // Not a folder many programs share.
            out.dirs.extend(g.game.install.install_path.as_deref().map(canonical_path).filter(|d| d.matches('\\').count() >= 2));
        }
        out
    }

    fn has(&self, candidate: &Candidate) -> bool {
        if candidate.launch.app_id.as_deref().is_some_and(|id| self.app_ids.contains(&id.to_lowercase())) {
            return true;
        }
        let target = canonical_path(&candidate.launch.target);
        self.dirs.iter().any(|d| target.strip_prefix(d.as_str()).is_some_and(|rest| rest.starts_with('\\')))
    }
}

/// The programs installed on this computer but `games`, by name. Reads
/// folders, the registry or, inside Heronite's Flatpak, asks the host: off
/// the UI thread.
pub fn installed(games: &Games) -> anyhow::Result<Vec<Program>> {
    let found = scan::candidates()?;
    let total = found.len();
    let programs = pick(found, games);
    log::info!("software: {} programs of {total} menu entries", programs.len());
    Ok(programs)
}

fn pick(found: Vec<Candidate>, games: &Games) -> Vec<Program> {
    let mut by_key: HashMap<String, Program> = HashMap::new();
    for candidate in found {
        if let Some(rule) = blacklist::blocked_by(&candidate) {
            log::debug!("software: {} left out ({rule})", candidate.name);
            continue;
        }
        let gaming = gaming::is_gaming(&candidate.name);
        // A known launcher stays, also when a game of its store is kept in its folder.
        if !gaming && (candidate.game || games.has(&candidate)) {
            continue;
        }
        by_key.entry(candidate.launch.key()).or_insert_with(|| {
            let detail = candidate.detail.or(candidate.install_dir).unwrap_or_else(|| candidate.launch.target.clone());
            Program { id: candidate.launch.id(), name: candidate.name, detail, launch: candidate.launch, icon: candidate.icon, gaming }
        });
    }
    let mut out: Vec<Program> = by_key.into_values().collect();
    out.sort_by_cached_key(|p| (fold(&p.name), p.id.clone()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(name: &str, target: &str, arguments: &str) -> Candidate {
        let launch = Launch { target: target.into(), arguments: arguments.into(), ..Default::default() };
        Candidate { name: name.into(), launch, ..Default::default() }
    }

    #[test]
    fn programs_come_once_by_name_without_the_games() {
        let games = Games { dirs: vec![canonical_path(r"D:\Games\Portal 2")], app_ids: HashSet::from(["studio.game_abc!game".into()]) };
        let mut packaged = candidate("Store game", "", "");
        packaged.launch.app_id = Some("Studio.Game_abc!Game".into());
        let mut solitaire = candidate("Solitaire", "/usr/bin/sol", "");
        solitaire.game = true;
        let mut lutris = candidate("Lutris", "/usr/bin/lutris", "");
        lutris.game = true;
        let found = vec![
            candidate("Zoom", r"C:\Zoom\zoom.exe", ""),
            candidate("Discord", r"C:\Discord\Update.exe", "--processStart Discord.exe"),
            candidate("Discord", r"c:/discord/update.exe", "--processStart Discord.exe"),
            candidate("Portal 2", r"D:\Games\Portal 2\portal2.exe", ""),
            candidate("Portal 2 tools", r"D:\Games\Portal 2 tools\kit.exe", ""),
            candidate("Uninstall Zoom", r"C:\Zoom\zoom.exe", "/remove"),
            packaged,
            solitaire,
            lutris,
        ];
        let programs = pick(found, &games);
        assert_eq!(programs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Discord", "Lutris", "Portal 2 tools", "Zoom"]);
        assert!(programs[0].gaming && !programs[3].gaming);
        assert_eq!(programs[3].id, programs[3].launch.id());
    }

    #[test]
    fn a_web_app_of_the_same_browser_is_a_program_of_its_own() {
        let browser = r"C:\Chrome\chrome_proxy.exe";
        let programs = pick(vec![candidate("Mail", browser, "--app-id=a"), candidate("Maps", browser, "--app-id=b")], &Games::default());
        assert_eq!(programs.len(), 2);
    }

    /// `cargo test -p heronite-software -- --ignored --nocapture`: what this computer gives.
    #[test]
    #[ignore = "reads this computer"]
    fn list_this_computer() {
        let icons = tempfile::tempdir().unwrap();
        for p in installed(&Games::default()).unwrap() {
            let icon = icons::ensure(icons.path(), &p.id, &p.launch, p.icon.as_deref()).is_some();
            println!("{}{} {:<44} {:<40} {:?}", if p.gaming { "*" } else { " " }, if icon { "i" } else { " " }, p.name, p.detail, p.launch);
        }
    }
}
