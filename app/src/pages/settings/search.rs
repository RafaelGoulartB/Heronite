use heronite_data::fuzzy;
use heronite_i18n::tr;
use heronite_metadata::sources::builtin_descriptors;

use super::{Section, Topic};
use crate::dialogs::settings_panel::logic::{default_sections, Section as Tab};
use crate::overlay::labels;

const SHOWN: usize = 3;

/// A setting belongs to one tab. Search and the tab strip use the same order.
pub(super) const TOPICS: &[(Section, Topic, &[&str])] = &[
    (
        Section::General,
        Topic::App,
        &[
            "Language and region",
            "Interface language",
            "Time format",
            "Startup",
            "Start with the system",
            "Start minimized",
            "System tray",
            "Keep in the tray when closed",
            "Dark tray icon",
            "Hide the tray icon",
            "Window",
            "Open the window on",
        ],
    ),
    (Section::General, Topic::Paths, &["Folders", "Default install folder", "Folder for new Wine prefixes", "Steam folder"]),
    (
        Section::General,
        Topic::Games,
        &[
            "When a game starts and ends",
            "Minimize when a game starts",
            "Close Heronite when a game starts",
            "Stay hidden when a shortcut starts a game",
            "Start Steam in the background",
            "Close Steam when the game ends",
            "Steam launch command",
            "Count play time only while the game is in focus",
            "Count games started outside Heronite",
            "Also check running programs",
            "Game shortcuts",
            "Add desktop shortcuts automatically",
            "Add games to start menu automatically",
            "Add games to Steam automatically",
        ],
    ),
    (
        Section::Overlay,
        Topic::Panel,
        &[
            "Turn on the overlay",
            "Tabs of the panel",
            "Frame generation",
            "Opening it",
            "Side of the screen",
            "Open it without a game too",
            "Status",
            "Desktop",
            "Controllers",
        ],
    ),
    (
        Section::Overlay,
        Topic::Shortcuts,
        &[
            "Controller button",
            "Keyboard",
            "Open it with a keyboard shortcut",
            "Keyboard shortcut",
            "Shortcuts without opening it",
            labels::BUTTON_HELD,
            labels::VOLUME,
            "Volume step",
            labels::MOMENT,
            labels::REPLAY,
            "Good to know",
        ],
    ),
    (Section::Overlay, Topic::Audio, &["Audio mixer", "Add channel", "Show playing apps"]),
    (
        Section::General,
        Topic::Wine,
        &[
            "Wine and Proton",
            "Offer Valve's Proton builds",
            "Download GE-Proton into Steam",
            "Remember the programs run in a prefix",
            "Other Wine and Proton builds",
        ],
    ),
    (Section::Appearance, Topic::Theme, &["Profiles", "Colour", "Theme", "Panels", "Accent colour", "High contrast"]),
    (
        Section::Appearance,
        Topic::Layout,
        &[
            "Layout",
            "Quick toolbar controls",
            "Top bar tabs",
            "Window buttons",
            "Open the Collection in",
            "Open with the last game selected",
            "Switch with the window's width",
            "List row height",
            "Panel widths",
            "Game sections",
            "Store media",
            "Autoplay trailers",
            "Video cache",
        ],
    ),
    (
        Section::Appearance,
        Topic::Art,
        &["Behind the Collection", "Use the game artwork as page background", "Picture", "Animated backgrounds"],
    ),
    (
        Section::Appearance,
        Topic::Covers,
        &[
            "Covers",
            "Cover aspect",
            "Cover fit",
            "Animated covers",
            "Show uninstalled games in grey",
            "Corners",
            "Under the cover",
            "Favourite badge",
            "Store icon",
            "Show every store a game is in",
            "Hide while grouped by store",
            "Under the pointer",
            "Categories on covers",
            "Show categories on covers",
        ],
    ),
    (Section::Appearance, Topic::Reading, &["Text and motion", "Zoom", "Follow the system", "Font", "Density", "Animations"]),
    (
        Section::Achievements,
        Topic::Stores,
        &[
            "Turn on achievements",
            "Steam",
            "Read from this PC's Steam",
            "Steam Web API key (optional)",
            "Check Steam games while they run",
            "GOG",
            "Unlock GOG achievements while you play",
            "Epic Games",
            "Check Epic games while they run",
        ],
    ),
    (
        Section::Achievements,
        Topic::Emulators,
        &["RetroAchievements", "Sign the emulators in too", "Hardcore mode in the emulators", "Web API key"],
    ),
    (
        Section::Achievements,
        Topic::Files,
        &["Game files", "Read achievements from game files", "Local achievements", "Emulator trophies", "Read trophies from emulators"],
    ),
    (
        Section::Achievements,
        Topic::Moments,
        &["Achievement moments", "Automatic capture", "Screenshot method on niri", "Rare achievements only"],
    ),
    (
        Section::Achievements,
        Topic::Alerts,
        &[
            "How they show",
            "Show new achievements over the game",
            "Show the description",
            "Show how rare it is",
            "Show points or XP",
            "Show the achievement set",
            "Show the RetroAchievements type",
            "Show hardcore unlocks",
            "Notify new achievements",
            "Try the notification",
            "Show achievements in the Timeline",
            "Hide secret achievements",
            "Update every game now",
        ],
    ),
    (
        Section::Library,
        Topic::Options,
        &[
            #[cfg(target_os = "linux")]
            "Systems",
            #[cfg(target_os = "linux")]
            "Combine PC and Linux games",
            "Recent games",
            "Recent games to show",
            "Clear recent games",
            "Ratings",
            "Your rating",
            "Custom fields",
            "Your own fields",
            "Removed games",
            "Games removed from the Collection",
        ],
    ),
    (Section::Library, Topic::Favourites, &["Favourites", "Clear favourites"]),
    (Section::Library, Topic::Hidden, &["Hidden games", "Show hidden games", "Ask for a PIN to show hidden games", "Unhide all"]),
];

