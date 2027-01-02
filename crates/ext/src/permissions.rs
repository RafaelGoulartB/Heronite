//! What an extension may do, as the user sees it and approves it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::manifest::{
    enum_text, FileAccess, FileGrantTarget, FilePick, LibraryReadScope, LibraryWriteScope, Manifest, PickKind, TlsPolicy, DEFAULT_MEMORY,
};
use crate::schema::FieldKind;
use crate::ExtError;

/// How much a permission deserves the user's attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RiskLevel {
    /// Ordinary: what stays inside Heronite or what the user picks each
    /// time (a file opened read-only, a place to save, its own settings,
    /// the interface it adds).
    Low,
    Medium,
    High,
}

/// What a permission is about, for grouping and an icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Area {
    Files,
    Internet,
    Library,
    Games,
    Accounts,
    Background,
    Interface,
    Computer,
}

impl Area {
    /// The area of an item `key`.
    pub fn of(key: &str) -> Self {
        let head = key.split(['.', ':']).next().unwrap_or(key);
        match head {
            "files" => Self::Files,
            "network" | "settings" => Self::Internet,
            "library" => Self::Library,
            "launch" | "downloads" => Self::Games,
            "auth" => Self::Accounts,
            "background" | "memory" => Self::Background,
            "system" => Self::Computer,
            _ => Self::Interface,
        }
    }
}

/// Whether an item is something it may do, or only something it adds to
/// the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Permission,
    Contribution,
}

/// One line of the installer and of the Permissions tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionItem {
    pub key: String,
    pub kind: ItemKind,
    pub level: RiskLevel,
    pub title: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// Asked only when the user uses the feature.
    #[serde(default)]
    pub optional: bool,
}

fn item(key: impl Into<String>, level: RiskLevel, title: impl Into<String>, detail: impl Into<String>) -> PermissionItem {
    PermissionItem {
        key: key.into(),
        kind: ItemKind::Permission,
        level,
        title: title.into(),
        detail: detail.into(),
        purpose: None,
        optional: false,
    }
}

fn contribution(key: &str, title: String) -> PermissionItem {
    PermissionItem {
        key: key.to_owned(),
        kind: ItemKind::Contribution,
        level: RiskLevel::Low,
        title,
        detail: String::new(),
        purpose: None,
        optional: false,
    }
}

