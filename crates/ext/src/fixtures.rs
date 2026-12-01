//! Manifests of the reference extensions (test fixtures only: no real
//! extension is shipped from here).

pub const CUSTOM_IMPORTER: &str = r#"
api = 1
id = "custom-importer"
name = "Custom Importer"
version = "1.0.0"
author = "TIGamingTV"
license = "MIT"
homepage = "https://github.com/example/custom-importer"
description = "Import a downloaded game: scan a folder, move it to a storage location and add it to the library."
main = "main.js"

[platforms]
os = ["linux", "windows"]

[activation]
on = ["command:import-game"]

[permissions.library]
read = ["games", "paths"]
create = ["sideload"]

[permissions.files]
pick = [
  { id = "source", kind = "folder", access = "read+trash", purpose = "Scan downloads and send leftovers to the trash" },
  { id = "storage", kind = "folder", access = "read-write", purpose = "Move the game's folder to its storage location" },
]

[contributes]
library_add_menu = [{ id = "import", label = "Import downloaded game…", icon = "folder-plus", command = "import-game" }]
commands = [{ id = "import-game", label = "Custom Importer: Import downloaded game" }]

[[settings]]
key = "source"
label = "Downloads folder"
type = "folder"
access = "read+trash"
validate = { mustExist = true }

[[settings]]
key = "storage"
label = "Storage locations"
type = "list"
min = 1
max = 32

  [[settings.item]]
  key = "name"
  label = "Name"
  type = "text"
  validate = { required = true, maxLen = 40 }

  [[settings.item]]
  key = "path"
  label = "Folder"
  type = "folder"
  access = "read-write"
  validate = { mustExist = true }

[[settings]]
key = "defaultStorage"
label = "Default storage"
type = "select"
options_from = "setting:storage"

[[settings]]
key = "openMetadata"
label = "Open the metadata editor after importing"
type = "switch"
default = true

[[settings]]
key = "namePattern"
label = "Folder name pattern"
type = "text"
default = "{title}"
validate = { pattern = "^[^/\\\\]+$", maxLen = 80 }
"#;

pub const BACKLOGGD_STATUS: &str = r#"
api = 1
id = "backloggd-status"
name = "Backloggd Status"
version = "1.0.0"
author = "reubensinha"
license = "MIT"
homepage = "https://github.com/example/backloggd-status"
main = "main.js"

[activation]
on = ["startup", "event:game.status_changed", "command:link", "command:pull", "command:push"]

[permissions.library]
read = ["games"]
write = ["status"]

[permissions.network]
hosts = ["backloggd.com", "www.backloggd.com"]
cookies = true
rate = "1/2s"

[permissions.auth]
secrets = true
web_login = [
  { id = "backloggd", start = "https://backloggd.com/users/sign_in", done = "https://backloggd.com/", session_for = "backloggd.com" },
]

[permissions.optional]
list = ["auth.web_login.backloggd"]

[[data]]
key = "account"
scope = "global"
type = "status"

[[data]]
key = "slug"
scope = "game"
type = "string"
sync = true

[[data]]
key = "playing"
scope = "game"
type = "bool"
expose = true

[[data]]
key = "backlog"
scope = "game"
type = "bool"
expose = true

[[data]]
key = "played"
scope = "game"
type = "enum"
values = ["none", "played", "completed", "retired", "shelved", "abandoned"]

[contributes]
game_menu = [
  { id = "bl-link", label = "Backloggd → Link game…", command = "link", when = "!ext.backloggd-status.game.slug" },
  { id = "bl-root", label = "Backloggd", when = "ext.backloggd-status.game.slug", items = [
    { id = "playing", label = "Playing", command = "togglePlaying", checked = "ext.backloggd-status.game.playing == true" },
    { id = "backlog", label = "Backlog", command = "toggleBacklog", checked = "ext.backloggd-status.game.backlog == true" },
    { id = "p-comp", label = "Played: Completed", command = "setPlayed:completed", checked = "ext.backloggd-status.game.played == 'completed'" },
    { id = "p-shel", label = "Played: Shelved", command = "setPlayed:shelved", checked = "ext.backloggd-status.game.played == 'shelved'" },
    { id = "refresh", label = "Refresh status", command = "refreshOne" },
  ] },
]
card_badges = [{ from = "playing", when = "true", icon = "play", tone = "accent", text = "Playing" }]

[[settings.pages]]
id = "account"
label = "Account"

[[settings.pages]]
id = "mapping"
label = "Status mapping"

[[settings.sections]]
id = "login"
page = "account"
label = "Sign-in"

[[settings.fields]]
key = "status"
section = "login"
type = "status"
bind = "data:account"

[[settings.fields]]
key = "signIn"
section = "login"
type = "button"
label = "Sign in to Backloggd"
action = "signIn"
variant = "primary"
visible = "!ext.backloggd-status.signed_in"

[[settings.fields]]
key = "autoPush"
page = "mapping"
type = "switch"
label = "Push when a game's status changes"
default = true