const INDEX: &[(Section, &[&str])] = &[
    (
        Section::ConsoleMode,
        &[
            "The theme in use",
            "Cover fit",
            "Whole cover",
            "Startup",
            "Open the app",
            "Open console mode in fullscreen",
            "When a controller connects",
            "Button to enter console mode",
            "Screen saver",
            "Games in the slideshow",
            "Time per picture",
        ],
    ),
    (
        Section::Downloads,
        &[
            "Download settings",
            "Download workers",
            "Store tools",
            "Legendary binary",
            "gogdl binary",
            "nile binary",
            "Updates",
            "Download games without HTTPS",
            "Check for game updates at startup",
            "Automatically update games",
        ],
    ),
    (
        Section::Launchers,
        if cfg!(windows) {
            &["Heroic", "GOG Galaxy", "Playnite ZIP backup", "Playnite"]
        } else {
            &["Heroic", "Playnite ZIP backup", "Lutris", "Bottles", "Faugus"]
        },
    ),
    (
        Section::Integrations,
        &[
            "Keep my games in Sunshine or Apollo",
            "Address of the web page",
            "Games to stream",
            "Quitting in Moonlight closes the game",
            "Add Heronite console mode",
        ],
    ),
    (
        Section::Metadata,
        &[
            "Game details",
            "IGDB",
            "Client ID",
            "Client secret",
            "Steam",
            "Store",
            "Lutris",
            "Pictures",
            "SteamGridDB",
            "SteamGridDB API key",
            "From the web",
            "Extras",
            "HowLongToBeat",
            "Steam tags",
            "Steam tags per game",
            "ProtonDB",
            "Get more sources",
            "Cover shapes",
            "Download a shape as soon as a view starts using it",
            "When details arrive",
            "Fill missing metadata in the background",
            "Use metadata titles for emulated games",
            "Copy covers to disk",
            "Allow adult covers",
            "Show age ratings",
            "Rating board shown first",
            "Order for one field (advanced)",
        ],
    ),
    (
        Section::Controls,
        &[
            #[cfg(target_os = "linux")]
            "Controller profiles",
            #[cfg(target_os = "linux")]
            "Install InputPlumber",
            #[cfg(target_os = "linux")]
            "Emulate as",
            #[cfg(target_os = "linux")]
            "Test buttons",
            "Buttons drawn as",
            "Confirm button",
            "Use the controller on the desktop",
            "Move the pointer",
            "Open the overlay",
            "Take a screenshot",
            "Save the replay",
            "Mark a moment",
            "Volume up / down",
            "Enter console mode",
            "Overlay open",
            "Open the game page",
            "Search and filters",
            "Jump by letter",
        ],
    ),
    (
        Section::Screenshots,
        &[
            "Screenshots folder",
            "Space used",
            "In-game capture",
            "Capture screenshots while a game is running",
            "Screenshot shortcut",
            "With the controller",
            labels::BUTTON_HELD,
            "Lossless compression",
            "Compress screenshots without quality loss",
            "Preview cache",
            "Preview cache limit (MB)",
            "Clear preview cache",
        ],
    ),
    (
        Section::QuickLauncher,
        &[
            "How it works",
            "Opening it",
            "Keyboard shortcut",
            "Disable the shortcut while a game is running",
            "Open from a key of the desktop",
            "Try it",
        ],
    ),
    (Section::Extensions, &["Configuration", "Permissions & Access", "UI & Activity"]),
    (
        Section::Replay,
        &[
            "Keep a replay of the game",
            "Length saved",
            "Saving it",
            "Guide + X: save the replay",
            "Keyboard shortcut",
            "Picture and sound",
            "Quality",
            "Frame rate",
            "Resolution",
            "Format",
            "Monitor",
            "Video encoder",
            "Encoder",
            "Buffer",
            "Room for the panel",
            "Sound",
            "Microphone too",
            "Audio tracks",
            "Add track",
            "Add source",
            "Saved in",
            "Status",
        ],
    ),
    (
        Section::MangoHud,
        &[
            "Install MangoHud",
            "Try it",
            "Preview",
            "Presets",
            "What it shows",
            "Frames per second",
            "Frame time graph",
            "Average and 1% low",
            "Graphics card",
            "Processor",
            "Video memory",
            "Memory and disk",
            "Game and system",
            "Position",
            "Move it right",
            "Move it down",
            "Direction",
            "Columns",
            "Stretch across the screen",
            "Compact",
            "Text size",
            "Background opacity",
            "Rounded corners",
            "Text outline",
            "Temperatures in Fahrenheit",
            "Colours",
            "VSync in Vulkan games",
            "VSync in OpenGL games",
            "Texture filtering",
            "Anisotropic filtering",
            "Show or hide the HUD",
            "Move the HUD",
            "Start or stop a log",
            "Read the settings again",
            "Log folder",
            "Log length",
            "Back to MangoHud's own settings",
        ],
    ),
    (Section::Storage, &["Free up space"]),
    (
        Section::Saves,
        &[
            "Save backups (Ludusavi)",
            "Back up saves when a game closes",
            "Only notify when a backup fails",
            "Also back up while playing",
            "Use installed Ludusavi settings",
            "Ludusavi binary",
            "Save backup folder",
            "Backup format",
            "Zip compression",
            "Full backups kept per game",
            "Differential backups",
            "Restoring saves",
            "Backups kept",
        ],
    ),
    (
        Section::Backups,
        &[
            "Data folder backup",
            "Backup folder",
            "How often",
            "Backups kept",
            "What goes in a backup",
            "Collection",
            "App settings",
            "Your artwork",
            "Store sign-ins",
        ],
    ),
    (
        Section::Cloud,
        &[
            "Service",
            "Sync folder",
            "Advanced options",
            "Folder in the account",
            "Your own Google app",
            "What goes to the cloud",
            "Library between PCs",
            "This PC only sends play time and sessions",
            "Heronite backups",
            "Restore from the cloud",
            "What is in the cloud",
            "Game saves (Ludusavi)",
            "Screenshots",
            "Include replays (videos)",
            "Your PCs",
            "This PC's name",
        ],
    ),
    (
        Section::Advanced,
        &[
            "Logging",
            "Turn off logs",
            "Folders",
            "Data folder",
            "Logs folder",
            "Settings folder",
            "Cache",
            "Clear cache",
            "Image cache limit",
            "Copy all settings",
        ],
    ),
    (
        Section::About,
        &[
            "Updates",
            "Check for updates automatically",
            "Install updates automatically",
            "Help and feedback",
            "Report a problem",
            "Suggest an idea",
            "Ask a question",
            "Like Heronite?",
            "Version",
            "Legendary",
            "Wine / Proton found",
            "Data folder",
            "Settings folder",
            "Cache folder",
            "System",
            "OS",
            "Kernel",
            "CPU",
            "Memory",
            "Session",
            "Copy system information",
        ],
    ),
    (
        Section::Hooks,
        &[
            "When Heronite opens",
            "When Heronite closes",
            "When Heronite comes to the front",
            "When Heronite leaves the front",
            "When any game starts",
            "When any game ends",
            "Scripts folder",
        ],
    ),
    (Section::Logs, &["This app", "Runners", "Games"]),
];