fn widgets_text(widgets: &[crate::manifest::Widget]) -> String {
    use crate::manifest::WidgetTarget as T;
    let targets = || widgets.iter().flat_map(|w| w.targets.iter());
    let places: Vec<&str> = [
        (targets().any(|t| matches!(t, T::Focus | T::Drawer)), "on game pages"),
        (targets().any(|t| *t == T::Shell), "in the top bar"),
        (targets().any(|t| *t == T::Toolbar), "in the desktop toolbar"),
        (targets().any(|t| *t == T::Footer), "in the desktop footer"),
        (targets().any(|t| *t == T::Console), "in console mode"),
    ]
    .into_iter()
    .filter_map(|(on, place)| on.then_some(place))
    .collect();
    let mut text = format!("Shows {}", plural(widgets.len(), "widget", "widgets"));
    for (i, place) in places.iter().enumerate() {
        text.push_str(match i {
            0 => " ",
            _ if i + 1 == places.len() => " and ",
            _ => ", ",
        });
        text.push_str(place);
    }
    text
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// Every permission and contribution of `m`, the riskiest first (the
/// manifest's order within a level).
pub fn summary(m: &Manifest) -> Vec<PermissionItem> {
    use RiskLevel::*;
    let p = &m.permissions;
    let mut out = Vec::new();
    for h in &p.network.hosts {
        let what = if h.subdomains { format!("any address under {}", h.host) } else { h.host.clone() };
        let detail = if h.http { "the public internet, also over plain http" } else { "the public internet, https only" };
        out.push(item(format!("network.hosts.{}", h.text()), Medium, format!("Connects to {what}"), format!("{detail}; {}", rate_text(m))));
    }
    if p.network.cookies {
        out.push(item(
            "network.cookies",
            Low,
            "Keeps cookies for the hosts it connects to",
            "kept sealed by Heronite, never given to its script",
        ));
    }
    if let Some(local) = &p.network.local {
        let labels: Vec<String> =
            local.origins_from.iter().map(|k| m.settings.field(k).and_then(|f| f.label.clone()).unwrap_or_else(|| k.clone())).collect();
        let tls = match local.tls {
            TlsPolicy::System => "certificates checked by the system",
            TlsPolicy::PinFirstUse => "a self-signed certificate is shown to you and pinned on first use",
        };
        out.push(item(
            format!("network.local:{}", enum_text(&local.tls)),
            Medium,
            "Connects to addresses on this computer or your local network",
            format!("only the address you type in {}; {tls}", labels.join(", ")),
        ));
    }
    for pick in &p.files.pick {
        let parent = pick.grant == FileGrantTarget::Parent;
        let what = match (pick.kind, parent) {
            (PickKind::Folder, _) => "a folder you choose",
            (PickKind::File, false) => "a file you choose",
            (PickKind::File, true) => "the whole folder of a file you choose",
        };
        let title = match pick.access {
            FileAccess::Read => format!("Reads {what}"),
            FileAccess::ReadWrite => format!("Reads, changes and moves things in {what}"),
            FileAccess::ReadTrash => format!("Reads {what} and sends items in it to the trash"),
        };
        // Read-only is what opening a file does: the user picks it each time.
        // A parent grant is a folder's, so it is ranked as one.
        let level = if pick.access == FileAccess::Read { Low } else { High };
        // Its own key: a pick that starts granting the parent is a new permission.
        let key = match parent {
            false => format!("files.pick.{}:{}", pick.id, pick.access.text()),
            true => format!("files.pick.{}:parent:{}", pick.id, pick.access.text()),
        };
        let detail = match parent {
            false => "only what you pick, revocable at any time",
            true => "everything beside the file you pick (never your home folder or a drive), revocable at any time",
        };
        let mut i = item(key, level, title, detail);
        i.purpose = Some(pick.purpose.clone());
        out.push(i);
    }
    if p.files.export {
        out.push(item("files.export", Low, "Saves files where you choose", "you pick each file's place"));
    }
    for scope in &p.library.read {
        let (level, what) = match scope {
            LibraryReadScope::Games => (Low, "your library's games (titles, platforms, statuses)"),
            LibraryReadScope::Playtime => (Low, "how long you played each game"),
            LibraryReadScope::Art => (Low, "your games' pictures"),
            LibraryReadScope::Activity => (Medium, "when you played (your activity history)"),
            LibraryReadScope::Notes => (Medium, "your notes on games"),
            LibraryReadScope::Paths => (Medium, "where your games are installed"),
            LibraryReadScope::Hidden => (Medium, "the games you hid"),
            LibraryReadScope::Emulators => (Low, "which emulators you have and the systems they play"),
        };
        let detail = match scope {
            LibraryReadScope::Emulators => "their names and systems, never where they are",
            _ => "from Heronite's library",
        };
        out.push(item(format!("library.read.{}", enum_text(scope)), level, format!("Reads {what}"), detail));
    }
    for scope in &p.library.write {
        let key = format!("library.write.{}", enum_text(scope));
        let what = match scope {
            LibraryWriteScope::Status => "games' statuses",
            LibraryWriteScope::Categories => "games' categories",
            // The library's own lists, not a game's: renaming or deleting asks
            // for something the user clicked, and each change can be undone.
            LibraryWriteScope::Structure => {
                out.push(item(
                    key,
                    Medium,
                    "Adds, renames and deletes categories, smart categories and statuses",
                    "renames and deletes only from something you click; each change can be undone",
                ));
                continue;
            }
            LibraryWriteScope::Metadata => "games' details (titles, descriptions, genres)",
            LibraryWriteScope::Favourite => "which games are favourites",
            LibraryWriteScope::Rating => "games' ratings",
            LibraryWriteScope::Notes => "your notes on games",
            // Library data like the others: what the stores and Heronite's
            // own sources say stays as it is and wins where they have any.
            LibraryWriteScope::Achievements => {
                out.push(item(
                    key,
                    Medium,
                    "Adds achievements to games that have none of their own",
                    "shown only where Heronite finds none, never sent to a store; each import can be undone or removed",
                ));
                continue;
            }
            // Low: only the achievements it imported itself, and the notice is
            // Heronite's own, by the user's preferences and at a capped pace.
            LibraryWriteScope::Unlocks => {
                out.push(item(
                    key,
                    Low,
                    "Unlocks achievements while you play, with Heronite's notice",
                    "only achievements it imported; an unlock is never taken back",
                ));
                continue;
            }
            // It changes the user's statistics, as a batch changes their
            // statuses: never Heronite's own sessions, and undone in one go.
            LibraryWriteScope::Playtime => {
                out.push(item(
                    key,
                    Medium,
                    "Adds past play sessions and time played to games",
                    "shown in your statistics; never changes the sessions Heronite recorded; each import can be undone",
                ));
                continue;
            }
            // Pictures as the user's own choice would be, but never over one:
            // read only from a folder the user picked (a permission of its own).
            LibraryWriteScope::Art => {
                out.push(item(
                    key,
                    Medium,
                    "Gives games covers, backgrounds and logos",
                    "only from folders you picked; never in place of a picture you chose; each import can be undone",
                ));
                continue;
            }
            // Sensitive: showing a game the user hid is a matter of privacy.
            LibraryWriteScope::Hidden => {
                out.push(item(
                    key,
                    High,
                    "Hides games and shows hidden ones again",
                    "never while your hidden games are locked behind a PIN; each change can be undone",
                ));
                continue;
            }
        };
        out.push(item(key, Medium, format!("Changes {what}"), "never what runs a game; each change can be undone"));
    }
    for scope in &p.library.create {
        out.push(item(
            format!("library.create.{}", enum_text(scope)),
            High,
            "Adds games to your library",
            "only programs inside folders you picked, each confirmed by you",
        ));
    }
    // Nothing leaves the library without the user's yes in Heronite's own
    // dialog, so it is not sensitive.
    if p.library.remove {
        out.push(item(
            "library.remove",
            Medium,
            "Opens Remove from Collection for a game",
            "you confirm each one in Heronite; only from something you click",
        ));
    }
    if p.library.store {
        let name = m.library.as_ref().map_or("a store", |l| l.name.as_str());
        out.push(item("library.store", High, format!("Adds the games of {name} to your library"), "as a store of their own"));
        if m.library.as_ref().is_some_and(|l| l.install.contains(&crate::manifest::InstallMethod::PcDownload)) {
            out.push(item(
                "library.store:pc-download",
                High,
                format!("Offers PC games and installers from {name}"),
                "when you choose Install, the extension supplies the download and may suggest a program to run",
            ));
        }
    }
    for (on, key, level, title, detail) in [
        (p.launch.observe, "launch.observe", Low, "Knows when you start and stop games", ""),
        (
            p.launch.hook,
            "launch.hook",
            Medium,
            "Adjusts how a game starts",
            "it may add options to the game's environment, never the system's own; it never holds the launch for more than a few seconds",
        ),
        (
            p.launch.veto,
            "launch.veto",
            Medium,
            "May stop a game from starting",
            "it tells you why; a slow or failing extension never blocks a launch",
        ),
        (
            p.launch.control,
            "launch.control",
            Medium,
            "Starts and stops games, and opens Install and Uninstall for them",
            "only from something you click; you confirm each install and uninstall in Heronite",
        ),
    ] {
        if on {
            out.push(item(key, level, title, detail));
        }
    }
    for (on, key, title) in [
        (p.downloads.observe, "downloads.observe", "Sees what Heronite is downloading and installing, and how far it is"),
        (p.downloads.control, "downloads.control", "Pauses and resumes downloads"),
    ] {
        if on {
            out.push(item(key, Low, title, ""));
        }
    }
    // One item per extension, so an update that names one more waits for
    // the user; they read the same, so the installer shows one line. Low:
    // what it reads is what the other extension chose to share, and what it
    // runs is a command the other one offers.
    for (list, ids, what) in [
        ("extensions.read", &p.extensions.read, "Reads what these extensions publish for other extensions"),
        ("extensions.run", &p.extensions.run, "Runs commands of these extensions"),
    ] {
        let title = format!("{what}: {}", ids.join(", "));
        for id in ids {
            out.push(item(format!("{list}.{id}"), Low, title.clone(), ""));
        }
    }
    for w in &p.auth.web_login {
        out.push(item(
            format!("auth.web_login.{}", w.id),
            High,
            format!("Signs you in to {}", w.session_for),
            "in a window of Heronite; the session's cookies stay with Heronite and go only to that site",
        ));
    }
    if p.auth.secrets {
        out.push(item("auth.secrets", Low, "Keeps passwords or keys in your system's keyring", "never in a file or a log"));
    }
    if p.auth.oauth {
        out.push(item(
            "auth.oauth",
            Medium,
            "Connects to an account you sign in to",
            "you sign in in your own browser; Heronite never sees your password",
        ));
    }
    if p.images.render {
        out.push(item("images.render", Low, "Makes pictures from your games' art", "with Heronite's own image tools"));
    }
    if p.images.palette {
        out.push(item("images.palette", Low, "Reads colours from your games' art", "with Heronite's own image tools"));
    }
    if p.system.hardware {
        out.push(item(
            "system.hardware",
            Medium,
            "Reads what this computer is",
            "its processor, memory, graphics cards and operating system; not your files, your accounts or anything that names you",
        ));
    }
    if let Some(b) = &p.background {
        if let Some(every) = b.every {
            out.push(item("background", Low, format!("Runs in the background every {}", duration_text(every)), "paused while you play"));
        }
        if b.while_playing {
            out.push(item("background.while_playing", Medium, "Also runs while you play", "may use the computer during games"));
        }
        if let Some(playing) = b.playing {
            out.push(item(
                "background.playing",
                Medium,
                format!("Runs every {} while you play", short_duration_text(playing)),
                "may use the computer during games",
            ));
        }
    }
    if p.ui.layout {
        out.push(item("ui.layout", Low, "Changes how the library is laid out", "grid and view options"));
    }
    if p.ui.desktop {
        out.push(item(
            "ui.desktop",
            Low,
            "Reads the library view and can change filters, set search or open desktop pages and dialogs on a click",
            "desktop view and actions",
        ));
    }
    if p.ui.notifications {
        out.push(item(
            "ui.notifications",
            Low,
            "Shows system notifications",
            "under its own name, while Heronite's window is not in front; at most one every 30 seconds",
        ));
    }
    // One item per part, so an update that hides one more waits for the
    // user; they read the same, so the installer shows one line. Low: it
    // only changes how Heronite looks, and each part can be shown again.
    let hidden: Vec<_> = m.contributes.hide.iter().filter_map(|h| h.part()).collect();
    if !hidden.is_empty() {
        let title = format!("Hides parts of Heronite: {}", heronite_package::ui_parts::describe(&hidden));
        for part in &hidden {
            out.push(item(
                format!("ui.hide.{}", part.id()),
                Low,
                title.clone(),
                "you can show each again in Settings → Extensions → UI & Activity",
            ));
        }
    }
    // As the parts it hides: one item per page, so an update that replaces
    // one more waits for the user, and one line in the installer. Low: it
    // changes what a page shows, the extension gains no data from it, and
    // each page can be given back.
    let replaced: Vec<_> = m.contributes.nav_pages.iter().filter_map(|p| p.replaced()).collect();
    if !replaced.is_empty() {
        let title = format!("Replaces pages of Heronite: {}", heronite_package::ui_parts::describe_routes(&replaced));
        for route in &replaced {
            out.push(item(
                format!("ui.replace.{}", route.id()),
                Low,
                title.clone(),
                "you can have each of Heronite's own pages back in Settings → Extensions → UI & Activity",
            ));
        }
    }
    for command in &m.contributes.commands {
        if let Some((id, label)) = command.replaced().and_then(|action| action.workflow()) {
            out.push(item(
                format!("ui.action.{id}"),
                Low,
                format!("Replaces the {label} action"),
                "you can restore this action in Settings → Extensions → UI & Activity",
            ));
        }
    }
    // Approval is specific to both the information panel and the view.
    for widget in &m.contributes.widgets {
        let Some(panel) = widget.replaced() else { continue };
        for target in &widget.targets {
            let place = if *target == crate::manifest::WidgetTarget::Focus { "Focus" } else { "the game drawer" };
            out.push(item(
                format!("ui.panel.{}.{}", target.text(), panel.id()),
                Low,
                format!("Replaces {} in {place}", panel.label()),
                "you can restore the original panel in Settings → Extensions → UI & Activity",
            ));
        }
    }
    if m.memory > DEFAULT_MEMORY {
        out.push(item("memory", Low, format!("Uses up to {} MB of memory", m.memory / (1024 * 1024)), "more than the usual 32 MB"));
    }
    for f in m.settings.all_fields() {
        if let FieldKind::Url { grants_host: true } = f.kind {
            let label = f.label.clone().unwrap_or_else(|| f.key.clone());
            out.push(item(
                format!("settings.url.{}", f.key),
                Low,
                format!("May connect to the address you type in \"{label}\""),
                "after you confirm its host",
            ));
        }
    }
    let c = &m.contributes;
    let menu_items = c.sidebar.len() + c.library_add_menu.len() + c.header_actions.len() + c.game_menu.len();
    if menu_items > 0 {
        out.push(contribution("contributes.menus", format!("Adds {} to menus", plural(menu_items, "item", "items"))));
    }
    if !c.commands.is_empty() {
        out.push(contribution(
            "contributes.commands",
            format!("Adds {} to the command palette", plural(c.commands.len(), "command", "commands")),
        ));
    }
    if !c.nav_pages.is_empty() {
        out.push(contribution("contributes.nav_pages", format!("Adds {} to the navigation", plural(c.nav_pages.len(), "page", "pages"))));
    }
    // No permission: a tab is one more way to reach a page that is there.
    if !c.nav_tabs.is_empty() {
        out.push(contribution("contributes.nav_tabs", format!("Adds {} to the header", plural(c.nav_tabs.len(), "tab", "tabs"))));
    }
    // No permission: a shortcut runs a command the palette offers already.
    if !c.keybindings.is_empty() {
        out.push(contribution(
            "contributes.keybindings",
            format!("Adds {}", plural(c.keybindings.len(), "keyboard shortcut", "keyboard shortcuts")),
        ));
    }
    // No permission: a search is given only what the user types after its
    // keyword, and its host calls need their own permissions.
    if !c.search.is_empty() {
        out.push(contribution(
            "contributes.search",
            format!("Adds {} to the command palette", plural(c.search.len(), "search", "searches")),
        ));
    }
    // No permission: each reads only what the extension publishes already,
    // and the extension is not told when the user picks one.
    if !c.collections.is_empty() {
        out.push(contribution(
            "contributes.collections",
            format!("Adds {} to the library's filters", plural(c.collections.len(), "collection", "collections")),
        ));
    }
    if !c.filters.is_empty() {
        out.push(contribution(
            "contributes.filters",
            format!("Adds {} to the library's filters", plural(c.filters.len(), "filter", "filters")),
        ));
    }
    if !c.sorts.is_empty() {
        out.push(contribution(
            "contributes.sorts",
            format!("Adds {} to the library's sort menu", plural(c.sorts.len(), "sort order", "sort orders")),
        ));
    }
    if !c.widgets.is_empty() {
        out.push(contribution("contributes.widgets", widgets_text(&c.widgets)));
    }
    if !c.console_shelves.is_empty() {
        out.push(contribution(
            "contributes.console_shelves",
            format!("Adds {} to console mode", plural(c.console_shelves.len(), "shelf", "shelves")),
        ));
    }
    if !c.card_badges.is_empty() {
        out.push(contribution("contributes.card_badges", format!("Adds {} to game cards", plural(c.card_badges.len(), "badge", "badges"))));
    }
    if !c.game_fields.is_empty() {
        out.push(contribution("contributes.game_fields", format!("Adds {} to game pages", plural(c.game_fields.len(), "row", "rows"))));
    }
    if c.uri {
        out.push(contribution("contributes.uri", "Opens heronite://ext links".to_owned()));
    }
    if !c.moments.is_empty() {
        let console = c.moments.iter().any(|m| m.on == crate::manifest::MomentKind::ConsoleEnter);
        let text = if console {
            "Shows a full-screen intro when Heronite starts or enters console mode"
        } else {
            "Shows a full-screen intro when Heronite starts"
        };
        out.push(contribution("contributes.moments", text.to_owned()));
    }
    for i in &mut out {
        i.optional = is_optional(&m.permissions.optional, &i.key);
    }
    out.sort_by_key(|i| std::cmp::Reverse(i.level));
    out
}

fn is_optional(optional: &[String], key: &str) -> bool {
    let base = key.split(':').next().unwrap_or(key);
    let list = crate::manifest::list_key_of(base);
    optional.iter().any(|o| o == base || Some(o.as_str()) == list)
}

fn rate_text(m: &Manifest) -> String {
    let r = m.permissions.network.rate;
    format!("at most {}", r.text())
}

fn duration_text(d: std::time::Duration) -> String {
    let s = d.as_secs();
    match s {
        s if s % 86_400 == 0 => plural((s / 86_400) as usize, "day", "days"),
        s if s % 3600 == 0 => plural((s / 3600) as usize, "hour", "hours"),
        s => plural((s / 60) as usize, "minute", "minutes"),
    }
}

/// A duration of seconds when it is not whole minutes (`30 seconds`, `90
/// seconds`), else as [`duration_text`] says it.
fn short_duration_text(d: std::time::Duration) -> String {
    match d.as_secs() {
        s if s % 60 != 0 => plural(s as usize, "second", "seconds"),
        _ => duration_text(d),
    }
}

/// How much `m` as a whole deserves attention: its most sensitive
/// permission, raised to `High` when it reads the user's personal library
/// data (activity, notes, install paths, hidden games) and can reach the
/// internet, since that data could then leave the computer.
pub fn risk_level(m: &Manifest) -> RiskLevel {
    let items = summary(m);
    let most = items.iter().filter(|i| i.kind == ItemKind::Permission).map(|i| i.level).max().unwrap_or(RiskLevel::Low);
    let personal =
        m.permissions.library.read.iter().any(|s| {
            matches!(s, LibraryReadScope::Activity | LibraryReadScope::Notes | LibraryReadScope::Paths | LibraryReadScope::Hidden)
        });
    let internet = !m.permissions.network.hosts.is_empty() || m.permissions.auth.oauth || !m.permissions.auth.web_login.is_empty();
    if personal && internet {
        RiskLevel::High
    } else {
        most
    }
}

/// Why [`risk_level`] is `High` when no single permission is: the sentence
/// the installer shows above the list.
pub fn combined_note(m: &Manifest) -> Option<&'static str> {
    let most = summary(m).iter().filter(|i| i.kind == ItemKind::Permission).map(|i| i.level).max().unwrap_or(RiskLevel::Low);
    (most < RiskLevel::High && risk_level(m) == RiskLevel::High)
        .then_some("It reads personal data from your library and can reach the internet, so that data could leave this computer.")
}