[[settings.fields]]
key = "map"
page = "mapping"
type = "table"
label = "Heronite → Backloggd"
rows_from = "heronite:statuses"

  [[settings.fields.column]]
  key = "playing"
  label = "Playing"
  type = "select"
  options = ["unchanged", "on", "off"]

  [[settings.fields.column]]
  key = "played"
  label = "Played"
  type = "select"
  options = ["unchanged", "played", "completed", "retired", "shelved", "abandoned"]

[[settings.fields]]
key = "pullNow"
page = "mapping"
type = "button"
label = "Pull from Backloggd now…"
action = "pullAll"
confirm = "Replace the statuses of linked games with Backloggd's?"

[[settings.fields]]
key = "help"
page = "account"
type = "link"
label = "How Backloggd Status works"
url = "https://backloggd.com/about"
"#;

pub const ANIKI_HELPER: &str = r#"
api = 1
id = "aniki-helper"
name = "Aniki Helper"
version = "1.2.0"
author = "Mike-Aniki"
description = "Stats, news and Steam updates for theme widgets."
main = "src/main.mjs"
memory = "64MB"

[activation]
on = ["startup", "event:library.loaded", "event:selection.changed"]

[permissions.library]
read = ["games", "playtime", "activity", "art"]

[permissions.network]
hosts = ["api.steampowered.com", "*.steamstatic.com"]
rate = "4/s"

[permissions.images]
palette = true

[permissions.background]
every = "1h"
while_playing = false

[permissions.ui]
layout = true

[[data]]
key = "stats.month_h"
scope = "global"
type = "number"

[[data]]
key = "news"
scope = "global"
type = "list"

[[data]]
key = "players.now"
scope = "game"
type = "number"

[[data]]
key = "has_update"
scope = "game"
type = "bool"

[[data]]
key = "accent"
scope = "game"
type = "color"

[contributes]
widgets = [
  { id = "news_feed", targets = ["focus", "shell"], default_anchor = "after:game.timeline" },
  { id = "steam_stats", targets = ["focus", "drawer"], default_anchor = "after:game.hltb" },
]
console_shelves = [{ id = "suggested", label = "Suggested to play" }]
card_badges = [{ from = "has_update", when = "true", icon = "sparkle", tone = "accent", text = "Updated" }]
header_actions = [{ id = "refresh", label = "Refresh Aniki stats", icon = "refresh", command = "refresh" }]

[[settings.pages]]
id = "general"
label = "General"

[[settings.pages]]
id = "steam"
label = "Steam"

[[settings.pages]]
id = "news"
label = "News"

[[settings.fields]]
key = "accentFrom"
page = "general"
type = "select"
label = "Accent colour"
options = [{ value = "dominant", label = "Dominant" }, { value = "vibrant", label = "Vibrant" }]
default = "vibrant"

[[settings.fields]]
key = "months"
page = "general"
type = "number"
label = "Months of history"
min = 1
max = 24
step = 1
default = 12

[[settings.fields]]
key = "groups"
page = "general"
type = "multiselect"
label = "Suggest from these smart groups"
options_from = "heronite:smart_groups"

[[settings.fields]]
key = "steamKey"
page = "steam"
type = "secret"
label = "Steam Web API key"
validate = { pattern = "^[A-F0-9]{32}$" }

[[settings.fields]]
key = "scanNow"
page = "steam"
type = "button"
label = "Scan for updates now"
action = "scanSteamUpdates"

[[settings.fields]]
key = "rssUrl"
page = "news"
type = "url"
grantsHost = true
label = "News feed (RSS)"
placeholder = "https://example.org/feed.xml"

[[settings.fields]]
key = "about"
page = "news"
type = "info"
help = "News are read at most once an hour."
"#;

pub const APOLLO_SYNC: &str = r#"
api = 1
id = "apollo-sync"
name = "Apollo Sync"
version = "1.0.0"
author = "sharkusmanch"
main = "main.js"

[activation]
on = ["startup", "event:library.loaded", "event:settings.changed"]

[permissions.library]
read = ["games", "art"]

[permissions.network]
cookies = true
local = { origins_from = ["apolloUrl"], tls = "pin-first-use" }

[permissions.images]
render = true

[permissions.auth]
secrets = true

[contributes]
game_menu = [{ id = "export", label = "Export to Apollo", command = "exportOne" }]
nav_pages = [{ id = "manage", label = "Apollo Sync", icon = "cast", surface = "managePage" }]

[[settings]]
key = "apolloUrl"
label = "Apollo address"
type = "local-origin"
placeholder = "https://localhost:47990"

[[settings]]
key = "password"
label = "Password"
type = "secret"
"#;

/// A manifest with `extra` appended (TOML tables after the fixture's).
pub fn with(base: &str, extra: &str) -> String {
    format!("{base}\n{extra}\n")
}

/// A zip of `files` (what a `.heronite-ext` is).
pub fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in files {
        w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(bytes).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// The package of `manifest` with a `main.js` (or the manifest's `main`).
pub fn package_of(manifest: &str) -> crate::package::ExtPackage {
    let main = crate::manifest::parse(manifest).unwrap().main;
    crate::package::read_zip(&zip_of(&[("extension.toml", manifest.as_bytes()), (&main, b"export function run() { return 1; }")])).unwrap()
}