const DEFAULTS_INDEX: &[(Tab, &[&str])] = &[
    (
        Tab::Start,
        &[
            "Game language",
            "Starting",
            "Environment variables",
            "Before the game starts",
            "After the game exits",
            "Scripts",
            "Wrapper command",
            "Presets",
            "Advanced",
            "Detailed logs",
        ],
    ),
    (
        Tab::Compatibility,
        &[
            "Wine / Proton",
            "Version",
            "Prefix",
            "Folders visible to Proton",
            "Read controllers through SDL",
            "Sync",
            "Experimental",
            "WoW64",
        ],
    ),
    (
        Tab::Graphics,
        &[
            "Graphics card",
            "Draws the game",
            "Card maker the game sees",
            "Video memory the game sees",
            "Screen",
            "VSync",
            "Wayland driver",
            "HDR",
            "Upscalers",
            "Newest DLSS",
            "Newest XeSS",
            "DXVK-NVAPI",
            "Wine FSR",
            "gamescope",
        ],
    ),
    (
        Tab::Performance,
        &[
            "Frame rate",
            "FPS limit",
            "Maximum FPS",
            "Frame generation",
            "MAKO FG",
            "Lossless Scaling (lsfg-vk)",
            "MAKO overlay",
            "Smooth Motion",
            "Latency",
            "Reflex in Vulkan games",
            "On screen",
            "FPS counter",
            "MangoHud",
            "System",
            "GameMode",
            "Keep the computer awake",
            "Bigger shader cache",
        ],
    ),
    (
        Tab::Sandbox,
        &[
            "Sandbox",
            "Run in a sandbox",
            "Advanced sandbox settings",
            "Use system home directory",
            "Internet and local network",
            "Write to the game's folder",
            "Every device",
            "Additional paths",
        ],
    ),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Setting {
    pub label: &'static str,
    pub tab: Option<Tab>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    Section(Section),
    /// A category of Game defaults (its lines in the list).
    Defaults(Tab),
    Setting(Section, Setting),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Hit {
    pub section: Section,
    pub settings: Vec<Setting>,
    pub section_first: bool,
}

impl Hit {
    /// What Enter opens: the section, or its best setting.
    pub fn pick(&self) -> Pick {
        match self.settings.first() {
            Some(&s) if !self.section_first => Pick::Setting(self.section, s),
            _ => Pick::Section(self.section),
        }
    }
}

/// Every indexed setting of `section`.
fn settings_of(section: Section) -> Vec<Setting> {
    if section == Section::GameDefaults {
        return DEFAULTS_INDEX
            .iter()
            .filter(|(tab, _)| default_sections().contains(tab))
            .flat_map(|(tab, labels)| labels.iter().map(|&label| Setting { label, tab: Some(*tab) }))
            .collect();
    }
    let mut settings: Vec<Setting> = INDEX
        .iter()
        .copied()
        .chain(TOPICS.iter().filter(|(_, t, _)| t.available()).map(|&(s, _, labels)| (s, labels)))
        .filter(|(s, _)| *s == section)
        .flat_map(|(_, labels)| labels.iter().copied())
        .filter(|label| *label != labels::REPLAY && *label != "Save the replay" || Section::Replay.available())
        .filter(|label| *label != "Controller button" || super::overlay::pad_choosable())
        .filter(|label| *label != "Screenshot method on niri" || heronite_platform::features::niri_session())
        .filter(|label| *label != "Close Heronite when a game starts" || crate::system::settings::can_close_on_launch())
        .map(|label| Setting { label, tab: None })
        .collect();
    if section == Section::Metadata {
        // The sources and their options come from the registry, so a new
        // source is found without a line here.
        let sources = builtin_descriptors().iter().filter(|d| !d.hidden);
        for label in sources.flat_map(|d| std::iter::once(d.name.as_str()).chain(d.options.iter().map(|o| o.label.as_str()))) {
            if !settings.iter().any(|s| s.label == label) {
                settings.push(Setting { label, tab: None });
            }
        }
    }
    settings
}

/// How well `section` itself matches.
fn section_score(tokens: &[&str], s: Section) -> Option<i32> {
    let group = Section::GROUPS.iter().find(|(_, list)| list.contains(&s.home())).map_or("", |(g, _)| tr(g));
    let title = fuzzy::fold(s.label());
    let group = fuzzy::fold(group);
    let keywords = fuzzy::fold(&format!("{} {} {}", s.full_name(), s.keywords(), s.blurb()));
    fuzzy::score_entry(tokens, &fuzzy::Haystack { title: &title, alt: &group, keywords: &keywords })
}

/// A setting's label as its row shows it: translated, with the overlay's
/// controller button filled in.
pub fn shown(label: &str) -> String {
    labels::fill(tr(label))
}

/// How well a setting's label matches (the English one counts a bit less).
fn setting_score(tokens: &[&str], label: &str) -> Option<i32> {
    let title = fuzzy::fold(&shown(label));
    let english = fuzzy::fold(label);
    let alt = if english == title { "" } else { english.as_str() };
    fuzzy::score_entry(tokens, &fuzzy::Haystack { title: &title, alt, keywords: "" })
}

/// The sections and settings `query` finds, best first; nothing when it is
/// empty.
pub fn search(query: &str) -> Vec<Hit> {
    let folded = fuzzy::fold(query);
    let tokens = fuzzy::tokens(&folded);
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(i32, usize, Hit)> = Vec::new();
    for (ix, &section) in Section::ALL.iter().enumerate().filter(|(_, s)| s.available()) {
        let own = section_score(&tokens, section);
        let name = fuzzy::fold(section.label());
        let mut found: Vec<(i32, usize, Setting)> = settings_of(section)
            .into_iter()
            .enumerate()
            .filter(|(_, s)| fuzzy::fold(tr(s.label)) != name)
            .filter_map(|(at, s)| setting_score(&tokens, s.label).map(|score| (score, at, s)))
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        found.dedup_by(|a, b| a.2.label == b.2.label);
        let best_setting = found.first().map(|f| f.0);
        let Some(score) = own.max(best_setting) else { continue };
        let settings = found.into_iter().take(SHOWN).map(|(_, _, s)| s).collect();
        hits.push((score, ix, Hit { section, settings, section_first: own.is_some() && own >= best_setting }));
    }
    // A tie goes to the section the words name (the MangoHud section before Game defaults' MangoHud).
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.2.section_first.cmp(&a.2.section_first)).then(a.1.cmp(&b.1)));
    hits.into_iter().map(|(_, _, h)| h).collect()
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use super::{search, Pick, Section, Setting, Tab, SHOWN};
    use super::{DEFAULTS_INDEX, INDEX};

    #[cfg(target_os = "linux")]
    fn sections(query: &str) -> Vec<Section> {
        search(query).into_iter().map(|h| h.section).collect()
    }

    #[cfg(target_os = "linux")]
    fn labels(query: &str, section: Section) -> Vec<&'static str> {
        search(query).into_iter().find(|h| h.section == section).map(|h| h.settings.iter().map(|s| s.label).collect()).unwrap_or_default()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_sections_by_label_keyword_and_group() {
        assert!(search("").is_empty());
        assert_eq!(sections("saves").first(), Some(&Section::Saves));
        assert_eq!(sections("Aparência").first(), Some(&Section::Appearance));
        assert!(sections("proton").contains(&Section::GameDefaults));
        assert_eq!(sections("while")[..3], [Section::Overlay, Section::Screenshots, Section::Replay]);
        assert_eq!(search("mangohud")[0].pick(), Pick::Section(Section::MangoHud), "the section, not Game defaults' switch");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_the_settings_inside_a_section() {
        assert_eq!(labels("inputplumber", Section::Controls), ["Install InputPlumber"]);
        assert_eq!(
            labels("close heronite", Section::General).contains(&"Close Heronite when a game starts"),
            crate::system::settings::can_close_on_launch()
        );
        let language = search("language");
        assert_eq!(language[0].section, Section::General);
        assert_eq!(
            language[0].settings[..2],
            [Setting { label: "Language and region", tab: None }, Setting { label: "Interface language", tab: None }]
        );
        assert_eq!(language[0].pick(), Pick::Setting(Section::General, Setting { label: "Language and region", tab: None }));
        assert_eq!(labels("language", Section::GameDefaults), ["Game language"]);
        let wayland = search("wayland");
        let defaults = wayland.iter().find(|h| h.section == Section::GameDefaults).unwrap();
        assert_eq!(defaults.settings[0], Setting { label: "Wayland driver", tab: Some(Tab::Graphics) });
        assert_eq!(search("downloads")[0].pick(), Pick::Section(Section::Downloads));
        assert_eq!(labels("mako", Section::GameDefaults)[0], "MAKO FG");
        assert!(sections("geração de quadros").contains(&Section::GameDefaults));
        assert!(search("a").iter().all(|h| h.settings.len() <= SHOWN));
    }

    #[test]
    fn finds_sandbox_defaults_only_on_supported_hosts() {
        use super::{search, Pick, Section, Setting, Tab};
        if !heronite_launch::sandbox::supported() {
            assert!(super::settings_of(Section::GameDefaults).iter().all(|s| s.tab != Some(Tab::Sandbox)));
            return;
        }
        for (query, label) in [("sandbox", "Sandbox"), ("system home", "Use system home directory")] {
            assert_eq!(search(query)[0].pick(), Pick::Setting(Section::GameDefaults, Setting { label, tab: Some(Tab::Sandbox) }));
        }
    }

    #[test]
    fn niri_screenshot_method_is_searchable_in_moments_only_on_niri() {
        use super::{settings_of, Section, Topic, TOPICS};
        let label = "Screenshot method on niri";
        assert!(TOPICS.iter().any(|(s, t, labels)| *s == Section::Achievements && *t == Topic::Moments && labels.contains(&label)));
        let found = settings_of(Section::Achievements).iter().any(|s| s.label == label);
        assert_eq!(found, heronite_platform::features::niri_session());
    }

    #[test]
    fn every_indexed_label_is_still_drawn() {
        fn sources(dir: &std::path::Path, out: &mut String) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    sources(&p, out);
                } else if p.extension().is_some_and(|e| e == "rs") && !p.ends_with("pages/settings/search.rs") {
                    out.push_str(&std::fs::read_to_string(&p).unwrap());
                }
            }
        }
        let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut all = String::new();
        sources(&app.join("src"), &mut all);
        for c in std::fs::read_dir(app.join("../crates")).unwrap().flatten() {
            if c.path().join("src").is_dir() {
                sources(&c.path().join("src"), &mut all);
            }
        }
        let labels = INDEX
            .iter()
            .flat_map(|(_, l)| l.iter())
            .chain(super::TOPICS.iter().flat_map(|(_, _, l)| l.iter()))
            .chain(DEFAULTS_INDEX.iter().flat_map(|(_, l)| l.iter()));
        // The pieces between quotes, read once: a search of every source per label took seconds.
        let quoted: std::collections::HashSet<&str> = all.split('"').collect();
        let drawn = |l: &str| match format!("{l:?}").trim_matches('"') {
            escaped if escaped.contains('"') => all.contains(&format!("{l:?}")),
            escaped => quoted.contains(escaped),
        };
        let missing: Vec<&str> = labels.filter(|l| !drawn(l)).copied().collect();
        assert!(missing.is_empty(), "labels no longer drawn: {missing:?}");
    }
}