/// [`summary`] items that read the same (a title, a level and a detail),
/// merged into one: two files picked for two reasons are one line with two
/// reasons. Their keys stay apart in `keys`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedItem {
    pub item: PermissionItem,
    pub keys: Vec<String>,
    pub purposes: Vec<String>,
    pub area: Area,
}

/// `items` with the ones that read the same merged, in their order.
pub fn merged(items: &[PermissionItem]) -> Vec<MergedItem> {
    let mut out: Vec<MergedItem> = Vec::new();
    for i in items {
        let same = out
            .iter_mut()
            .find(|m| m.item.title == i.title && m.item.level == i.level && m.item.detail == i.detail && m.item.kind == i.kind);
        match same {
            Some(m) => {
                m.keys.push(i.key.clone());
                m.item.optional &= i.optional;
                if let Some(p) = &i.purpose {
                    if !m.purposes.contains(p) {
                        m.purposes.push(p.clone());
                    }
                }
            }
            None => out.push(MergedItem {
                item: i.clone(),
                keys: vec![i.key.clone()],
                purposes: i.purpose.iter().cloned().collect(),
                area: Area::of(&i.key),
            }),
        }
    }
    out
}

/// The digest a list writes as an entry's `permissionsDigest`.
pub fn permissions_digest(m: &Manifest) -> String {
    heronite_package::revocation::sha256_canonical_json(&m.permissions_json)
}

