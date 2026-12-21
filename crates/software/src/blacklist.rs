//! Leaving out what the system's menu lists but nobody would add as software:
//! uninstallers, manuals, runtimes, updaters, administration consoles, links
//! to games. The rules are `data/software-blacklist.json`.
//!
//! An entry is left out when a rule matches it and no `allow` rule does.
//! Matching ignores case and accents and treats `\` as `/`. `exact` compares
//! the whole value; `fuzzy` takes `*` as any run of characters over the whole
//! value, and a pattern without `*` matches anywhere in it.

use std::sync::OnceLock;

use heronite_data::fuzzy::fold;
use serde::Deserialize;

use crate::Candidate;

const RULES: &str = include_str!("../../../data/software-blacklist.json");

#[derive(Default, Deserialize)]
struct File {
    allow: Vec<Rule>,
    rules: Vec<Rule>,
}

#[derive(Deserialize)]
struct Rule {
    id: String,
    field: Field,
    #[serde(rename = "match")]
    mode: Mode,
    patterns: Vec<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Field {
    Title,
    Aumid,
    Target,
    Arguments,
    Shortcut,
    InstallDir,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Mode {
    Fuzzy,
    Exact,
}

impl Rule {
    fn matches(&self, candidate: &Candidate) -> bool {
        let launch = &candidate.launch;
        let value = match self.field {
            Field::Title => candidate.name.as_str(),
            Field::Aumid => launch.app_id.as_deref().unwrap_or_default(),
            Field::Target => &launch.target,
            Field::Arguments => &launch.arguments,
            Field::Shortcut => launch.entry.as_deref().unwrap_or_default(),
            Field::InstallDir => candidate.install_dir.as_deref().unwrap_or_default(),
        };
        let value = normalize(value);
        !value.is_empty()
            && self.patterns.iter().any(|p| match self.mode {
                Mode::Exact => value == *p,
                Mode::Fuzzy if p.contains('*') => wildcard(p, &value),
                Mode::Fuzzy => value.contains(p.as_str()),
            })
    }
}

fn file() -> &'static File {
    static FILE: OnceLock<File> = OnceLock::new();
    FILE.get_or_init(|| {
        let mut file: File = serde_json::from_str(RULES).unwrap_or_else(|e| {
            log::error!("the software blacklist does not parse: {e}");
            File::default()
        });
        for rule in file.allow.iter_mut().chain(&mut file.rules) {
            for pattern in &mut rule.patterns {
                *pattern = normalize(pattern);
            }
        }
        file
    })
}

/// The id of the rule that leaves `candidate` out, `None` when it stays.
pub(crate) fn blocked_by(candidate: &Candidate) -> Option<&'static str> {
    let file = file();
    if file.allow.iter().any(|r| r.matches(candidate)) {
        return None;
    }
    file.rules.iter().find(|r| r.matches(candidate)).map(|r| r.id.as_str())
}

fn normalize(text: &str) -> String {
    fold(&text.trim().replace('\\', "/"))
}

/// `*` is any run of characters (also none); the rest must match the whole
/// value, in order and without overlapping.
fn wildcard(pattern: &str, value: &str) -> bool {
    let mut pieces: Vec<&str> = pattern.split('*').collect();
    let (Some(last), true) = (pieces.pop(), !pieces.is_empty()) else { return pattern == value };
    let first = pieces.remove(0);
    let Some(mut rest) = value.strip_prefix(first) else { return false };
    for piece in pieces.into_iter().filter(|p| !p.is_empty()) {
        let Some(at) = rest.find(piece) else { return false };
        rest = &rest[at + piece.len()..];
    }
    rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use heronite_data::software::Launch;

    use super::*;

    fn app(name: &str) -> Candidate {
        shortcut(name, &format!(r"C:\Apps\{name}\{name}.exe"), &format!(r"C:\ProgramData\Start Menu\Programs\{name}.lnk"))
    }

    fn shortcut(name: &str, target: &str, entry: &str) -> Candidate {
        let launch = Launch { target: target.into(), entry: Some(entry.into()), ..Default::default() };
        Candidate { name: name.into(), launch, ..Default::default() }
    }

    fn packaged(name: &str, id: &str) -> Candidate {
        Candidate { name: name.into(), launch: Launch { app_id: Some(id.into()), ..Default::default() }, ..Default::default() }
    }

    #[test]
    fn wildcards_are_anchored_ordered_and_do_not_overlap() {
        for (pattern, value) in
            [("hello*", "hello world"), ("*world", "hello world"), ("he*wo*ld", "hello world"), ("*", ""), ("a*b", "ab")]
        {
            assert!(wildcard(pattern, value), "{pattern} {value}");
        }
        for (pattern, value) in [("goodbye*", "hello"), ("*goodbye*", "hello"), ("a*a", "a"), ("ab*ab", "ab"), ("b*a", "ab")] {
            assert!(!wildcard(pattern, value), "{pattern} {value}");
        }
    }

    #[test]
    fn what_nobody_would_add_is_left_out() {
        assert!(!file().rules.is_empty() && !file().allow.is_empty(), "the rules did not load");
        let mut game = app("Portal 2");
        game.launch.arguments = "steam://rungameid/620".into();
        for candidate in [
            app("Uninstall Maple 2024"),
            app("Maple 2024 Uninstall (x64)"),
            shortcut("Remove Bar", r"C:\Windows\System32\msiexec.exe", r"C:\Programs\Remove Bar.lnk"),
            shortcut("Foo", r"C:\Program Files\Foo\unins000.exe", r"C:\Programs\Foo.lnk"),
            shortcut("Docs", r"C:\Program Files\Foo\manual.pdf", r"C:\Programs\Docs.lnk"),
            shortcut(
                "Task Scheduler",
                r"C:\Windows\System32\taskschd.msc",
                r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Administrative Tools\Task Scheduler.lnk",
            ),
            app("Developer Command Prompt for VS 2022"),
            app("Foo Crash Reporter"),
            app("Visual C++ 2015 Redistributable (x64)"),
            packaged("Shell Host", "Microsoft.Windows.ShellExperienceHost_cw5n1h2txyewy!App"),
            game,
        ] {
            assert!(blocked_by(&candidate).is_some(), "{} should be left out", candidate.name);
        }
    }

    #[test]
    fn real_programs_stay() {
        // Squirrel programs start through Update.exe.
        let mut slack = shortcut("Slack", r"C:\Users\x\AppData\Local\slack\Update.exe", r"C:\Programs\Slack.lnk");
        slack.launch.arguments = "--processStart slack.exe".into();
        for candidate in [
            app("OBS Studio (64bit)"),
            app("Discord"),
            app("Visual Studio Code"),
            app("HelpMaker Pro"),
            app(".NET Reflector 11.1"),
            packaged("Snipping Tool", "Microsoft.ScreenSketch_8wekyb3d8bbwe!App"),
            packaged("Get Help", "Microsoft.GetHelp_8wekyb3d8bbwe!App"),
            shortcut("Files", "/usr/bin/nautilus", "/usr/share/applications/org.gnome.Nautilus.desktop"),
            slack,
        ] {
            assert_eq!(blocked_by(&candidate), None, "{} should stay", candidate.name);
        }
    }
}
