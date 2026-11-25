//! Dropping the scan results that are not apps: unresolved package names,
//! Windows shell hosts, runtimes, uninstallers, helper shortcuts and the like.
//!
//! The rules are `data/app_blacklist.json`, built into the program. A user file
//! (`local_library/app-blacklist.json`, same format) adds rules and allow
//! entries and can switch a group of the built-in rules off:
//!
//! ```json
//! { "groups": { "windows-admin-tools": { "enabled": false } },
//!   "rules": [ { "id": "mine", "field": "title", "match": "fuzzy", "patterns": ["My *"] } ] }
//! ```
//!
//! An entry is dropped when an enabled rule matches it and no allow rule does.
//! Matching ignores case and diacritics and treats `\` as `/`. `exact` compares
//! the whole value; `fuzzy` takes `*` as "any run of characters" over the whole
//! value, and a pattern without `*` matches anywhere in the value.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;

use heronite_data::apps::AppCandidate;
use heronite_data::fuzzy::fold;
use serde::Deserialize;

const BUNDLED: &str = include_str!("../../../data/app_blacklist.json");

/// The file as written. Keys this module does not use (`version`, `matching`...)
/// are documentation.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlacklistConfig {
    #[serde(default)]
    pub groups: BTreeMap<String, GroupConfig>,
    #[serde(default)]
    pub allow: Vec<Rule>,
    #[serde(default)]
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupConfig {
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    #[serde(default)]
    pub id: String,
    /// Rules of a group follow the group's `enabled`; no group is always on.
    #[serde(default)]
    pub group: String,
    pub field: Field,
    #[serde(default, rename = "match")]
    pub mode: Mode,
    pub patterns: Vec<String>,
}

/// What a rule looks at. A name this version does not know never matches, so a
/// newer file still loads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Field {
    Title,
    Aumid,
    Target,
    Arguments,
    Shortcut,
    InstallDir,
    Publisher,
    Exe,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    Fuzzy,
    Exact,
}

const FIELDS: usize = 8;

impl Field {
    fn slot(self) -> Option<usize> {
        match self {
            Field::Title => Some(0),
            Field::Aumid => Some(1),
            Field::Target => Some(2),
            Field::Arguments => Some(3),
            Field::Shortcut => Some(4),
            Field::InstallDir => Some(5),
            Field::Publisher => Some(6),
            Field::Exe => Some(7),
            Field::Unknown => None,
        }
    }
}

/// A rule with its patterns folded once.
#[derive(Clone, Debug)]
struct Compiled {
    id: String,
    group: String,
    slot: usize,
    mode: Mode,
    patterns: Vec<String>,
}

impl Compiled {
    fn new(rule: &Rule) -> Option<Self> {
        let patterns: Vec<String> = rule.patterns.iter().map(|pattern| normalize(pattern)).filter(|pattern| !pattern.is_empty()).collect();
        let slot = rule.field.slot()?;
        (!patterns.is_empty()).then(|| Self { id: rule.id.clone(), group: rule.group.clone(), slot, mode: rule.mode, patterns })
    }

    fn matches(&self, values: &[Option<String>; FIELDS]) -> bool {
        let Some(value) = values[self.slot].as_deref() else { return false };
        self.patterns.iter().any(|pattern| matches_pattern(self.mode, pattern, value))
    }
}

/// The rules that decide which scan results are dropped.
#[derive(Clone, Debug, Default)]
pub struct Blacklist {
    groups: BTreeMap<String, bool>,
    allow: Vec<Compiled>,
    rules: Vec<Compiled>,
}