/// The `heronite:<module>` names `m` may import: what every extension has
/// (its own settings, storage, published data, dialogs, log, its package's
/// assets, text helpers) and what its permissions open.
pub fn granted_modules(m: &Manifest) -> Vec<String> {
    let p = &m.permissions;
    let mut out: Vec<&str> = vec!["settings", "storage", "data", "ui", "log", "ids", "text", "app", "notify", "assets"];
    let net = &p.network;
    if !net.hosts.is_empty()
        || net.local.is_some()
        || m.settings.all_fields().any(|f| matches!(f.kind, FieldKind::Url { grants_host: true }))
    {
        out.push("http");
    }
    if !p.files.pick.is_empty() || p.files.export {
        out.push("files");
        out.push("fs");
    }
    if !p.library.read.is_empty() || !p.library.write.is_empty() || !p.library.create.is_empty() || p.library.remove {
        out.push("library");
        out.push("games");
        out.push("stats");
    }
    if p.library.store {
        out.push("store");
    }
    if p.library.read.contains(&LibraryReadScope::Emulators) {
        out.push("emulators");
    }
    if p.launch != Default::default() {
        out.push("launch");
    }
    if !p.auth.web_login.is_empty() || p.auth.oauth {
        out.push("auth");
    }
    if p.auth.secrets {
        out.push("secrets");
    }
    if p.images.render || p.images.palette {
        out.push("images");
    }
    if p.ui.layout {
        out.push("layout");
    }
    if p.system.hardware {
        out.push("system");
    }
    if p.downloads.observe || p.downloads.control {
        out.push("downloads");
    }
    if !p.extensions.run.is_empty() {
        out.push("ext");
    }
    out.into_iter().map(str::to_owned).collect()
}

fn escalations(old: &Manifest, new: &Manifest) -> Vec<PermissionItem> {
    use crate::manifest::WidgetTarget;
    use RiskLevel::*;
    let (o, n) = (&old.permissions, &new.permissions);
    let mut out = Vec::new();
    // A full-width widget can be present across desktop pages. Moving
    // into a new region waits for approval even if it had widgets before.
    for target in [WidgetTarget::Toolbar, WidgetTarget::Footer] {
        let uses = |m: &Manifest| m.contributes.widgets.iter().any(|w| w.targets.contains(&target));
        if uses(new) && !uses(old) {
            out.push(item(
                format!("ui.widgets.{}", target.text()),
                Low,
                format!("Adds widgets to the desktop {}", target.text()),
                "you can switch each off in Settings → Extensions → UI & Activity",
            ));
        }
    }
    if let (Some(a), Some(b)) = (&o.background, &n.background) {
        if let (Some(was), Some(now)) = (a.every, b.every) {
            if now < was {
                let title = format!("Runs in the background more often: every {} (was every {})", duration_text(now), duration_text(was));
                out.push(item(format!("background.every:{}", now.as_secs()), Medium, title, "paused while you play"));
            }
        }
        if let (Some(was), Some(now)) = (a.playing, b.playing) {
            if now < was {
                let title =
                    format!("Runs more often while you play: every {} (was every {})", short_duration_text(now), short_duration_text(was));
                out.push(item(format!("background.playing:{}", now.as_secs()), Medium, title, "may use the computer during games"));
            }
        }
    }
    if !n.network.hosts.is_empty() && n.network.rate.interval() < o.network.rate.interval() {
        let title = format!("Sends requests faster: at most {} (was {})", n.network.rate.text(), o.network.rate.text());
        out.push(item(format!("network.rate:{}", n.network.rate.text()), Medium, title, "to the hosts it may connect to"));
    }
    if let (Some(a), Some(b)) = (&o.network.local, &n.network.local) {
        for key in b.origins_from.iter().filter(|k| !a.origins_from.contains(k)) {
            let label = new.settings.field(key).and_then(|f| f.label.clone()).unwrap_or_else(|| key.clone());
            out.push(item(
                format!("network.local.origin.{key}"),
                High,
                format!("Connects to one more local address: the one you type in {label}"),
                "on this computer or your local network",
            ));
        }
    }
    for w in &n.auth.web_login {
        if o.auth.web_login.iter().any(|x| x.id == w.id && x != w) {
            out.push(item(
                format!("auth.web_login.{}:changed", w.id),
                High,
                format!("Signs you in somewhere else: {}", w.session_for),
                "its sign-in page or where its cookies go changed",
            ));
        }
    }
    for p in &n.files.pick {
        if o.files.pick(&p.id).is_some_and(|q| q.kind != p.kind) {
            let what = if p.kind == PickKind::Folder { "a folder" } else { "a file" };
            out.push(item(
                format!("files.pick.{}:kind", p.id),
                High,
                format!("Now asks for {what} to choose in \"{}\"", p.id),
                p.purpose.clone(),
            ));
        }
    }
    if let (Some(a), Some(b)) = (&old.library, &new.library) {
        if n.library.store && (a.store != b.store || a.name != b.name) {
            out.push(item(
                format!("library.store:{}", b.store),
                High,
                format!("Adds the games of {} to your library", b.name),
                "as a store of their own",
            ));
        }
    }
    if new.memory > old.memory && new.memory > DEFAULT_MEMORY {
        out.push(item(
            format!("memory:{}", new.memory / (1024 * 1024)),
            Low,
            format!("Uses up to {} MB of memory", new.memory / (1024 * 1024)),
            "more than before",
        ));
    }
    // What was asked at run time is now asked at install: more than before.
    let now = summary(new);
    for key in o.optional.iter().filter(|k| !n.optional.contains(k)) {
        if let Some(i) = now.iter().find(|i| i.key.split(':').next() == Some(key.as_str())) {
            out.push(item(format!("optional.required:{key}"), i.level, format!("{} (no longer asked later)", i.title), i.detail.clone()));
        }
    }
    out
}

/// What an update changes in what an extension may do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PermissionDiff {
    /// In the new version only.
    pub added: Vec<PermissionItem>,
    /// In the old version only.
    pub removed: Vec<PermissionItem>,
    pub author_changed: bool,
}

impl PermissionDiff {
    /// `old` → `new` of the same extension: the items that are only in one
    /// of them, and what the same permission now allows more of (a
    /// background run more often, faster requests, a new local origin, a
    /// changed sign-in, a pick for another kind, a bigger memory, another
    /// store, a permission that is no longer optional): each of those is an
    /// added item of its own, so the update waits for the user.
    pub fn between(old: &Manifest, new: &Manifest) -> Self {
        let before = summary(old);
        let mut added: Vec<PermissionItem> = summary(new).into_iter().filter(|a| !before.iter().any(|b| b.key == a.key)).collect();
        let after = summary(new);
        for item in escalations(old, new) {
            if !added.iter().any(|a| a.key == item.key) {
                added.push(item);
            }
        }
        added.sort_by_key(|i| std::cmp::Reverse(i.level));
        Self {
            added,
            removed: before.iter().filter(|b| !after.iter().any(|a| a.key == b.key)).cloned().collect(),
            author_changed: old.author != new.author,
        }
    }

    /// What a later install of `new` adds to what was kept of a removed
    /// one (its author and hosts, `.kept/<id>.json`).
    pub fn from_kept(author: &str, hosts: &[String], new: &Manifest) -> Self {
        let added = summary(new)
            .into_iter()
            .filter(|i| i.key.strip_prefix("network.hosts.").is_some_and(|h| !hosts.iter().any(|k| k == h)))
            .collect();
        Self { added, removed: Vec::new(), author_changed: author != new.author }
    }

    /// Whether the update must wait for the user: a new permission (a
    /// host, a local origin, a folder, a scope...) or another author.
    pub fn needs_approval(&self) -> bool {
        self.author_changed || self.added.iter().any(|i| i.kind == ItemKind::Permission)
    }

    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && !self.author_changed
    }
}

/// The file a [`GrantStore`] is kept in, inside the extension's data folder.
pub const GRANTS_FILE: &str = "grants.json";

/// The id of a picked folder or file: what the script is given, never the
/// path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HandleId(pub String);

impl std::fmt::Display for HandleId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A folder or file the user picked for one of the manifest's picks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileGrant {
    pub pick: String,
    pub path: PathBuf,
    pub kind: PickKind,
    pub access: FileAccess,
    pub purpose: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setting: Option<String>,
    pub granted_at: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub movable_root: bool,
}

/// A local origin the user typed, and the certificate pinned for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginGrant {
    pub setting: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_sha256: Option<String>,
    pub granted_at: u64,
}

/// A public host the user approved for a `url` setting (`grants_host`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostGrant {
    pub setting: String,
    pub granted_at: u64,
}

/// What `grants.json` holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grants {
    #[serde(default)]
    pub handles: BTreeMap<HandleId, FileGrant>,
    #[serde(default)]
    pub local_origins: BTreeMap<String, OriginGrant>,
    #[serde(default)]
    pub optional: BTreeMap<String, u64>,
    #[serde(default)]
    pub hosts: BTreeMap<String, HostGrant>,
}