impl Blacklist {
    pub fn from_config(config: &BlacklistConfig) -> Self {
        Self {
            groups: config.groups.iter().map(|(name, group)| (name.clone(), group.enabled)).collect(),
            allow: config.allow.iter().filter_map(Compiled::new).collect(),
            rules: config.rules.iter().filter_map(Compiled::new).collect(),
        }
    }

    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str::<BlacklistConfig>(json).map(|config| Self::from_config(&config))
    }

    /// The built-in rules only.
    pub fn bundled() -> Self {
        static CONFIG: OnceLock<BlacklistConfig> = OnceLock::new();
        let config = CONFIG.get_or_init(|| {
            serde_json::from_str(BUNDLED).unwrap_or_else(|error| {
                log::error!("Apps blacklist: the built-in rules do not parse: {error}");
                BlacklistConfig::default()
            })
        });
        Self::from_config(config)
    }

    /// The built-in rules plus the user's file, when there is a readable one.
    /// A user group entry replaces the built-in group of the same name.
    pub fn with_user_file(path: Option<&Path>) -> Self {
        let mut blacklist = Self::bundled();
        let Some(path) = path else { return blacklist };
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return blacklist,
            Err(error) => {
                log::warn!("Apps blacklist: cannot read {}: {error}", path.display());
                return blacklist;
            }
        };
        match serde_json::from_str::<BlacklistConfig>(&text) {
            Ok(user) => blacklist.extend(&user),
            Err(error) => log::warn!("Apps blacklist: ignoring {}: {error}", path.display()),
        }
        blacklist
    }

    fn extend(&mut self, user: &BlacklistConfig) {
        for (name, group) in &user.groups {
            self.groups.insert(name.clone(), group.enabled);
        }
        self.allow.extend(user.allow.iter().filter_map(Compiled::new));
        self.rules.extend(user.rules.iter().filter_map(Compiled::new));
    }

    fn group_enabled(&self, group: &str) -> bool {
        group.is_empty() || self.groups.get(group).copied().unwrap_or(true)
    }

    /// The id of the rule that drops `candidate`, or `None` when it stays.
    pub fn blocked_by(&self, candidate: &AppCandidate) -> Option<&str> {
        let values = field_values(candidate);
        if self.allow.iter().any(|rule| rule.matches(&values)) {
            return None;
        }
        self.rules.iter().find(|rule| self.group_enabled(&rule.group) && rule.matches(&values)).map(|rule| rule.id.as_str())
    }

    pub fn is_blacklisted(&self, candidate: &AppCandidate) -> bool {
        self.blocked_by(candidate).is_some()
    }
}

/// Removes what the blacklist drops, keeping the order.
pub fn filter_candidates(candidates: Vec<AppCandidate>, blacklist: &Blacklist) -> Vec<AppCandidate> {
    let before = candidates.len();
    let kept: Vec<AppCandidate> = candidates
        .into_iter()
        .filter(|candidate| match blacklist.blocked_by(candidate) {
            Some(rule) => {
                log::debug!("Apps blacklist: dropped '{}' (rule {rule})", candidate.name);
                false
            }
            None => true,
        })
        .collect();
    log::info!("Apps blacklist: kept {} of {} scanned entries", kept.len(), before);
    kept
}

fn normalize(text: &str) -> String {
    fold(text.trim().replace('\\', "/").as_str())
}

fn present(text: Option<&str>) -> Option<String> {
    text.map(str::trim).filter(|text| !text.is_empty()).map(normalize)
}

fn field_values(candidate: &AppCandidate) -> [Option<String>; FIELDS] {
    [
        present(Some(&candidate.name)),
        present(candidate.launch.aumid.as_deref()),
        present(Some(&candidate.launch.target)),
        present(Some(&candidate.launch.arguments)),
        present(candidate.launch.shortcut.as_deref()),
        present(candidate.install_dir.as_deref()),
        present(candidate.publisher.as_deref()),
        present(candidate.exe.as_deref()),
    ]
}

fn matches_pattern(mode: Mode, pattern: &str, value: &str) -> bool {
    match mode {
        Mode::Exact => value == pattern,
        Mode::Fuzzy if pattern.contains('*') => wildcard(pattern, value),
        Mode::Fuzzy => value.contains(pattern),
    }
}