/// One revocable grant, for the Permissions tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantEntry {
    pub id: String,
    pub level: RiskLevel,
    pub title: String,
    pub detail: String,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// `text` as an origin (`scheme://host:port`), for `http`/`https` only.
pub fn origin_of(text: &str) -> Result<String, ExtError> {
    let url = url::Url::parse(text.trim())
        .map_err(|_| ExtError::Permission(format!("\"{}\" is not an address", crate::manifest::shown(text))))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
        return Err(ExtError::Permission(format!("\"{}\" is not an http(s) origin", crate::manifest::shown(text))));
    }
    Ok(url.origin().ascii_serialization())
}

/// The run-time grants of one extension, kept in `<data_dir>/grants.json`
/// (written atomically, readable only by the user).
pub struct GrantStore {
    file: PathBuf,
    grants: Mutex<Grants>,
    active_moves: Mutex<ActiveMoves>,
}

#[derive(Default)]
struct ActiveMoves {
    next_id: u64,
    moves: Vec<ActiveMove>,
}

struct ActiveMove {
    id: u64,
    src_handle: HandleId,
    src: PathBuf,
    dest: PathBuf,
    root: bool,
}

/// A folder move registered with [`GrantStore::claim_move`]; it ends when
/// this is dropped (also when the move panics).
pub struct MoveClaim<'a> {
    store: &'a GrantStore,
    id: u64,
}

impl Drop for MoveClaim<'_> {
    fn drop(&mut self) {
        self.store.active_moves.lock().moves.retain(|m| m.id != self.id);
    }
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    let (a, b) = (path_key(a), path_key(b));
    a.starts_with(&b) || b.starts_with(&a)
}

fn path_key(path: &Path) -> PathBuf {
    if cfg!(any(windows, target_os = "macos")) {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    } else {
        path.to_path_buf()
    }
}

impl GrantStore {
    /// The grants kept in `data_dir` (none yet when there is no file; a file
    /// that cannot be read grants nothing).
    pub fn open(data_dir: &Path) -> Self {
        let file = data_dir.join(GRANTS_FILE);
        let grants = match std::fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                log::warn!("extensions: {} cannot be read ({e}); no grants kept", file.display());
                Grants::default()
            }),
            Err(_) => Grants::default(),
        };
        Self { file, grants: Mutex::new(grants), active_moves: Mutex::new(ActiveMoves::default()) }
    }

    /// Registers a move of the canonical folder `src` (of `src_handle`; the
    /// handle's folder itself when `root`) to `dest`, held until the
    /// returned claim is dropped.
    pub fn claim_move(&self, src_handle: &HandleId, src: &Path, dest: &Path, root: bool) -> Result<MoveClaim<'_>, ExtError> {
        let mut active = self.active_moves.lock();
        for m in &active.moves {
            let refused = if root && m.root && (m.src_handle == *src_handle || path_key(&m.src) == path_key(src)) {
                "this folder is already being moved"
            } else if m.root && paths_overlap(src, &m.src) {
                "this folder is being moved"
            } else if m.root && paths_overlap(dest, &m.src) {
                "the destination folder is being moved"
            } else if paths_overlap(src, &m.src) || paths_overlap(src, &m.dest) {
                "another move into or out of this folder is under way"
            } else if paths_overlap(dest, &m.src) || paths_overlap(dest, &m.dest) {
                "another move into or out of the destination is under way"
            } else {
                continue;
            };
            return Err(ExtError::Permission(refused.into()));
        }
        active.next_id += 1;
        let id = active.next_id;
        active.moves.push(ActiveMove { id, src_handle: src_handle.clone(), src: src.to_path_buf(), dest: dest.to_path_buf(), root });
        Ok(MoveClaim { store: self, id })
    }

    /// Whether `handle`'s folder itself is being moved.
    pub fn root_move_in_progress(&self, handle: &HandleId) -> bool {
        self.active_moves.lock().moves.iter().any(|m| m.root && m.src_handle == *handle)
    }

    /// How many folder moves are under way.
    pub fn moves_in_progress(&self) -> usize {
        self.active_moves.lock().moves.len()
    }

    /// Revokes `handle` once its folder itself was moved away.
    pub fn revoke_moved_root(&self, handle: &HandleId) {
        let mut grants = self.grants.lock();
        if grants.handles.remove(handle).is_some() {
            if let Err(e) = save(&self.file, &grants) {
                log::warn!("extensions: the moved folder's handle {handle} could not be revoked on disk: {e}");
            }
        }
    }

    /// A copy of every grant.
    pub fn snapshot(&self) -> Grants {
        self.grants.lock().clone()
    }

    fn change<T>(&self, f: impl FnOnce(&mut Grants) -> T) -> Result<T, ExtError> {
        let mut grants = self.grants.lock();
        let mut next = grants.clone();
        let out = f(&mut next);
        if next != *grants {
            save(&self.file, &next)?;
            *grants = next;
        }
        Ok(out)
    }

    /// Grants the folder or file `path` the user picked for pick `pick_id`
    /// of `m` (with the pick's access, or less), for `setting` if any.
    pub fn grant_handle(
        &self,
        m: &Manifest,
        pick_id: &str,
        path: &Path,
        access: Option<FileAccess>,
        setting: Option<&str>,
    ) -> Result<HandleId, ExtError> {
        self.grant_pick(m, pick_id, path, access, setting).map(|g| g.handle)
    }

    /// [`Self::grant_handle`], with the chosen file's name inside the
    /// granted folder for a `grant = "parent"` pick.
    pub fn grant_pick(
        &self,
        m: &Manifest,
        pick_id: &str,
        chosen: &Path,
        access: Option<FileAccess>,
        setting: Option<&str>,
    ) -> Result<GrantedPick, ExtError> {
        let pick = m
            .permissions
            .files
            .pick(pick_id)
            .ok_or_else(|| ExtError::Permission(format!("the manifest declares no pick \"{}\"", crate::manifest::shown(pick_id))))?;
        let access = access.unwrap_or(pick.access);
        if !pick.access.covers(access) {
            return Err(ExtError::Permission(format!("pick \"{pick_id}\" allows {}, not {}", pick.access.text(), access.text())));
        }
        if !chosen.is_absolute() {
            return Err(ExtError::Permission(format!("{} is not an absolute path", chosen.display())));
        }
        let (path, rel) = match pick.grant {
            FileGrantTarget::Parent => {
                let (folder, name) = parent_grant_target(chosen)?;
                (folder, Some(name))
            }
            FileGrantTarget::Self_ => (chosen.to_path_buf(), None),
        };
        let handle = self.insert_handle(pick, &path, access, setting)?;
        Ok(GrantedPick { handle, rel })
    }

    fn insert_handle(&self, pick: &FilePick, path: &Path, access: FileAccess, setting: Option<&str>) -> Result<HandleId, ExtError> {
        let granted_at = now_secs();
        // Only a one-shot pick's parent folder may be moved as a whole: a
        // setting's folder stays where the setting says.
        let movable_root = pick.grant == FileGrantTarget::Parent && setting.is_none();
        self.change(|g| {
            // The same pick of the same path (and setting) is one handle.
            if let Some((id, existing)) =
                g.handles.iter_mut().find(|(_, h)| h.pick == pick.id && h.path == path && h.setting.as_deref() == setting)
            {
                existing.access = access;
                existing.movable_root = movable_root;
                return id.clone();
            }
            let seed = format!("{}\0{}\0{}\0{}", pick.id, path.display(), granted_at, g.handles.len());
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
            let id = HandleId(format!("h{}", &heronite_package::id::sha256_hex(format!("{seed}\0{nanos}").as_bytes())[..16]));
            g.handles.insert(
                id.clone(),
                FileGrant {
                    pick: pick.id.clone(),
                    path: path.to_path_buf(),
                    kind: pick.granted_kind(),
                    access,
                    purpose: pick.purpose.clone(),
                    setting: setting.map(str::to_owned),
                    granted_at,
                    movable_root,
                },
            );
            id
        })
    }

    pub fn handle(&self, id: &HandleId) -> Option<FileGrant> {
        self.grants.lock().handles.get(id).cloned()
    }

    /// Approves the local origin of `address` the user typed into `setting`.
    pub fn grant_local_origin(&self, address: &str, setting: &str) -> Result<String, ExtError> {
        let origin = origin_of(address)?;
        let granted_at = now_secs();
        self.change(|g| {
            g.local_origins.entry(origin.clone()).and_modify(|o| o.setting = setting.to_owned()).or_insert(OriginGrant {
                setting: setting.to_owned(),
                tls_sha256: None,
                granted_at,
            });
        })?;
        Ok(origin)
    }

    pub fn local_origin(&self, address: &str) -> Option<OriginGrant> {
        let origin = origin_of(address).ok()?;
        self.grants.lock().local_origins.get(&origin).cloned()
    }

    /// The user approved another certificate for an origin.
    pub fn approve_certificate(&self, address: &str, sha256: &str) -> Result<(), ExtError> {
        let origin = origin_of(address)?;
        let sha = check_fingerprint(sha256)?;
        self.change(|g| match g.local_origins.get_mut(&origin) {
            Some(o) => {
                o.tls_sha256 = Some(sha);
                Ok(())
            }
            None => Err(ExtError::Permission(format!("{origin} is not an approved local origin"))),
        })?
    }

    /// The user approved optional permission `key` of `m`.
    pub fn approve_optional(&self, m: &Manifest, key: &str) -> Result<(), ExtError> {
        if !m.permissions.covers_optional(key) {
            return Err(ExtError::Permission(format!("\"{}\" is not an optional permission of the manifest", crate::manifest::shown(key))));
        }
        let at = now_secs();
        self.change(|g| {
            g.optional.entry(key.to_owned()).or_insert(at);
        })
    }

    pub fn is_optional_approved(&self, key: &str) -> bool {
        self.grants.lock().optional.contains_key(key)
    }

    /// The user approved the public host of the address typed in `setting`
    /// (a `url` field with `grants_host`).
    pub fn grant_host(&self, address: &str, setting: &str) -> Result<String, ExtError> {
        let url = url::Url::parse(address.trim()).map_err(|_| ExtError::Permission("not an address".into()))?;
        let host = url.host_str().filter(|_| url.scheme() == "https").map(str::to_ascii_lowercase);
        let rule = host
            .as_deref()
            .map(heronite_package::net::HostRule::parse)
            .and_then(Result::ok)
            .ok_or_else(|| ExtError::Permission("only an https address on a named host can be granted".into()))?;
        let at = now_secs();
        self.change(|g| {
            g.hosts.insert(rule.host.clone(), HostGrant { setting: setting.to_owned(), granted_at: at });
        })?;
        Ok(rule.host)
    }

    /// Every grant, for the Permissions tab.
    pub fn entries(&self) -> Vec<GrantEntry> {
        let g = self.grants.lock();
        let mut out = Vec::new();
        for (id, h) in &g.handles {
            let what = match h.kind {
                PickKind::Folder => "Folder",
                PickKind::File => "File",
            };
            out.push(GrantEntry {
                id: format!("handle:{id}"),
                level: RiskLevel::High,
                title: format!("{what}: {}", h.path.display()),
                detail: format!("{} — {}", h.access.text(), h.purpose),
            });
        }
        for (origin, o) in &g.local_origins {
            out.push(GrantEntry {
                id: format!("origin:{origin}"),
                level: RiskLevel::High,
                title: format!("Local address: {origin}"),
                detail: match &o.tls_sha256 {
                    Some(sha) => format!("certificate pinned (SHA-256 {}…)", &sha[..16]),
                    None => "no certificate pinned".into(),
                },
            });
        }
        for key in g.optional.keys() {
            out.push(GrantEntry {
                id: format!("optional:{key}"),
                level: RiskLevel::Medium,
                title: format!("Approved: {key}"),
                detail: String::new(),
            });
        }
        for (host, h) in &g.hosts {
            out.push(GrantEntry {
                id: format!("host:{host}"),
                level: RiskLevel::Medium,
                title: format!("Connects to {host}"),
                detail: format!("typed in setting {}", h.setting),
            });
        }
        out
    }

    /// Revokes one grant ([`GrantEntry::id`]); `false` when there was none.
    pub fn revoke(&self, grant_id: &str) -> Result<bool, ExtError> {
        let Some((kind, key)) = grant_id.split_once(':') else { return Ok(false) };
        self.change(|g| match kind {
            "handle" => g.handles.remove(&HandleId(key.to_owned())).is_some(),
            "origin" => g.local_origins.remove(key).is_some(),
            "optional" => g.optional.remove(key).is_some(),
            "host" => g.hosts.remove(key).is_some(),
            _ => false,
        })
    }

    /// Revokes everything.
    pub fn revoke_all(&self) -> Result<(), ExtError> {
        self.change(|g| *g = Grants::default())
    }

    /// Drops the grants a new version of the manifest no longer allows
    /// (picks it no longer declares or allows less of, optional permissions
    /// it no longer has, local origins when it has no `local` any more).
    pub fn retain_allowed(&self, m: &Manifest) -> Result<(), ExtError> {
        self.change(|g| {
            g.handles
                .retain(|_, h| m.permissions.files.pick(&h.pick).is_some_and(|p| p.granted_kind() == h.kind && p.access.covers(h.access)));
            g.optional.retain(|k, _| m.permissions.covers_optional(k));
            if m.permissions.network.local.is_none() {
                g.local_origins.clear();
            }
            let url_settings: Vec<&str> = m
                .settings
                .all_fields()
                .filter(|f| matches!(f.kind, FieldKind::Url { grants_host: true }))
                .map(|f| f.key.as_str())
                .collect();
            g.hosts.retain(|_, h| url_settings.contains(&h.setting.as_str()));
        })
    }
}