/// `*` is any run of characters (also none); the rest must match the whole
/// value, in order and without overlapping.
fn wildcard(pattern: &str, value: &str) -> bool {
    let mut pieces: Vec<&str> = pattern.split('*').collect();
    let (Some(last), true) = (pieces.pop(), !pieces.is_empty()) else { return pattern == value };
    let first = pieces.remove(0);
    let Some(mut rest) = value.strip_prefix(first) else { return false };
    for piece in pieces.into_iter().filter(|piece| !piece.is_empty()) {
        let Some(at) = rest.find(piece) else { return false };
        rest = &rest[at + piece.len()..];
    }
    rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use heronite_data::apps::{AppLaunch, AppOrigin};

    use super::*;

    fn app(name: &str) -> AppCandidate {
        AppCandidate::new(name, AppLaunch { target: format!(r"C:\Apps\{name}\{name}.exe"), ..Default::default() }, AppOrigin::StartMenu)
    }

    fn packaged(name: &str, aumid: &str, dir: &str) -> AppCandidate {
        let mut candidate = AppCandidate::new(name, AppLaunch { aumid: Some(aumid.into()), ..Default::default() }, AppOrigin::Packaged);
        candidate.install_dir = Some(dir.into());
        candidate
    }

    fn shortcut(name: &str, target: &str, shortcut: &str) -> AppCandidate {
        let mut candidate = AppCandidate::new(
            name,
            AppLaunch { target: target.into(), shortcut: Some(shortcut.into()), ..Default::default() },
            AppOrigin::StartMenu,
        );
        candidate.exe = target.to_ascii_lowercase().ends_with(".exe").then(|| target.to_string());
        candidate
    }

    #[test]
    fn wildcards_are_anchored_ordered_and_do_not_overlap() {
        assert!(wildcard("hello*", "hello world"));
        assert!(wildcard("*world", "hello world"));
        assert!(wildcard("he*wo*ld", "hello world"));
        assert!(wildcard("*", ""));
        assert!(wildcard("a*b", "ab"));
        assert!(!wildcard("goodbye*", "hello world"));
        assert!(!wildcard("*goodbye*", "hello world"));
        assert!(!wildcard("a*a", "a"));
        assert!(!wildcard("ab*ab", "ab"));
        assert!(!wildcard("b*a", "ab"));
    }

    #[test]
    fn exact_compares_the_whole_value_and_fuzzy_without_a_star_is_a_substring() {
        let blacklist = Blacklist::from_json(
            r#"{ "rules": [
                { "id": "exact", "field": "title", "match": "exact", "patterns": ["Task Scheduler"] },
                { "id": "sub", "field": "title", "patterns": ["uninstall"] }
            ] }"#,
        )
        .unwrap();
        assert_eq!(blacklist.blocked_by(&app("TASK scheduler")), Some("exact"));
        assert_eq!(blacklist.blocked_by(&app("Task Scheduler Pro")), None);
        assert_eq!(blacklist.blocked_by(&app("Foo Uninstaller")), Some("sub"));
    }

    #[test]
    fn separators_case_and_missing_fields_are_handled() {
        let blacklist = Blacklist::from_json(
            r#"{ "rules": [
                { "id": "dir", "field": "installDir", "patterns": ["*/windows/systemapps/*"] },
                { "id": "pub", "field": "publisher", "match": "exact", "patterns": ["Acme"] }
            ] }"#,
        )
        .unwrap();
        let system = packaged("Host", "Host_x!App", r"C:\WINDOWS\SystemApps\Host_x");
        assert_eq!(blacklist.blocked_by(&system), Some("dir"));
        assert_eq!(blacklist.blocked_by(&app("No publisher or dir")), None);
    }

    #[test]
    fn allow_rules_beat_blacklist_rules_and_groups_can_be_off() {
        let blacklist = Blacklist::from_json(
            r#"{ "groups": { "off": { "enabled": false } },
                 "allow": [ { "field": "aumid", "patterns": ["Microsoft.GetHelp*"] } ],
                 "rules": [
                    { "id": "help", "field": "title", "patterns": ["* Help"] },
                    { "id": "off-rule", "group": "off", "field": "title", "patterns": ["Narrator"] }
                 ] }"#,
        )
        .unwrap();
        assert_eq!(blacklist.blocked_by(&app("Maple Help")), Some("help"));
        assert_eq!(
            blacklist.blocked_by(&packaged("Get Help", "Microsoft.GetHelp_8wekyb3d8bbwe!App", r"C:\Program Files\WindowsApps\x")),
            None
        );
        assert_eq!(blacklist.blocked_by(&app("Narrator")), None);
    }

    #[test]
    fn unknown_fields_and_extra_keys_do_not_break_loading() {
        let blacklist = Blacklist::from_json(
            r#"{ "version": 9, "futureKey": [], "rules": [
                { "id": "future", "field": "somethingNew", "patterns": ["x"] },
                { "id": "ok", "field": "title", "patterns": ["zzz"], "reason": "r", "extra": 1 }
            ] }"#,
        )
        .unwrap();
        assert_eq!(blacklist.blocked_by(&app("zzz")), Some("ok"));
        assert_eq!(blacklist.blocked_by(&app("x")), None);
    }

    #[test]
    fn the_built_in_rules_load_and_drop_windows_internals() {
        let blacklist = Blacklist::bundled();
        assert!(!blacklist.rules.is_empty() && !blacklist.allow.is_empty(), "the built-in file did not load");
        let junk = [
            app("@{MicrosoftWindows.54792954.Filons_1000.26100.4202.0_x64__cw5n1h2txyewy?ms-resource://MicrosoftWindows.54792954.Filons/Resources/ProductPkgDisplayName}"),
            packaged("Shell Host", "Microsoft.Windows.ShellExperienceHost_cw5n1h2txyewy!App", r"C:\Windows\SystemApps\Microsoft.Windows.ShellExperienceHost_cw5n1h2txyewy"),
            packaged("Xbox Identity Provider", "Microsoft.XboxIdentityProvider_8wekyb3d8bbwe!App", r"C:\Program Files\WindowsApps\x"),
            app("Uninstall Maple 2024"),
            app("Maple 2024 Uninstall (x64)"),
            shortcut("Remove Bar", r"C:\Windows\System32\msiexec.exe", r"C:\ProgramData\Start Menu\Programs\Remove Bar.lnk"),
            shortcut("Foo", r"C:\Program Files\Foo\unins000.exe", r"C:\ProgramData\Start Menu\Programs\Foo\Foo.lnk"),
            shortcut("Docs", r"C:\Program Files\Foo\manual.pdf", r"C:\ProgramData\Start Menu\Programs\Foo\Docs.lnk"),
            shortcut("Task Scheduler", r"C:\Windows\System32\taskschd.msc", r"C:\ProgramData\Start Menu\Programs\Administrative Tools\Task Scheduler.lnk"),
            shortcut("Narrator", r"C:\Windows\System32\Narrator.exe", r"C:\ProgramData\Start Menu\Programs\Accessibility\Narrator.lnk"),
            app("Developer Command Prompt for VS 2022"),
            app("Foo Crash Reporter"),
            app("Visual C++ 2015 Redistributable (x64)"),
        ];
        for candidate in &junk {
            assert!(blacklist.is_blacklisted(candidate), "{} should be dropped", candidate.name);
        }
    }

    #[test]
    fn real_apps_are_kept() {
        let blacklist = Blacklist::bundled();
        let mut keep = vec![
            app("Google Chrome"),
            app("Discord"),
            app("Microsoft Excel"),
            app("Microsoft Word"),
            app("Visual Studio Code"),
            app("Visual Studio Installer"),
            app("HelpMaker Pro"),
            app(".NET Reflector 11.1"),
            app("Remote Desktop Connection"),
            app("Character Map"),
            packaged(
                "Windows Notepad",
                "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App",
                r"C:\Program Files\WindowsApps\Microsoft.WindowsNotepad",
            ),
            packaged("Snipping Tool", "Microsoft.ScreenSketch_8wekyb3d8bbwe!App", r"C:\Program Files\WindowsApps\Microsoft.ScreenSketch"),
            packaged("Get Help", "Microsoft.GetHelp_8wekyb3d8bbwe!App", r"C:\Program Files\WindowsApps\Microsoft.GetHelp"),
        ];
        // Squirrel apps start through Update.exe: never drop on that name.
        let mut slack = shortcut("Slack", r"C:\Users\x\AppData\Local\slack\Update.exe", r"C:\Users\x\Start Menu\Programs\Slack.lnk");
        slack.launch.arguments = "--processStart slack.exe".into();
        keep.push(slack);
        for candidate in &keep {
            assert_eq!(blacklist.blocked_by(candidate), None, "{} should be kept", candidate.name);
        }
    }

    #[test]
    fn a_user_file_adds_rules_and_turns_groups_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app-blacklist.json");
        let task = shortcut(
            "Task Scheduler",
            r"C:\Windows\System32\taskschd.msc",
            r"C:\ProgramData\Start Menu\Programs\Administrative Tools\Task Scheduler.lnk",
        );
        assert!(Blacklist::bundled().is_blacklisted(&task));

        std::fs::write(
            &path,
            r#"{ "groups": { "windows-admin-tools": { "enabled": false } },
                 "rules": [ { "id": "mine", "field": "title", "patterns": ["My Tool*"] } ] }"#,
        )
        .unwrap();
        let blacklist = Blacklist::with_user_file(Some(&path));
        assert!(!blacklist.is_blacklisted(&task));
        assert_eq!(blacklist.blocked_by(&app("My Tool 2")), Some("mine"));
        assert!(blacklist.is_blacklisted(&app("Uninstall Foo")), "the built-in rules still apply");
    }

    #[test]
    fn a_missing_or_broken_user_file_leaves_the_built_in_rules() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("none.json");
        assert!(Blacklist::with_user_file(Some(&missing)).is_blacklisted(&app("Uninstall Foo")));
        let broken = dir.path().join("broken.json");
        std::fs::write(&broken, "{ not json").unwrap();
        assert!(Blacklist::with_user_file(Some(&broken)).is_blacklisted(&app("Uninstall Foo")));
        assert!(Blacklist::with_user_file(None).is_blacklisted(&app("Uninstall Foo")));
    }

    #[test]
    fn filter_keeps_the_order_of_what_stays() {
        let kept = filter_candidates(vec![app("B"), app("Uninstall X"), app("A")], &Blacklist::bundled());
        assert_eq!(kept.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["B", "A"]);
    }
}