/// What [`GrantStore::grant_pick`] granted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantedPick {
    pub handle: HandleId,
    pub rel: Option<String>,
}

/// The folder a `grant = "parent"` pick grants for the chosen `file`, and
/// the file's name in it.
pub fn parent_grant_target(file: &Path) -> Result<(PathBuf, String), ExtError> {
    let meta = std::fs::symlink_metadata(file).map_err(|e| ExtError::Io(format!("the chosen file cannot be used: {e}")))?;
    if meta.file_type().is_symlink() {
        return Err(ExtError::Permission("symbolic links cannot be used to grant their parent folder".into()));
    }
    if !meta.is_file() {
        return Err(ExtError::Permission("this pick grants the folder of a file: choose a file".into()));
    }
    let raw_parent = file.parent().ok_or_else(|| ExtError::Permission("the chosen file has no folder".into()))?;
    let folder = std::fs::canonicalize(raw_parent).map_err(|e| ExtError::Io(format!("the chosen file's folder cannot be used: {e}")))?;
    check_parent_folder(&folder)?;
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    match crate::fs_broker::parse_relative_components(name) {
        Ok(parts) if parts.len() == 1 => Ok((folder, name.to_owned())),
        _ => Err(ExtError::Permission(format!("\"{}\" cannot be used as a file name here", crate::manifest::shown(name)))),
    }
}

pub(crate) fn check_parent_folder(folder: &Path) -> Result<(), ExtError> {
    let home = dirs::home_dir().and_then(|h| std::fs::canonicalize(h).ok());
    check_parent_folder_in(folder, home.as_deref(), &user_library_dirs())?;
    check_not_mount_point(folder)
}

pub(crate) fn check_parent_folder_in(folder: &Path, home: Option<&Path>, library: &[PathBuf]) -> Result<(), ExtError> {
    if folder.parent().is_none() {
        return Err(ExtError::Permission(format!(
            "the file is at the top of a drive ({}): its whole folder cannot be granted; move it into a folder of its own",
            folder.display()
        )));
    }
    let key = path_key(folder);
    if let Some(home) = home.map(path_key) {
        if home == key {
            return Err(ExtError::Permission(
                "the file is directly in your home folder: its whole folder cannot be granted; move it into a folder of its own".into(),
            ));
        }
        if home.starts_with(&key) {
            return Err(ExtError::Permission(format!(
                "{} holds your home folder: its whole folder cannot be granted; move the file into a folder of its own",
                folder.display()
            )));
        }
    }
    for dir in library.iter().map(|d| path_key(d)) {
        if dir == key {
            return Err(ExtError::Permission(format!(
                "the file is directly in one of your standard folders ({}): its whole folder cannot be granted; move it into a folder of its own",
                folder.display()
            )));
        }
        if dir.starts_with(&key) {
            return Err(ExtError::Permission(format!(
                "{} holds one of your standard folders: its whole folder cannot be granted; move the file into a folder of its own",
                folder.display()
            )));
        }
    }
    Ok(())
}

/// The user's standard folders that a `grant = "parent"` pick never grants
/// whole: Downloads, Desktop, Documents, Pictures, Music, Videos, Public,
/// Templates and the configuration, data and cache folders, as they exist
/// here (canonical, and as named when that differs or fails).
pub(crate) fn user_library_dirs() -> Vec<PathBuf> {
    let named = [
        dirs::download_dir(),
        dirs::desktop_dir(),
        dirs::document_dir(),
        dirs::picture_dir(),
        dirs::audio_dir(),
        dirs::video_dir(),
        dirs::public_dir(),
        dirs::template_dir(),
        dirs::config_dir(),
        dirs::config_local_dir(),
        dirs::data_dir(),
        dirs::data_local_dir(),
        dirs::cache_dir(),
        dirs::state_dir(),
        dirs::preference_dir(),
    ];
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in named.into_iter().flatten() {
        if let Ok(canon) = std::fs::canonicalize(&dir) {
            if !out.contains(&canon) {
                out.push(canon);
            }
        }
        if !out.contains(&dir) {
            out.push(dir);
        }
    }
    out
}

#[cfg(unix)]
fn check_not_mount_point(folder: &Path) -> Result<(), ExtError> {
    use std::os::unix::fs::MetadataExt;
    let Some(parent) = folder.parent() else { return Ok(()) };
    // Not following a link: `folder` is canonical, so it and its parent are
    // the folders themselves.
    let dev = std::fs::symlink_metadata(folder)?.dev();
    let parent_dev = std::fs::symlink_metadata(parent)?.dev();
    if is_mount_point(dev, parent_dev) {
        return Err(ExtError::Permission(format!(
            "the file's folder ({}) is a drive of its own (a mount point): its whole folder cannot be granted; move it into a folder of its own",
            folder.display()
        )));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_not_mount_point(_folder: &Path) -> Result<(), ExtError> {
    Ok(())
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn is_mount_point(dev: u64, parent_dev: u64) -> bool {
    dev != parent_dev
}

fn check_fingerprint(sha256: &str) -> Result<String, ExtError> {
    let sha = sha256.trim().to_ascii_lowercase().replace(':', "");
    if heronite_package::id::is_sha256(&sha) {
        Ok(sha)
    } else {
        Err(ExtError::Permission("a certificate fingerprint is a SHA-256 in hex".into()))
    }
}

fn save(file: &Path, grants: &Grants) -> Result<(), ExtError> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(grants).map_err(|e| ExtError::Io(e.to_string()))?;
    heronite_data::temps::write_atomic(file, text.as_bytes(), Some(0o600))?;
    Ok(())
}

#[cfg(test)]
#[path = "permissions_tests.rs"]
mod tests;

#[cfg(test)]
mod widgets_text_tests {
    use super::widgets_text;
    use crate::manifest::{Widget, WidgetTarget as T};

    fn w(targets: &[T]) -> Widget {
        Widget { id: "w".into(), label: None, targets: targets.to_vec(), default_anchor: None, surface: None, replaces: None }
    }

    #[test]
    fn says_where_the_widgets_show() {
        assert_eq!(widgets_text(&[w(&[T::Focus, T::Drawer])]), "Shows 1 widget on game pages");
        assert_eq!(widgets_text(&[w(&[T::Shell]), w(&[T::Console])]), "Shows 2 widgets in the top bar and in console mode");
        assert_eq!(
            widgets_text(&[w(&[T::Drawer, T::Shell, T::Console])]),
            "Shows 1 widget on game pages, in the top bar and in console mode"
        );
    }
}
