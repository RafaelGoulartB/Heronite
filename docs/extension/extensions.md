# Writing a Heronite extension

An extension adds features to Heronite: a command, a page, a widget on a
game's page, a shelf in console mode, a store of games, an intro video. It is
a folder with an `extension.toml` (what it is and what it asks for) and a
JavaScript module; Heronite runs it in a process of its own, sandboxed, and
answers every request it makes after checking its permissions.

The extensions in [heronite-addons-official](https://github.com/RafaelGoulartB/heronite-addons-official/tree/main/extensions)
are complete examples: **Library Exporter** (a command, a dialog, saving a
file), **Boot Video** (an intro at startup: moments, an overlay, a video) and
**Steam News** (a widget that follows the game, an `http` effect, a card
badge, a background check).

See [Building a desktop experience](desktop-api.md) for action and panel
replacements, responsive controls, theme integration and library presets.
Run `heronite-rs ext capabilities` for the operations and UI points this
build supports. The [Shelves](examples/shelves) and [Choose a source](examples/choose-source)
examples are ready to run.

## Start

```sh
heronite-rs ext new my-extension --id my-extension --name "My extension"
heronite-rs ext check my-extension     # read it exactly as an install does
heronite-rs --ext-dev my-extension     # run it from its folder, reloaded on save
```

`--ext-dev` registers the folder as if it were installed (without copying it)
and reloads it whenever a file in it changes. Close Heronite first: a second
start hands its request to the one already running.

## The package

```text
my-extension/
  extension.toml   what it is, what it asks for, what it adds
  main.js          the entry module (other .js/.mjs modules may sit in folders)
  assets/          pictures, sounds, videos, fonts and data files (optional)
  icon.png         256×256, or icon.svg (optional)
  README.md        LICENSE (optional)
```

Nothing else is accepted (no executables, no native code). Modules are at
most 4 MB together; an asset at most 24 MB and all of them 40 MB. Files whose
name starts with a dot are left out (`.tools/`, `.git/`).

## extension.toml

```toml
api = 1
id = "my-extension"            # lowercase letters, digits and -
name = "My extension"
version = "1.0.0"
author = "You"
license = "MIT"
homepage = "https://..."
description = "One or two sentences shown in the store."
main = "main.js"

[permissions.library]
read = ["games", "playtime"]

[permissions.files]
export = true                  # files.saveAs

[[contributes.commands]]
id = "export"
label = "Export library…"
icon = "download"
```

Unknown keys are refused, so a typo is an error, not a silent no-op.
`heronite-rs ext check` prints what the user will see before installing.

### Permissions

Every host call needs the permission that covers it; the installer lists
them in plain words. Most are ordinary and shown without any mark; only
sensitive ones (accounts, changing or deleting the user's files, adding
programs that run, running during games, hiding games or showing hidden
ones, personal library data together with the internet) get a "Sensitive
access" badge. Ask only for what you use.

| Table | Keys |
| --- | --- |
| `[permissions.network]` | `hosts = ["api.example.org", "*.example.org"]`, `rate = "2/s"`, `cookies`, `local = { origins_from = ["serverUrl"], tls = "pin-first-use" }` |
| `[permissions.files]` | `pick = [{ id, kind = "file"\|"folder", access = "read"\|"read-write"\|"read+trash", purpose, grant = "self"\|"parent" }]`, `export` |
| `[permissions.library]` | `read = ["games","playtime","activity","art","notes","paths","hidden","emulators"]`, `write = ["status","categories","metadata","favourite","rating","notes","achievements","unlocks","playtime","art","hidden","structure"]` (`"hidden"` only with `read = ["hidden"]`, and Sensitive access; `"unlocks"` only with `"achievements"`, see [A live source of achievements](#a-live-source-of-achievements); `"structure"`: the categories, smart categories and statuses themselves), `create = ["sideload"]`, `store`, `remove` (`app.removeGame`) |
| `[permissions.launch]` | `observe`, `hook`, `veto`, `control` |
| `[permissions.auth]` | `web_login = [{ id, start, done, session_for }]`, `secrets`, `oauth` |
| `[permissions.images]` | `render`, `palette` |
| `[permissions.background]` | `every = "1h"` (at least 15 minutes), `while_playing`; `playing = "30s"` (10 seconds to 10 minutes): runs only while a game runs, needs `[permissions.launch] observe`. At least one of `every` and `playing`; `while_playing` only with `every` |
| `[permissions.ui]` | `layout` to propose grid options, `desktop` for [desktop actions and library view](desktop-api.md#control-the-library-from-javascript), `notifications` for system notifications. `ui.notify` with `system: true` also shows a notification of the system's (see [Telling the user](#telling-the-user)) |
| `[permissions.system]` | `hardware`: what the computer is (`system.hardware`) |
| `[permissions.downloads]` | `observe`: the download queue (`downloads.list`, the `downloads.changed` event); `control`: `downloads.pause` and `downloads.resume`, only with `observe` (see [The download queue](#the-download-queue)) |
| `[permissions.extensions]` | `read = ["<id>"]`: what these extensions publish for other extensions (`data.read`); `run = ["<id>"]`: the commands these extensions offer to other extensions (`ext.run`). Up to 16 ids each (see [Building on another extension](#building-on-another-extension)) |
| `[permissions.optional]` | `list = ["network.hosts", "files.pick.source"]`: asked when first used, not at install |

`local` lets the extension reach a server the user typed into one of its
`local-origin` settings (`http.local`): the origin they typed is granted
when they save the setting, and every request to it must lead to this
computer or a private network: `127.0.0.0/8`, `10.0.0.0/8`, `172.16.0.0/12`,
`192.168.0.0/16`, `100.64.0.0/10` (where Tailscale puts its machines, so
`http://100.101.102.103:8080` or `http://nas.tailnet.ts.net:8080` works), `::1`
and `fc00::/7`. A name is checked by what it resolves to when it connects.
Ports such as SSH, SMB and databases are refused. Under `tls =
"pin-first-use"` an `https://` server whose certificate is valid for its name
(a Let's Encrypt one, as `tailscale cert` gives) is accepted as on the
internet; a self-signed one is refused, as Heronite has no way yet to approve
its fingerprint, so use `http://` on the local network for such a server.
The internet (`hosts`) never reaches these addresses.

A `file` pick with `grant = "parent"` grants the **folder the chosen file is
in**, with the pick's access: for a file that needs the ones beside it (a
game's executable and its data). The installer and the picker say so, and
the pick ranks as a folder's. `files.pick` then answers
`{ handle, rel, name, kind: "folder", access }`, `rel` being the chosen file
inside the folder `handle` grants and `name` the folder's; a `pickFile`
effect adds `rel` to its answer. A file whose folder would grant too much
is refused: one at the top of a drive, on a mount point (another drive
mounted there, as `/media/you/USB` or `/Volumes/X`), directly in the home
folder or in one of the standard folders (Downloads, Desktop, Documents,
Pictures, Music, Videos, Public, Templates, the configuration, data and
cache folders), or in a folder holding one of those. A folder inside them
is fine: `~/Downloads/Hades/Hades.exe` grants `~/Downloads/Hades`. A
`folder` pick, or one a `file` setting uses, cannot have
`grant = "parent"`.

Such a handle (with `read-write` or `read+trash`) may move **its folder
itself**: `files.moveDir` with `srcRel: ""` (or `"."`), or a `moveDir`
effect with `src_rel: ""`, moves `D:\Downloads\Hades` into another handle,
say as `D:\Games\Hades`. The folder is checked again right before (still
the one granted, not a link or junction, and none of the folders refused
above); the destination must be another handle, outside the folder. Every
move holds the folders it touches until it ends, whatever handle reaches
them: while a folder is moved as a whole nothing is moved into or out of
it, it is not moved as a whole while something is moved into or out of it,
and two moves never share a destination ("this folder is being moved",
"another move into or out of … is under way"). Once the folder is in its
new place the handle is **revoked** (the answer's `rel` is where it now is
in the destination handle; pick again to reach it through this one): also when the copy across drives is in
place but the source could not be removed. A move refused, failed or
cancelled before that leaves the folder whole and the handle as it was. A
picked folder or a setting's folder never moves itself: `srcRel: ""` is
refused there ("cannot move the granted root folder itself").

### Contributions

| Key | What it adds |
| --- | --- |
| `commands` | entries of the command palette (and console mode's Extensions screen). Optional [`replaces`](desktop-api.md#replace-a-desktop-workflow) for a desktop library action |
| `sidebar` | rows of the ☰ menu (and the console menu) that run a command |
| `library_add_menu` | rows of the Add-game menu |
| `header_actions` | buttons beside the search field |
| `nav_pages` | a page of its own (`surface` draws it); with `replaces`, in the place of one of Heronite's pages (below) |
| `game_menu` | items of a game's context menu, with `when`, `checked` and one level of sub-items |
| `widgets` | `focus`, `drawer`, `shell`, `console`, [`toolbar` and `footer`](widget-regions.md). Optional [`replaces`](game-panel-widgets.md) for a game panel. An empty `body` takes no room |
| `game_fields` | [native rows in Quick facts or Details](#native-rows-on-a-games-page) from the extension's own game data |
| `console_shelves` | shelves of console mode fed by `data.publishList` |
| `card_badges` | a badge on game cards from a game-scoped `[[data]]` key |
| `moments` | a surface opened by Heronite itself: `on = "boot"` (when it starts) or `"console_enter"` |
| `uri` | handles `heronite://ext/<id>/...` (an OAuth answer, a link) |
| `hide` | takes parts of Heronite's own interface away (below) |
| `nav_tabs` | tabs in the header that open a page of Heronite or one of its own `nav_pages` (below) |
| `keybindings` | keyboard shortcuts of the desktop that run its `commands` (below) |
| `search` | a search of its own in the command palette, answered by `onSearch` (below) |
| `collections` | collections of the desktop Collection's filters, each the games of a list it publishes with `data.publishList` (below) |
| `filters` | filters of the desktop Collection on a game-scoped `bool`, `enum` or `status` `[[data]]` key (below) |
| `sorts` | sort orders of the desktop Collection on a game-scoped `number` or `string` `[[data]]` key (below) |

### Native rows on a game's page

Use `[[contributes.game_fields]]` for a label and a value inside an existing
section. The same four properties work in Quick facts and Details.
Heronite draws the rows from the extension's published data.

```toml
[[data]]
key = "hours"
scope = "game"
type = "number"

[[data]]
key = "engine"
scope = "game"
type = "string"

[[contributes.game_fields]]
id = "estimate"
label = "Estimated hours"
target = "game.quick_facts"
from = "hours"

[[contributes.game_fields]]
id = "engine"
label = "Engine"
target = "game.details"
from = "engine"
```

- Up to eight rows per extension. Each `id` starts with a letter or digit,
  uses up to 40 ASCII letters, digits, `-` or `_`, and is unique across both
  targets within the extension (ignoring case). The translatable `label`
  takes up to 40 characters.
- `from` names a `scope = "game"` key declared by this extension. Use a
  `number`, `string`, `enum`, `bool` (Yes or No), or `status` (its `text`).
  No `expose` or extra permission is needed for the row.
- Publish with `await ctx.call("data.setGame", { gameKey, key: "hours", value: 0 })`
  or [`data.setMany`](#publishing-data). Both zero and `false` are shown.
  Clear with `null`.
  Missing or blank values take no space. Text is trimmed and must fit on
  one line of up to 200 characters without control or formatting characters.
- On the desktop, Focus and the grid drawer append rows after the built-in
  ones (including On Linux / ProtonDB), in extension id order, then manifest
  order. A theme gets them wherever it draws the section. Hiding or omitting
  the section hides its rows. Each row has its own switch in Settings →
  Extensions → UI & Activity. Console mode has its own layout.

#### Adding an indicator, a tooltip and an action

All six properties below are optional on either target. Omit them for
plain text. For example, an extension that indexes screenshots can show
the count in Details and let the user inspect the index.

```toml
[[data]]
key = "shots"
scope = "game"
type = "number"

[[data]]
key = "checked"
scope = "game"
type = "string"

[[contributes.game_fields]]
id = "shots"
label = "Indexed screenshots"
target = "game.details"
from = "shots"
icon = "dot"
tone = "success"
format = "grouped"
tooltip = "Last indexed (UTC)"
tooltip_from = "checked"
command = "inspect"

[[contributes.commands]]
id = "inspect"
label = "Inspect screenshot index"
icon = "image"
```

Publish a reading and its timestamp together to keep them in sync.

```js
await ctx.call("data.setMany", {
  games: { [gameKey]: { shots: 12345, checked: new Date().toISOString() } }
});
```

| Property | What Heronite draws or does |
| --- | --- |
| `icon` | A built-in [HUI icon](../../crates/ext/src/hui.rs) such as `clock`, `save` or `image`, or `dot` for a small round indicator beside the value. Unknown names, paths and URLs are refused. |
| `tone` | The theme's `accent`, `info` (uses the accent), `success`, `warning`, `danger` or `muted` colour for the value and its icon. Use `"status"` only on a `status` key to follow its published tone. Keep the meaning in the text so colour is optional. |
| `format` | `"grouped"` on a `number` uses the interface language's grouping and decimal separators. For example, `12345.67` becomes `12,345.67` in English and `12.345,67` in German. Digits and exponents are preserved. Sorting, filtering and other consumers still see the original data. JavaScript's own precision limits apply before publication. |
| `tooltip` | One translatable line of plain text, up to 120 characters. |
| `tooltip_from` | A `string` key declared by the same extension with `scope = "game"`. Its value for the displayed game appears below the static line or on its own. The same 200-character, single-line rules as the row apply. Missing, blank or invalid context is ignored. The script supplies the final text, including any date formatting. |
| `command` | The exact id of one of the same extension's `[[contributes.commands]]`. Clicking the row or activating it with Enter or Space while focused runs that command as a user action. The tooltip names the command and extension. |

With `type = "status"`, try `icon = "dot"` and `tone = "status"` with a
published value such as `{ tone: "warning", text: "Index incomplete" }`.
A missing or `neutral` status tone uses the normal text colour. Without
`tone`, even a status appears as plain text. A fixed tone always wins.

In `onCommand({ command, args }, ctx)`, use `args.gameKey` for the game the
row showed. The palette also supplies a game key when a game is selected,
so handle a missing key there. The field never supplies custom arguments.
The command needs no `expose` flag. Library reads, hidden games and other
calls still follow the extension's existing permissions. Switching off
the command leaves a read-only row. A click on an obsolete row after a
game switch is ignored.

Drawing or hovering a row never runs the script. There are no style,
markup, URL, script or shell actions. Use a [widget](#surfaces-hui)
for custom layouts or more controls.

#### Keeping a row up to date

To load a live value without a widget,
subscribe to `"event:selection.changed"` in `[activation] on` with
`[permissions.library] read = ["games"]`. Use `payload.keys[0]` in `onEvent`
and keep that key through the request. Fast selections are combined and
hidden games follow the usual read permissions. For a game already selected
when the extension starts, handle `"event:library.loaded"` and call
`games.selected`. Each game keeps its own value until the extension clears
it or is disabled. For a live reading, clear the previous value before fetching,
discard replies overtaken by a newer request and stay within the
[three-second event limit](#limits).

Two complete examples show different ways of using the same fields.

- [Playtime Goal](../../crates/ext/tests/addons/playtime-goal) works offline.
  It reads local playtime on selection, shows progress toward 100 hours as
  a status in Quick facts and the remaining minutes in Details. Activate
  either row or **Inspect playtime goal** in the palette to read the
  current total and see it in a toast. At the goal the remaining time is
  zero. Without a playtime value both rows disappear.
- [Steam Players Now](../../crates/ext/tests/addons/steam-players-now) sends
  only a Steam game's app id to Steam's public player-count API. It needs
  no API key and does not poll. Quick facts shows a dot and a grouped
  count. Hover for the UTC time of the last successful reading. Activate
  the row to refresh it. The count and timestamp clear together on a
  new selection or refresh. If the request fails and the row disappears,
  use **Refresh Steam player count** in the command palette to retry.

To try the offline example from a checkout, run
`heronite-rs --ext-dev crates/ext/tests/addons/playtime-goal`. Substitute
`steam-players-now` for the online example.

### Hiding parts of Heronite

`[[contributes.hide]]` takes a part of Heronite's interface away while the
extension runs: a "viewer" that shows the library without Play or Install,
a kiosk without the store pages.

```toml
[[contributes.hide]]
target = "action.play"

[[contributes.hide]]
target = "nav.downloads"
when = "data.viewer"   # optional
```

`target` is one of these (the same list a theme's `[interface] hide` reads):

| Group | Targets |
| --- | --- |
| Actions, hidden everywhere they are offered: the game page and the drawer, the bar on covers, a game's context menu, the command palette and the quick launcher, console mode's game page and menus | `action.play`, `action.install`, `action.uninstall` |
| Pages: the ☰ menu's row, the page's entry in the palette, console mode's menu, the bumpers' page order | `nav.downloads`, `nav.stats`, `nav.wine`, `nav.emulators`, `nav.recomps`, `nav.stores` (the Stores row and every store page), `nav.software` |
| The header | `view.filter_button`, `view.quick_toolbar`, `view.filter_chips`, `view.mode_switch`, `status.pills` |
| The game page and the drawer | `game.status_picker`, `game.action_buttons` (favourite and settings), `game.rating`, `game.quick_facts`, `game.left_off`, `game.copies`, `game.overview`, `game.screenshots`, `game.media`, `game.details`, `game.dlc`, `game.hltb`, `game.achievements`, `game.timeline`, `game.related`, `game.links` |
| Covers | `card.title`, `card.caption`, `card.store_badges`, `card.category_badges`, `card.favourite_star`, `card.status_dot`, `card.copies_badge` |

The ids of the last three groups are a theme layout's widget ids: they go
from Heronite's own screens and from a theme's layout alike, taking no room
there. `action.play` and `action.install` take the bar on covers
(`card.play_overlay`) and the Play button (`game.play_button`) away for the
games they apply to; Stop, and the progress of a launch, stay.

- The ☰ button, the search box, the window's controls, Settings, the
  Extensions and Add-ons entries and the Collection always stay, so the
  user can find what is hidden and show it again: naming one is an error.
  So is a target that is not in the list (the error lists them), one given
  twice, and more than 32 entries.
- `when` takes the expressions of the other contributions, read against
  the extension's own global data (`data.set`): hidden while it holds.
  It never reads a game (`game.installed` is refused); what is hidden is the
  same for every game.
- The installer and `heronite-rs ext check` say it in one line ("Hides parts
  of Heronite: Play, Install, the Downloads page"), without the "Sensitive
  access" mark: it changes only how Heronite looks. An update that hides
  one more part waits for the user, as a new permission does.
- Each part is listed in Settings → Extensions → the extension → UI &
  Activity, with a switch that shows it again. Everything comes back when
  the extension is turned off, removed or stopped after errors, and in
  safe mode.
- Hiding is a matter of looks, not a lock: a hidden page's shortcut
  (`Ctrl 2`) still opens it, another extension's `launch.start` still
  starts a game, its `launch.install` and `launch.uninstall` still open
  Heronite's Install and Uninstall of a game (hidden `action.install` and
  `action.uninstall` included), and a game's command line still runs. An
  extension that must stop a launch vetoes it with
  `[permissions.launch] veto` (`onBeforeLaunch`).

`[[contributes.hide]]` is new in the Heronite release after 2.2; older ones
refuse the manifest, as they refuse any key they do not know. An extension
that should also install there ships without it and does what it can
without it; a later version adds it once that release is out.

### Tabs in the header

`[[contributes.nav_tabs]]` puts tabs at the top of the desktop window, as
some launchers have ("Library, Downloads, Statistics"), instead of
reaching those pages through the ☰ menu only. A header action
(`header_actions`) is an icon beside the search field that runs a command;
a tab has a label, opens a page and shows which page is on screen.

```toml
[[contributes.nav_tabs]]
id = "downloads"
route = "downloads"          # a page of Heronite (below), or "ext:<this extension's id>/<page id>"
label = "Downloads"          # optional for a page of Heronite: its own translated title
icon = "download"            # optional
when = "data.ready"          # optional

[[contributes.nav_tabs]]
id = "board"
route = "ext:top-bar/board"  # one of its own nav_pages
label = "Board"              # required for its own page
```

- `route` is one of the [route names](#route-names) or
  `ext:<this extension's id>/<page id>` for a page it adds with
  `nav_pages`. `collection` is refused: Heronite puts the Collection's tab
  first by itself whenever there are tabs, so the user can always get back.
  So is a name that is not a page (the error lists them), another
  extension's page, a page id it does not contribute, a route or an id
  given twice, and more than 32 tabs.
- `label` (at most 24 characters) is required for its own page; a page of
  Heronite has its translated title without one. `icon` takes the names
  the other contributions take; without it the page's own icon is used.
- `when` takes the expressions of the other contributions, read against
  the extension's own global data (`data.set`): the tab shows while it
  holds. It never reads a game (`game.installed` is refused): the header is
  the same for every game.
- It needs no permission (a tab is one more way to a page that is there
  already). The installer and `heronite-rs ext check` list it with the
  other contributions ("Adds 2 tabs to the header").
- The strip starts with the Collection's tab, then the theme's
  (`[interface] tabs`), then the extensions' in the order the user gave;
  a page named twice shows once. The tab of the page on screen is marked; a
  click opens the page as its ☰ menu row does (the `software` tab opens a
  menu with the user's tools and the way to their page). The strip is in the
  Collection's header, between the ☰ button and the search field, and in
  the top bar of every other page. In a narrow window the tabs that do not
  fit are left out from the end (the ☰ menu still lists every page). Console
  mode does not show them.
- A page hidden by a theme or an extension (`nav.downloads`, ...) or not
  available on this system has no tab. Each tab is listed in Settings →
  Extensions → the extension → UI & Activity with a switch; the tabs go
  away when the extension is turned off, removed or stopped after errors,
  and in safe mode.

`[[contributes.nav_tabs]]` is new in the Heronite release after 2.2; older
ones refuse the manifest, as they refuse any key they do not know. An
extension that should also install there ships without it (its
`nav_pages` are in the ☰ menu there, and a `header_actions` button can
run a command that calls `app.navigate`); a later version adds the tabs
once that release is out.

### Taking the place of a page

`replaces` on a `[[contributes.nav_pages]]` entry makes the extension's page
one of Heronite's own while the extension runs: a Statistics page of its
own, its own view of the downloads. Every way the user has to that page
opens the extension's instead.

```toml
[[contributes.nav_pages]]
id = "stats"
label = "Statistics"
icon = "chart"
surface = "stats"
replaces = "stats"     # one of Heronite's pages, by its route name
```

- `replaces` is the [route name](#route-names) of a page of Heronite:
  `downloads`, `stats`, `wine`, `emulators`, `recomps`, `software`, or a store's or store client's
  page (`epic`, `gog`, `amazon`, `itch`, `steam`, `xbox`, `battlenet`, `ea`,
  `ubisoft`, `rockstar`). `collection` and `settings` are refused: the user
  must always reach the library, and the settings that turn the extension
  off. So are another extension's page and a name that is not a page (the
  error lists the allowed ones), two of its pages replacing the same one,
  and a page it also hides with `[[contributes.hide]]` (`nav.stats` for
  `stats`; `nav.stores` covers every store page): the error names both. A
  tab of its own for the replacing page is refused too: its tab names the
  route it replaces (`route = "stats"`), and opens it.
- There is no `when`: the page is replaced while the extension runs.
- What opens the extension's page: the ☰ menu's row, the page's tab
  (`nav_tabs`, a theme's `[interface] tabs`), its `Ctrl` shortcut (`Ctrl 6`
  for Statistics), its entry in the command palette, the bumpers of a
  controller on the desktop, `app.navigate({ route: "stats" })` and the
  `navigate` effect of any extension. The row, the tab and the palette's
  entry keep the page's own title and icon (the user asked for
  "Statistics") and show as on screen while the extension's page is; the
  extension's page has no row of its own in the ☰ menu then.
- `page.changed` and `app.info`'s `route` name the page on screen, the
  extension's (`ext:<its id>/<page id>`, `"extension"` for the others).
- The installer and `heronite-rs ext check` say it in one line ("Replaces
  pages of Heronite: Statistics"), without the "Sensitive access" mark: it
  changes what a page shows, and the extension learns nothing from it. An
  update that replaces one more page waits for the user, as a new
  permission does.
- Each replaced page is listed in Settings → Extensions → the extension →
  UI & Activity with a switch: switched off, Heronite's own page is back
  and the extension's is an ordinary page, with its own row in the ☰ menu.
  Everything comes back when the extension is turned off, removed or
  stopped after errors, and in safe mode. Stopped while its page is on
  screen, the page stays until the user leaves it (Esc, the ☰ menu, a tab
  or a shortcut), and the next visit opens Heronite's own.
- When two extensions replace the same page, the first of the installed
  extensions in the order of their ids has it; the other's page is an
  ordinary page.
- A page hidden by a theme or an extension (`nav.stats`) stays hidden: the
  replacement does not bring its row or tab back. A page this system does
  not have (Wine on Windows, a store not supported here) is not replaced,
  and the extension's page is an ordinary page there.
- Console mode has its own screens: nothing changes there.

Some of Heronite's own flows still open its own page, because what they
lead to is only there: Downloads from the header's download progress, a
game's "Show in Downloads" and its Play while it downloads (the progress
the user was just promised); the Epic Games page to sign in again; the
Wine Manager to download Proton for a game; Statistics for the Year in
review; a page's own commands in the palette ("Pause downloads"); the
pages the first-run screen and the onboarding's tour show (signing in to a
store, setting up emulators).

`replaces` is new in the Heronite release after 2.2; older ones refuse the
manifest, as they refuse any key they do not know. An extension that
should also install there ships the page as an ordinary `nav_pages` entry
(a row of its own in the ☰ menu); a later version adds `replaces` once
that release is out.

### Keyboard shortcuts

`[[contributes.keybindings]]` gives one of its commands a keyboard shortcut
on the desktop, so a command the user runs often is a key away instead of
a trip through the command palette.

```toml
[[contributes.keybindings]]
command = "export"        # one of its [[contributes.commands]]
key = "ctrl+shift+e"
when = "data.ready"       # optional
```

- `key` is modifiers and one key joined by `+`, in lowercase: the
  modifiers `ctrl`, `alt` and `shift`, in any order and each at most once,
  then a letter `a`-`z`, a digit `0`-`9` or `f1`-`f12`. Heronite keeps it
  as `ctrl+alt+shift+<key>` (`shift+ctrl+e` is `ctrl+shift+e`). It holds
  `ctrl` or `alt`: a key alone, or with `shift` only, types into the search
  field.
- Heronite reserves its own shortcuts for the app. These include the ones
  in the `?` dialog (`ctrl+k`, `ctrl+l`, `ctrl+n`, `ctrl+0` to `ctrl+6`, `ctrl+f`,
  `ctrl+a`, `ctrl+z`), the text-editing ones (`ctrl+c`, `ctrl+v`, `ctrl+x`,
  `ctrl+y`, `ctrl+shift+z`) and `alt+f4`. `heronite-rs ext check` refuses a
  manifest that names one, with the error naming the shortcut. Heronite's
  own keys come first at run time all the same (a key Heronite or one of
  its pages answers never reaches an extension), so when a later release
  takes a key an installed extension uses, the extension keeps working
  without that shortcut.
- `command` is one of its `[[contributes.commands]]`; a `key` given twice,
  and more than 16 shortcuts, are errors.
- `when` takes the expressions of the other contributions, read against
  the extension's own global data (`data.set`): the shortcut fires while it
  holds. It never reads a game (`game.installed` is refused).
- It needs no permission (it runs a command the palette offers already).
  The installer and `heronite-rs ext check` list it with the other
  contributions ("Adds 2 keyboard shortcuts").
- The shortcut runs the command as its palette entry does: a user action,
  with the selected game as `gameKey`, that may open a surface, ask a
  question or navigate. It fires on any page of the desktop while no
  dialog, menu, command palette or screenshot viewer is open and no text
  field has the keyboard. The palette shows it beside the command's entry,
  and the `?` dialog lists the extensions' shortcuts in a group of their
  own, "Extensions", with the command's label and the extension's name.
- When two extensions ask for the same key, the first of the installed
  extensions in the order of their ids has it. Each shortcut is listed in Settings →
  Extensions → the extension → UI & Activity with a switch; switched off,
  it does not fire (and another extension's shortcut for the same key
  does). The shortcuts go away when the extension is turned off, removed or
  stopped after errors, and in safe mode. Console mode has none.

`[[contributes.keybindings]]` is new in the Heronite release after 2.2;
older ones refuse the manifest, as they refuse any key they do not know.
An extension that should also install there ships without it (its
commands are in the palette there); a later version adds the shortcuts
once that release is out.

### A search in the command palette

`[[contributes.search]]` lets the command palette answer what the user
types with the extension's own results: pages of a wiki, a store's
catalogue, its own notes. The user types the search's keyword, a space and
the query (`wiki mario`); Heronite asks the extension's `onSearch` and
lists what it answers.

```toml
[[contributes.search]]
id = "wiki"
label = "Search the wiki"
keyword = "wiki"                # what the user types first: "wiki mario"
icon = "search"                 # optional, the names other contributions take
placeholder = "A page's name"   # optional, shown while nothing is typed after the keyword
when = "data.ready"             # optional, the extension's own global data only
```

```js
export async function onSearch({ search, query }, ctx) {
  const pages = await find(query, ctx);
  return { items: pages.map((p) => ({ id: p.id, title: p.title, subtitle: p.summary, command: "open-page", args: { id: p.id } })) };
}
```

- `id` is an id as the other contributions' (`open-page`), and `label` (at
  most 60 characters) is required. `keyword` is 2 to 16 characters of `a`
  to `z`, `0` to `9` and `-`, starting with a letter. The words the palette
  reads itself when they start what is typed (`play`, `install`,
  `settings`, `open`, `hide`, `log`, `actions` and the like, as in
  `play <game>`) are refused, with the error naming the word.
  `placeholder` is at most 120 characters, and `icon` takes the names the
  other contributions take.
- An `id` or a `keyword` given twice, and more than 8 searches, are errors.
- `when` takes the expressions of the other contributions, read against
  the extension's own global data (`data.set`): the search is offered
  while it holds. It never reads a game (`game.installed` is refused).
- It needs no permission. The installer and `heronite-rs ext check` list it
  with the other contributions ("Adds 1 search to the command palette"),
  and `ext check` warns when the script exports no `onSearch`.

What the user sees: each search is an entry of the palette, with its label,
the extension's name and its keyword where a command's shortcut shows.
Choosing it puts the keyword and a space in the field, and the palette
stays open. While the field starts with the keyword and a space, the
palette lists only that search's results, under its label (no pages,
actions or games); while nothing is typed after the keyword it shows the
`placeholder` (or the label). Once the user stops typing for about a
quarter of a second, Heronite calls `onSearch({ search, query })`:
`search` is the search's `id`, `query` the text after the keyword, trimmed,
at most 200 characters. A newer query takes the place of an older one: the
answer to a query that is no longer in the field is dropped. While an
answer is awaited the last results stay, marked "Searching…"; a failure or
a time-out shows "No results" with the reason on one line, and is in the
log.

The extension is given only what is typed after its own keyword. What the
user types anywhere else in the palette, another extension's query and the
Collection's search field never reach it, and nothing is sent until the
field starts with its keyword and a space.

The answer is `{ items: [...] }`, at most 20 items (the rest are left
out). An item is `{ id, title, subtitle, icon, command, args }`:

- `id` (a string, or a number taken as its text) tells the items apart;
  one given twice is left out.
- `title` (at most 120 characters) is required, `subtitle` (at most 240)
  is optional; both are checked as HUI text (no line breaks, control or
  invisible characters).
- `command` is one of its `[[contributes.commands]]`, and `args` (optional)
  is at most 2,048 bytes of JSON.
- `icon` takes the names the other contributions take; one Heronite does
  not know shows the default icon.

An item that breaks a rule is left out and the reason logged; the other
items still show. An answer that is not `{ items: [...] }` shows no
results, and the log says why.

Choosing an item closes the palette and runs its `command` as a palette
command runs: a user action (it may open a surface, ask a question or
navigate), with the item's `args` as `onCommand`'s `args` (the selected
game's `gameKey` is not added). `onSearch` itself is not a user action: it
may call the host as any handler does (`http` with its network permission,
`games.query` with its library permission), but it cannot open a surface,
a file chooser or a page; only the chosen item's command can.

One `onSearch` of an extension runs at a time. A query typed while one runs
waits, and only the latest waits; a call that is no longer needed is not
stopped but runs to its end, and its answer is dropped. Such a call is not
a failure; an error, a turn over its budget or a call over its time count
as any handler's do ([Limits](#limits)).

When two extensions ask for the same keyword, the first of the installed
extensions in the order of their ids has it. Each search is listed in
Settings → Extensions → the extension → UI & Activity with its label and
keyword and a switch; switched off, it is not offered (and another
extension's search for the same keyword is). The searches go away when the
extension is turned off, removed or stopped after errors, and in safe mode.
Console mode and the quick launcher have none.

`[[contributes.search]]` is new in the Heronite release after 2.2; older
ones refuse the manifest, as they refuse any key they do not know. An
extension that should also install there ships without it (a command can
open a surface with a search field of its own); a later version adds the
search once that release is out.

### Collections, filters and sort orders

What an extension knows about the user's games ("playable on a handheld",
"on sale", "friends play this", "in my backlog plan") can be a way to look
at the library on the desktop: a collection to pick in the Collection's
filters, a filter, a sort order. All three show what the extension
publishes already ([Publishing data](#publishing-data)); none needs a
permission or a host call of its own.

```toml
[[data]]
key = "handheld"
scope = "game"
type = "enum"
values = ["verified", "playable", "unsupported"]

[[data]]
key = "coop"
scope = "game"
type = "bool"

[[data]]
key = "hours"
scope = "game"
type = "number"

[[contributes.collections]]
id = "plan"
label = "Backlog plan"
icon = "list"                # optional
from = "plan"                # a list the script publishes with data.publishList
when = "data.ready"          # optional, the extension's own global data only

[[contributes.filters]]
id = "handheld"
label = "Handheld"
from = "handheld"            # a [[data]] key with scope = "game": bool, enum or status

[[contributes.filters]]
id = "coop"
label = "Co-op"
from = "coop"

[[contributes.sorts]]
id = "hours-to-beat"
label = "Hours to beat"
from = "hours"               # a [[data]] key with scope = "game": number or string
```

The script feeds them as it feeds the rest of what it publishes:

```js
export async function onEvent({ name }, ctx) {
  if (name !== "startup") return;
  const plan = await myBacklog(ctx);                     // [{ key, hours, handheld, coop }, ...]
  const games = {};
  for (const g of plan) {
    games[g.key] = { hours: g.hours ?? null, handheld: g.handheld ?? null, coop: g.coop === true };
  }
  // One call for the list and every game's values; the games left out of
  // `games` lose the values they had for these keys.
  await ctx.call("data.setMany", {
    lists: { plan: plan.map((g) => g.key) },
    games,
    replace: ["hours", "handheld", "coop"],
  });
}
```

- `id` is an id as the other contributions' and is given once per kind;
  `label` (at most 40 characters) is required; `icon` (a collection's only)
  takes the names the other contributions take. At most 16 of each kind.
- A collection's `from` is a list id as `data.publishList` takes it
  (lowercase letters, digits, `-`, `_` and `.`, at most 64 characters). A
  filter's and a sort order's `from` names a `[[data]]` key of the manifest
  with `scope = "game"`: a filter takes a `bool`, `enum` or `status` key, a
  sort order a `number` or `string` key; another type, a global key and a
  key the manifest does not declare are errors that say which.
- A `status` filter offers one choice per text its games have, at most 32:
  past that, the 32 texts the most games of the library have. A game whose
  text is not among them is still kept when that text is picked (a pick
  saved before, for example).
- `when` takes the expressions of the other contributions, read against
  the extension's own global data (`data.set`): it is offered while it
  holds. It never reads a game (`game.installed` is refused).
- It needs no permission. The installer and `heronite-rs ext check` list
  them with the other contributions ("Adds 2 collections to the library's
  filters", "Adds 1 filter to the library's filters", "Adds 1 sort order to
  the library's sort menu").

What the user sees: the Collection's View menu (the filter button beside
the search field) has a block of its own for the extensions under its
Filter part, headed by each extension's name: a collection is a pill with
its icon and its number of games, a `bool` filter a switch ("Co-op"), and
an `enum` or `status` filter a row of choices, "Any" and one per value,
labelled by the value title-cased ("Verified", "Playable", "Unsupported";
for a `status`, each text the games have now, at most 32). The View menu's
search finds them too (`extension: hand`), and the command palette has an
entry for each ("Filter Capability Test: Backlog plan", "Filter Handheld:
Verified", "Sort by Hours to beat"). What is on shows as a chip in the
header, like any other filter, and combines with the others as a smart
category does: a collection is one of the picked categories (a game in any
of them shows), a filter must hold as the search, the statuses and the
other filters must.

A collection shows the games of its list the library has and shows: a key
the library does not know, or a game hidden from view, is left out. Until
the extension publishes the list (for a filter, a value of its key) after
it starts, and while the `when` does not hold, a pick of it narrows
nothing: its chip and the menus still show it picked, and the Collection
shows the games the other filters let through, so it is never empty only
because the extension has not answered yet (its `startup` handler runs a
while after Heronite opens). Once published, a list emptied since is a
collection of 0 games. A sort order is one more
entry of the sort menus (the View menu's "More" list and the quick
toolbar's), under the extension's name, after Heronite's own; it turns
around with the direction button ("Lowest first", "Highest first" for a
number, "A → Z" for a string), and the games without a value come last both
ways. Picking a collection while no other collection, smart category or
category is picked sorts the Collection "As listed", the list's own order,
until the user picks another sort or another collection; dropping the
collection gives back the sort picked before.

Picks are kept as a smart category's are, across restarts and in the saved
views (`ui-state.json`: a collection in `smartGroups` as
`ext:<extension id>.<collection id>`, a filter in `extFilters` as
`{ "ext:<extension id>.<filter id>": "<value>" }`, `"true"` for a `bool`,
a sort order in `extSort`, `"listed"` for "As listed"). While the
extension does not run (turned off, stopped after errors, in safe mode or
while extensions are off for the run), its picks stay saved but apply
nothing, so the Collection is never filtered by something the user cannot
see; they apply again once it runs. When it is removed, or its new version
no longer has the collection, filter, value or sort order, and when the
user switches one off in Settings → Extensions → the extension → UI &
Activity (each has a switch there), its picks are dropped, on screen and in
the saved views, as a deleted smart category's are. Console mode keeps its
`console_shelves` and shows none of these.

The extension learns nothing from them: it is not told when the user picks
its collection, filter or sort order, and nothing of what is picked reaches
it.

`[[contributes.collections]]`, `[[contributes.filters]]` and
`[[contributes.sorts]]` are new in the Heronite release after 2.2; older
ones refuse the manifest, as they refuse any key they do not know. An
extension that should also install there ships without them (a
`console_shelves` entry shows the same list in console mode there); a later
version adds them once that release is out.

### Route names

The pages of Heronite, by the names a tab's `route`, a theme's
`[interface] tabs`, `app.navigate({ route })` and the `navigate` effect
take:

| Route | Page |
| --- | --- |
| `collection` | the Collection (not for a tab: it always has one) |
| `downloads` | Downloads |
| `stats` | Statistics |
| `wine` | Wine Manager (Linux) |
| `emulators` | Emulators |
| `recomps` | Recomps |
| `software` | Software (the user's tools) |
| `epic`, `gog`, `amazon`, `itch`, `steam`, `xbox` | a store's page |
| `battlenet`, `ea`, `ubisoft`, `rockstar` | a store client's page |
| `settings` | Settings |
| `ext:<extension id>/<page id>` | a page an extension adds with `nav_pages` |
| `game:<key>` | a game's page: the Collection with the game selected and its drawer open, as a click on its cover leaves it; in console mode, console mode's page of the game. Only for `app.navigate` and the `navigate` effect (not a tab), and only for a game the extension may see: a hidden one without `read = ["hidden"]` is not there ("no game … in the library"). A game the Collection does not show (hidden while "Show hidden games" is off) opens nothing |

A page this system does not have (Wine on Windows, a store not supported
here) opens nothing and has no tab. A page an extension's page
[takes the place of](#taking-the-place-of-a-page) opens that page under its
route name, from a tab and `app.navigate` alike.

### Settings

`[[settings]]` fields get a settings page drawn by Heronite (desktop and
console), validated before they are saved: `text`, `secret` (kept in the
system keyring), `number`, `switch`, `select`, `multiselect` (with
`options_from = "heronite:statuses"` and friends), `local-origin`, `url`,
`folder`, `file` (with a `pick` and `filters`), `list`, `table`, `button`
(runs an action), `status`, `info`, `link`, `view` (opens a surface).

A top-level `folder` field may suggest a folder with `default = "downloads"`
(or `"documents"`, `"desktop"`, `"pictures"`, `"home"`; never a path). It is
not a value: the setting stays empty, and while it is, Settings shows a
"Use Downloads" button beside the picker (when this computer has that
folder) that grants it in one click, as picking it would. Console mode's
folder browser opens there.

### Translating what the manifest says

A script can draw its own surfaces in the user's language
(`app.info().language`), but what Heronite draws from the manifest is as
the author wrote it, unless the manifest translates it:

```toml
[translations.pt-BR]
"Export library…" = "Exportar biblioteca…"
"Backlog plan" = "Plano de backlog"

[translations.de]
"Export library…" = "Bibliothek exportieren…"
```

A table per language, named by the code `app.info` gives (`en`, `pt-BR`,
`es`, `de`, `fr`, `zh-CN`, `ru`, `tr`) or its base language (`pt`, `zh`); any
other code is refused, with the list. A key is a text as the manifest writes
it elsewhere, and its value is that text in the table's language.

What is translated: the `description`; the `label` of every contribution
(`commands`, `sidebar`, `library_add_menu`, `header_actions`, `nav_pages`,
`game_menu` and its sub-items, `widgets`, `game_fields` and its `tooltip`,
`console_shelves`, `nav_tabs`,
`search` and its `placeholder`, `collections`, `filters`, `sorts`; a
keyboard shortcut shows its command's), a card badge's `text`, the settings'
pages' and sections' `label` and `help`, every `[[settings]]` field's
`label`, `help`, `placeholder`, `confirm` and its options' `label`, and a
`files.pick`'s `purpose`. What is not: the extension's `name` (it identifies
the extension), ids, keys, `when` and other expressions, the `values` of a
`[[data]]` enum and an option's `value` (what the script reads back), and
anything the script is given: `onCommand` gets the command's `id` as ever,
and no translation ever reaches the script. The installer's list of what an
extension asks for, and `heronite-rs ext check`, show the manifest as
written.

Heronite picks each text in the interface's language: from its own table
(`pt-BR`), else from its base language's (`pt`), else as written. A text a
table does not have stays as written, so a table may translate only some.
When the user changes Heronite's language, the extensions' labels follow
at once; a settings page already open shows the new language once it is
opened again.

A translation is checked as the text it stands for: one line (only the
`description` may have line breaks), no control or invisible characters,
at most 200 characters, and never longer than its field allows: one longer
than a tab's 24 characters is refused when the manifest is read,
naming the field ("translations.de: the translation of
contributes.nav_tabs.plan.label is longer than 24 characters"). A table
holds at most 400 texts, and a manifest at most 16 tables. A key that is no
text of the manifest is not an error (a table can be shared by several
extensions): `heronite-rs ext check` warns of it ("translates a text the
manifest does not have") and names the languages the manifest translates
into ("Translated into: de, pt-BR").

`[translations]` is new in the Heronite release after 2.2. An older release
refuses the manifest, as it refuses any table it does not know: an
extension that should also install there ships without it until that
release is out.

## The script

Each exported function is a handler Heronite calls with `(payload, ctx)`.
`ctx.call(op, args)` asks the host for something and returns a promise.

```js
export async function onCommand({ command, args }, ctx) {
  if (command === "export") await ctx.call("ui.openSurface", { surface: "export" });
}

export async function onEvent({ name, payload }, ctx) {
  if (name === "game.started") await ctx.call("log.info", { message: `playing ${payload.key}` });
}
```

| Handler | Called for |
| --- | --- |
| `onCommand({ command, args })` | a command, menu item or button contributed in the manifest |
| `onSurface({ surface, phase, props, state, msg })` | drawing a surface (see below) |
| `onEvent({ name, payload })` | every event in `[activation] on` (`event:game.started`, ...) |
| `onBeforeLaunch({ game, key })` | `launch.hook` / `launch.veto`: answer `{ env }` or `{ cancel, reason }` |
| `onSearch({ search, query })` | a search of its own in the command palette (`[[contributes.search]]`): answer `{ items }` |
| `backgroundTick(payload)` | `[permissions.background]`: on its `every` schedule with no payload (`null`), and with `playing`, while a game runs, `{ reason: "playing", playing: ["<game key>", ...] }` |

Events: `startup`, `shutdown`, `library.loaded`, `games.changed`,
`game.status_changed`, `game.installed`, `game.uninstalled`, `game.started`,
`game.stopped`, `session.recorded`, `achievement.unlocked`,
`selection.changed`, `settings.changed`, `uri`, `mode.changed`,
`page.changed`, [`view.changed`](desktop-api.md#control-the-library-from-javascript)
(with the desktop permission), `downloads.changed`. Listeners can also be added with
`ctx.on(name, fn)` from any handler.

`mode.changed` (`{ mode }`, `"desktop"` or `"console"`) comes when the user
enters or leaves console mode; `page.changed` (`{ route }`) when another page
of the desktop is on screen, by its [route name](#route-names) (`collection`,
`stats`, `settings`, ...). A page another extension adds is
`{ route: "extension" }`: an extension does not learn which other extensions
the user has; its own pages are `ext:<its id>/<page id>`. A page that
[takes the place of one of Heronite's](#taking-the-place-of-a-page) is
named as the page it is (`ext:<its id>/<page id>` for its own extension,
`"extension"` for the others), not as the page it replaces, in
`page.changed` and in `app.info`'s `route` alike. Neither names a game,
so neither needs a library permission. Neither comes for the state Heronite
starts in (`app.info` tells it), and of a quick series only the last one comes
(as for `selection.changed`). Console mode's own screens are not pages:
leaving console mode is a `mode.changed`, and the desktop is then on the
Collection.

`downloads.changed` (`{ state, current, queued }`, with `[permissions.downloads]
observe`) comes when the download queue starts, pauses, empties, gets or
loses a game, or moves on to the next one, and while a game downloads, at
most once a second with its progress. `state` and `current` are as
`downloads.list` gives them, `queued` is how many games the queue has, the
running one included. Of a quick series only the last one comes. See
[The download queue](#the-download-queue).

A game, as `games.get` and `games.query` give it: `key`, `title`, `store`,
`appName`, `steamAppId` (its own, or the one its metadata matched),
`installed`, `favourite`, `status`, `categories`, `platforms`, `rating` (the
user's stars, up to 5 and with decimals: one star is 20 points out of 100, so
`4.5` is 90 and `4.35` is 87; `applyBatch` takes the same), and what the read
scopes add (`playtimeMins`, `lastPlayed`, `notes`, ...).
`installPath` (with `read = ["paths"]`) is where the game lives, as its page
shows it: a remapped executable, else the install folder an import or a
sideload gave, else the store's install folder, else its folder name.

Hidden games: with `read = ["hidden"]` an extension sees the games hidden in
Heroic (flagged `hidden`), whether or not the Collection shows them. Without
it, a hidden game is not there at all: queries, events and calls that name
its key act as if the library had no such game. While hidden games are locked
behind a PIN that was not typed this run, `read = ["hidden"]` sees none of
them either. Hiding or showing a game is a `games.changed` with `"hidden"` in
`changed`. An extension hides and shows games itself with `write = ["hidden"]`
(see [The library's structure](#the-librarys-structure)).

Host calls (the permission each needs is in the table above):
`games.get/query/statuses/categories/smartGroups/sessions/achievements/applyBatch/setAchievements/updateAchievements/addSessions/setArt/addLocal/findByPath/selected`,
`games.createCategory/renameCategory/deleteCategory/createSmartGroup/deleteSmartGroup/createStatus`,
`stats.period`, `http.get/post/request/local`, `files.pick/saveAs/list/stat/readText/readBytes/readJson/writeText/mkdir/findPrograms/space/moveDir/trash`,
`storage.get/set/delete/list` and `storage.game.*`, `settings.get/all/getSecret`,
`secrets.get/set/delete/has`, `data.set/setGame/setMany/publishList/read`, `ext.run`, `store.sync/removeOwned`, `emulators.list`,
`launch.start/stop/install/uninstall/running`, `downloads.list/pause/resume`, `images.palette/render`, `system.hardware`, `assets.list/readText/readBytes`,
`ui.notify`, `ui.copy`, `ui.openSurface`, `ui.confirm/prompt/choose`, `auth.webLogin`, `auth.openBrowser`,
`app.info/capabilities/view/setView/runAction/navigate/openMetadataEditor/openCovers/openGameSettings/removeGame`, `log.info/warn/error/debug`.
A few of them in more detail:

| Call | Arguments | Answer |
| --- | --- | --- |
| `files.readBytes` (or `fs.readBytes`) | `{ handle, rel?, offset?, length? }`: `offset` from 0 to the file's size (default 0), `length` from 1 to 2,097,152 bytes (2 MiB, the default) | `{ bytes, encoding: "base64", size, offset, length, eof }`: `length` bytes of the file from `offset` (fewer at its end), `size` the file's whole size, `eof` once the piece reaches its end. Any file of a folder or file the user granted, of any size, read in pieces: a picture, a database of another program. The path is checked as for `files.readText` (no `..`, no absolute path, no symbolic link, the same errors), a `read` grant is enough and no user action is needed |
| `files.findPrograms` | `{ handle, rel?, depth?, max? }`: `depth` 1 to 8 (default 4), `max` 1 to 1,000 (default 256) | `[{ rel, name, size, depth }]`, installers and redistributables left out |
| `files.space` | `{ handle }` | `{ free, total }`: bytes of the disk the picked folder or file is on (`free`: what the user may still write) |
| `games.addLocal` | `{ title, exePath, workDir?, args?, platform?, coverPath?, handleId }` | `{ key }`. `exePath` and `workDir` are relative to the handle and must exist inside it; `workDir` must be a folder |
| `games.findByPath` | `{ handle, rel? }` (needs `read = ["games"]`) | the keys of the games whose executable or install folder is that path or inside it; hidden games only with `read = ["hidden"]` |
| `games.achievements` (or `library.achievements`) | `{ key, source? }` with `read = ["games"]` | `[{ id, name, unlocked, unlockedAt, source, progress? }]` from the last saved list. See [Reading achievement lists](#reading-achievement-lists). |
| `games.setAchievements` (or `library.setAchievements`) | `{ key, achievements, label? }`, or `{ games: [{ key, achievements }], label? }` for up to 200 games (needs `write = ["achievements"]`, no user action) | `{ total, unlocked }`, or `{ games: [{ key, total, unlocked }] }`. See [Achievements a game has no source for](#achievements-a-game-has-no-source-for) |
| `games.updateAchievements` (or `library.updateAchievements`) | `{ key, achievements: [{ id, unlocked?, unlockedAt?, progress? }] }`, up to 200 (needs `write = ["unlocks"]`, no user action) | `{ unlocked, announced }`. See [A live source of achievements](#a-live-source-of-achievements) |
| `games.addSessions` (or `library.addSessions`) | `{ games: [{ key, sessions?, playtimeMins?, lastPlayed?, added? }], label? }` for up to 200 games (needs `write = ["playtime"]`, no user action) | `{ games: [{ key, added, skipped, playtimeMins }] }`. See [A game's play history](#a-games-play-history) |
| `games.setArt` (or `library.setArt`) | `{ games: [{ key, cover?, coverSquare?, coverWide?, hero?, logo? }], label? }` for up to 100 games, each picture `{ handle, rel }` or `null` (needs `write = ["art"]`, no user action) | `{ games: [{ key, set, removed, skipped: [{ kind, why }] }] }`. See [A game's pictures](#a-games-pictures) |
| `games.applyBatch` (or `library.applyBatch`) | `{ changes: [{ gameKey, status?, addCategories?, removeCategories?, favourite?, rating?, notes?, metadata?, hidden? }], label? }` (each part needs its `write` scope, no user action; `hidden` needs `read = ["hidden"]` too and is refused while the hidden games are locked) | the undo entry it made. What `metadata` may hold: [Details an extension may write](#details-an-extension-may-write) |
| `games.createCategory`, `games.renameCategory`, `games.deleteCategory`, `games.createSmartGroup`, `games.deleteSmartGroup`, `games.createStatus` (or `library.*`) | see [The library's structure](#the-librarys-structure) (`write = ["structure"]`, `createCategory` also `write = ["categories"]`; renaming and deleting a category need a user action) | `{ name }`, `{ name }`, `true`/`false`, `{ id }`, `true`/`false`, `{ id, name }` |
| `games.selected` (or `library.selected`) | none (needs `read = ["games"]`) | `{ keys }`: the games selected in the Collection now, the ones picked together when there are several, else the one in focus (in console mode, the one the focus is on); `[]` when none is. Hidden games are left out without `read = ["hidden"]`, as `selection.changed` leaves them out. For a command that acts on "the selected game" |
| `ui.copy` | `{ text, label? }` (no permission, a user action) | `true` once Heronite put `text` on the system's clipboard and said so in its toast ("Copied", or "<label> copied"). See [Telling the user](#telling-the-user) |
| `app.capabilities` | none | [Supported host features](desktop-api.md#discover-what-a-build-supports), the same JSON as `heronite-rs ext capabilities` |
| `app.view` | `[permissions.ui] desktop` | [Library presentation](desktop-api.md#control-the-library-from-javascript), excluding the search text and hidden-game settings |
| `app.setView` | `[permissions.ui] desktop`, user action | Apply one library preset, changing only the fields you supply |
| `app.runAction` | `[permissions.ui] desktop`, user action | Pass `{ id }` from `desktopActions` to run a native action |
| `app.info` | none (no permission, no user action) | `{ version, language, mode, scheme, os, route }`: Heronite's version (`"2.3.0"`), the interface language (`"en"`, `"pt-BR"`), `"desktop"` or `"console"`, `"dark"` or `"light"` (what the theme is drawn in now), `"linux"` or `"windows"`, and the route of the desktop page on screen as `page.changed` names it (`null` in console mode). Nothing in it names the user or the computer |
| `http.request` | `{ url, method?, headers?, body?, responseType?, sessionId?, timeoutMs?, redirect? }` (`http.get` / `http.post` / `http.local` take the same, `get` and `post` without `method`) | `{ status, headers, body, encoding, url }`. `redirect` is `"follow"` (the default: up to 5, each target checked like the first address) or `"manual"`: the first response is the answer, a 3xx too, with its `location` header as the server wrote it (`com.example.app://redirect/?code=...` included) and nothing sent to the target. Hosts, rate, budgets, forbidden headers and sealed cookies apply as ever: the `Set-Cookie` of a 3xx still goes to the session, never to the script |
| `system.hardware` | none (needs `[permissions.system] hardware = true`) | `{ os: { family, name, version }, cpu: { name, threads }, memoryBytes, gpus: [{ vendor, name, vramBytes }] }`, what Settings → About shows, or `null` when Heronite cannot tell. `family` is `linux` or `windows`; `memoryBytes` is what the system can use (a little less than what is installed); a card's `vramBytes` is `null` unless its driver tells it, and an integrated card's is only what the firmware set aside. On Linux a card's `name` is its chip's in the PCI database, which may list every card made of it (`Radeon RX 470/480/570/570X/580/580X/590`; the chip's codename before it is left out). Nothing in it names the user or the computer |
| `launch.install` | `{ key }` (needs `[permissions.launch] control`, and a user action) | `true` once Heronite started what Install on the game's page starts, for this very game: its store's install dialog (where to install it), Steam's own install window, the manual install, the store client that installs it, the download queue, or the message that says why it cannot be installed ("… cannot be started from Heronite"). The user decides there: the extension cannot choose the folder, skip the dialog or confirm for the user. A store extension's download, which Install queues at once, is asked first ("<extension> asks to download …", Download or Cancel). `true` does not mean installed: `game.installed` tells that. Refused for a game that is installed ("Hades is already installed"), one that starts or runs, one hidden to the extension, and a hidden game while the Collection does not show hidden games |
| `launch.uninstall` | `{ key }` (needs `[permissions.launch] control`, and a user action) | `true` once Heronite opened the Uninstall of the game's menu: its own confirmation, with its options (the game's files, its Wine prefix, its settings and log), or the one that offers to open the store's client or Steam, which uninstall it there. The user confirms or cancels it; nothing is deleted without that. Refused for a game that is not installed ("Hades is not installed"), one whose menu has no Uninstall ("… has no Uninstall in Heronite"), one hidden to the extension, and a hidden game while the Collection does not show hidden games |
| `app.removeGame` | `{ key }` (needs `[permissions.library] remove`, and a user action) | `true` once Heronite opened "Remove from Collection" for the game, as its menu opens it. See [The library's structure](#the-librarys-structure) |
| `launch.running` | none (needs `[permissions.launch] observe`, no user action) | `{ keys }`: the games running now, those `game.started` told and `game.stopped` did not yet, also for an extension started after them. Hidden games are left out without `read = ["hidden"]`, as the events leave them out |

| `emulators.list` | none (needs `read = ["emulators"]`) | `[{ id, name, definitionId, profiles: [{ id, name, platformId, platformName, extensions }] }]`: the emulators the user has (those Heronite found installed and those added by hand on the Emulators page, not every emulator Heronite knows of), each with its profiles, one system each. `definitionId` is the catalog's emulator (`retroarch`, `pcsx2`, `custom` for one added by hand); `platformId` is one of the app's platform ids (`nintendo_super_nes`), `null` for a profile for no system in particular; `extensions` are the file types the profile opens (`["sfc", "smc"]`). Nothing in it says where an emulator, a core or a game is, nor names the user or the computer |

`[permissions.system] hardware` is new in the Heronite release after 2.1;
older ones refuse the key, as they refuse any key they do not know. An
extension that should also run there ships without it, calls
`system.hardware` in a `try` (refused there, the call throws) and does
without the answer; a later version adds the permission once that release
is out.

`read = ["emulators"]` and `emulators.list` are new in the Heronite release
after 2.2, and so is the `emulator` launch of `store.sync` as described
under [Store extensions](#store-extensions). An older release refuses the
unknown scope in the manifest (the extension does not install), so an
extension that should also run there ships without it, calls
`emulators.list` in a `try` (refused there, the call throws) and lets the
user type the emulator's id instead, or lists the games with `none` until a
later version adds the scope.

`app.info`, `games.selected`, the `mode.changed` and `page.changed` events
and the `game:<key>` route are new in the Heronite release after 2.2. On an
older one an unknown call throws (call `app.info` and `games.selected` in a
`try` and do without the answer), `app.navigate({ route: "game:<key>" })`
opens nothing and answers as if it had, and the two events are accepted in
`[activation] on` (any `event:<name>` is) but never come.

`launch.install`, `launch.uninstall` and `launch.running` are new in the
Heronite release after 2.2. On an older one an unknown call throws: call
them in a `try`, and when `launch.install` or `launch.uninstall` throws,
fall back to the game's page (`app.navigate({ route: "game:<key>" })`) so
the user presses Install or Uninstall there. That route is as new as the
calls, so where the calls throw it opens nothing either: say in a toast
which game to install or uninstall too. Without `launch.running`, follow
`game.started` and `game.stopped`.

`redirect` (of the http calls and the `http` effect) and a store game's
`lastPlayed` are new in the Heronite release after 2.2. Older ones ignore
an argument or an entry key they do not know (only the manifest's keys are
refused): there `redirect: "manual"` follows the redirect as before, so one
to an address that is not an allowed host fails with "redirect refused",
which an extension can catch to ask the user to update; `lastPlayed` is
not written.

`write = ["achievements"]` and `games.setAchievements` are new in the
Heronite release after 2.2. An older release refuses the unknown scope in
the manifest, so the extension does not install there: an extension that
should also run on it ships a version without the scope (and without the
import) until that release is out.

`[permissions.background] playing`, `write = ["unlocks"]` and
`games.updateAchievements` are new in the Heronite release after 2.2. An
older release refuses the unknown key and the unknown scope in the
manifest, so the extension does not install there: ship a version without
them (the import only) until that release is out.

`write = ["playtime"]` and `games.addSessions` are new in the Heronite
release after 2.2, and so are the `metadata` fields `criticScore`,
`websites` and `ageRatings` of `games.applyBatch`. An older release refuses
the unknown scope in the manifest, so the extension does not install there
(ship a version without the scope and the import until that release is
out). The new `metadata` fields need no new scope, but an older release
fails the whole `applyBatch` with "metadata.<field> cannot be written" and
writes nothing of it: an extension that should also run there catches that
error and calls `applyBatch` again without those fields.

`write = ["art"]`, `games.setArt` and `files.readBytes` are new in the
Heronite release after 2.2. An older release refuses the unknown scope in
the manifest, so the extension does not install there: ship a version
without the scope (and without the pictures) until that release is out.
`files.readBytes` needs no new permission, but an older release does not
know the call and throws: call it in a `try` and read the file with
`files.readText` there when it is text.

`write = ["hidden"]`, `[permissions.library] remove`, the calls of [The
library's structure](#the-librarys-structure) (`games.createCategory`,
`renameCategory`, `deleteCategory`, `createSmartGroup`, `deleteSmartGroup`,
`createStatus`) and `app.removeGame` are new in the Heronite release after
2.2. An older release refuses the unknown scope and the unknown key in the
manifest, so the extension does not install there: ship a version without
them until that release is out. `games.createCategory` needs no new scope
(`write = ["categories"]` allows it), but an older release does not know it
and throws: call it in a `try` and, when it throws, put the first game in the
category with `games.applyBatch` (`addCategories`), which makes it there too.
An extension that keeps `write = ["structure"]` out of a version for older
releases tells the user in a toast what to do in Manage categories or Manage
statuses instead. An older release
ignores a change's `hidden` in `games.applyBatch` (it writes the rest of the
change), so read `hidden` back with `games.get` before telling the user a
game is hidden.

Calls that open something or act for the user (`ui.openSurface`,
`ui.confirm`, `ui.prompt`, `ui.choose`, `ui.copy`, `files.pick`, `files.saveAs`,
`launch.start`, `launch.stop`, `launch.install`, `launch.uninstall`,
`games.renameCategory`, `games.deleteCategory`, `app.*` except `app.info`, `app.capabilities` and `app.view`,
`auth.*`) only work while answering something the user did (a click, a
command).

### The download queue

With `[permissions.downloads]` an extension sees Heronite's download queue
(the installs and updates of Epic Games, GOG, Amazon Games, itch.io and
store extensions) and may pause and resume it: its own Downloads page, the
progress somewhere else, or no downloads while a game runs.

```toml
[permissions.downloads]
observe = true   # downloads.list and the downloads.changed event
control = true   # downloads.pause and downloads.resume (needs observe = true)
```

The installer shows "Sees what Heronite is downloading and installing, and
how far it is" and "Pauses and resumes downloads", both low lines without
the "Sensitive access" mark. `control` without `observe` is refused. Both
may be listed in `[permissions.optional]` (`"downloads.observe"`,
`"downloads.control"`), asked when first used, and an update that starts
asking for one waits for the user.

| Call | Arguments | Answer |
| --- | --- | --- |
| `downloads.list` | none (needs `observe`, no user action) | `{ state, current, queue, finished, ownPause }`, below |
| `downloads.pause` | none (needs `control`, no user action) | `true` once Heronite was asked to pause the queue; `false`, and nothing done, when nothing runs or waits, or it is paused already |
| `downloads.resume` | none (needs `control`, no user action) | `true` once Heronite was asked to resume the queue this extension paused; `false`, and nothing done, when it is not paused, or the pause is not this extension's own |

```json
{
  "state": "running",
  "current": { "key": "legendary_Calluna", "kind": "install", "title": "Control", "percent": 42.5, "downloadedBytes": 1342177280, "speedBytes": 5693767, "etaSecs": 500 },
  "queue": [
    { "key": "legendary_Calluna", "kind": "install", "title": "Control", "addedAt": "2026-12-18T10:02:11Z" },
    { "key": "gog_1207658924", "kind": "update", "title": "The Witcher 3", "addedAt": "2026-12-18T10:05:40Z" }
  ],
  "finished": [
    { "key": "gog_1423049311", "kind": "install", "title": "Disco Elysium", "status": "error", "endedAt": "2026-12-18T09:40:02Z", "error": "Not enough free space" }
  ],
  "ownPause": false
}
```

- `state` is `idle` (nothing to do), `running` or `paused` (by the user,
  an extension, or a lost connection). `ownPause` is `true` while the
  pause is this extension's own `downloads.pause`.
- `current` is the first game of the queue, the one that downloads, or the
  one that waits first while the queue is paused; `null` when the queue is
  empty. `percent` is 0 to 100. `downloadedBytes` is what this run of it
  downloaded; `speedBytes` is bytes a second, 0 while the queue does not
  run; `etaSecs` is `null` when unknown or while the queue does not run.
  Before its first report the numbers are 0.
- `queue` is every game of the queue in its order, the running one first.
  `kind` is `install` or `update`; `addedAt` is when it was queued.
- `finished` is the history, newest first, at most 20. `status` is `done`,
  `error`, `aborted` (stopped by the user) or, rarely, `paused` (left so by
  an older queue file) or `unknown`. `error` comes only with `error`: the
  first line of what went wrong, at most 200 characters, without the query
  of any address in it.
- `key` is the game's library key, as `games.get` takes it.
- `title` comes only with `[permissions.library] read = ["games"]`
  (approved, when it is optional); without it the items have no title.
- A hidden game is not there without `read = ["hidden"]` (and while the
  hidden games are locked behind the PIN): it is left out of `queue` and
  `finished`, and `current` is `null` while it downloads (`state` still
  says `running`). The event's `queued` does not count it either.

**What the user sees.** A pause or a resume of an extension that changes
the queue shows a toast: "<Extension> paused downloads", "<Extension>
resumed downloads". A pause stops the running download as the Pause
button does; some stores then start that game's download again from its
beginning. So `downloads.pause` and `downloads.resume` together are
limited to 6 calls a minute for each extension; a call over that is
refused ("downloads.pause and downloads.resume are limited to 6 calls a
minute: try again later").

**A pause holds for this run only.** It is not the user's pause, which
Heronite keeps after a restart: the next start runs the queue, in safe
mode too. While the queue waits for an extension, Heronite remembers which
one paused it; when the user pauses or resumes it, or anything resumes it,
the pause is no longer the extension's. When that extension is turned
off, removed or stopped after errors while its pause still holds, the
queue resumes and a toast says so ("<Extension> no longer runs: downloads
resumed"). `downloads.resume` ends only a pause of this extension's own:
the user's pause, another extension's and the one for a lost connection
are not an extension's to end, and the call answers `false` for them.
`downloads.list` says which it is with `ownPause`.

An extension cannot queue, cancel, remove or reorder downloads, nor change
where a game installs. To install a game, `launch.install` opens Heronite's
own Install for it (see the calls above).

A Downloads page of its own, in place of Heronite's, that polls the queue
every two seconds while it is on screen:

```toml
[[contributes.nav_pages]]
id = "downloads"
label = "Downloads"
icon = "download"
surface = "downloads"
replaces = "downloads"

[permissions.library]
read = ["games"]

[permissions.downloads]
observe = true
```

```js
export async function onSurface({ surface }, ctx) {
  const { state, current, queue } = await ctx.call("downloads.list");
  const body = current
    ? [
        { type: "text", text: `${current.title} (${state})` },
        { type: "progress", value: current.percent / 100 },
        { type: "text", text: `${queue.length - 1} waiting` },
      ]
    : [{ type: "empty", title: "Nothing to download" }];
  return {
    surface: { kind: "page", title: "Downloads", body },
    effects: [{ effect: "schedule", delay_ms: 2000, action: "refresh" }],
  };
}
```

No downloads while a game runs, resuming only a pause of its own:

```toml
[activation]
on = ["event:game.started", "event:game.stopped"]

[permissions.launch]
observe = true

[permissions.downloads]
observe = true
control = true
```

```js
export async function onEvent({ name }, ctx) {
  if (name === "game.started") {
    await ctx.call("downloads.pause");
  } else if (name === "game.stopped") {
    const { keys } = await ctx.call("launch.running");
    if (keys.length === 0) await ctx.call("downloads.resume");   // only its own pause is resumed
  }
}
```

`[permissions.downloads]`, its calls and `downloads.changed` are new in
the Heronite release after 2.2. An older release refuses the unknown table
in the manifest (the extension does not install there), so an extension
that should also install there ships without it until that release is out.

### Asking the user a quick question

A yes or no, a line of text or a choice from a list needs no surface:

```js
const ok = await ctx.call("ui.confirm", { title: "Remove 12 tags?", message: "This cannot be undone.", confirm: "Remove", cancel: "Keep", danger: true });   // true | false
const name = await ctx.call("ui.prompt", { title: "New collection", label: "Name", value: "Backlog", placeholder: "A name" });                           // string | null
const id = await ctx.call("ui.choose", { title: "Move to", message: "...", items: [{ id: "a", label: "Arcade", description: "12 games" }, ...] });        // id | null
```

Heronite draws the question as one of its own dialogs, with the extension's
name on it (as on a surface), and the call waits for the answer. No
permission is needed, but, like `ui.openSurface`, only while answering
something the user did. Enter answers (the highlighted item of a list), Esc
cancels, ↑ and ↓ move in a list; the text field of `ui.prompt` has the focus
when it opens.

| Call | Takes | Answers |
| --- | --- | --- |
| `ui.confirm` | `title`, `message?`, `confirm?`, `cancel?` (the buttons' labels), `danger?` (draws the confirm button as a destructive one) | `true`, or `false` when cancelled or closed |
| `ui.prompt` | `title`, `message?`, `label?`, `value?` (the text it starts with), `placeholder?`, `confirm?`, `cancel?` | the text (`""` when the field was left empty), or `null` when cancelled |
| `ui.choose` | `title`, `message?`, `items` (`[{ id, label, description? }]`), `cancel?` | the chosen item's `id`, or `null` when cancelled |

`title` is at most 120 characters, `message` 4,000 (it may hold line
breaks), the button labels and `label` 64, `placeholder` 120, `value` 4,000
on one line; `ui.choose` takes 1 to 50 items with different ids, an `id` of
at most 64 characters, a `label` of 120 and a `description` of 240. The
answer of `ui.prompt` is one line of at most 4,000 characters. A text with
control or invisible characters is refused, as a frame with one is, and so
is a call that breaks a limit, with a message that says which.

An extension asks one question at a time: another one while the first is
open is refused ("another question of this extension is open"). If the
extension is turned off, stopped or removed while its question is open, the
dialog closes, and the call fails as every pending call of a stopped
extension does. The time the user takes
to answer is not counted in the handler's limits (see [Limits](#limits)).
In console mode, the user can answer with the controller or with Enter and
Esc. In `ui.prompt`, the on-screen keys and a physical keyboard both edit
the same text.

`ui.notify` may give the toast one button: `{ message, title?, tone?,
action: { label, command, args? } }`. A click runs `command` as its palette
entry runs it, as something the user did (so it may open a surface or ask a
question), with `args` as `onCommand`'s `args`. `command` must be the `id` of
one of the extension's own `[[contributes.commands]]`, else the call is
refused; `label` is at most 40 characters and `args` at most 2,048 bytes of
JSON. Such a toast stays 10 seconds. The button is drawn on the desktop only
(console mode shows the toast's text), and it is clicked with the pointer:
no key reaches it. The notification rate limit applies as to any toast.

`ui.confirm`, `ui.prompt`, `ui.choose` and `ui.notify`'s `action` are new in
the Heronite release after 2.2. On an older one the three calls are unknown
and throw: call them in a `try` and, when they throw, ask with a surface
instead (`ui.openSurface` with a small `dialog`). An older release ignores
`action`: the toast is only its text, so do not make the button the only way
to reach what it runs.

### Telling the user

**Copying.** `ui.copy` puts a text on the system's clipboard, for the user
to paste elsewhere (a link, a code, a line of a log):

```js
await ctx.call("ui.copy", { text: "Heronite copy test 42", label: "Test line" });   // true
```

Heronite says so in its usual toast: "Test line copied", or "Copied"
without a `label`. `text` is any text of at most 100,000 characters, line
breaks (`\n`, `\r`) and tabs included, but no other control character (a
NUL, an escape); `label` is at most 40 characters on one line, checked as a
HUI text. No permission is needed, but, like `ui.openSurface`, only while
answering something the user did: an extension never replaces what is on
the clipboard on its own. It works the same in console mode, where the
system has a clipboard. There is no call to **read** the clipboard, and
there will not be one: what the user copied elsewhere (a password, a
message) is not an extension's to see.

**System notifications.** A toast shows only in Heronite's window. With
`[permissions.ui] notifications = true` (the installer shows "Shows
system notifications", a low line), `ui.notify` with `system: true` also
shows a notification of the system's, for news the user should see while
they are in another window (a background check that found something):

```js
await ctx.call("ui.notify", { title: "News", message: "A system notification from an extension", system: true });   // true
```

It is headed by the extension's name ("Capability Small: News", or the name
alone without a `title`), so it never passes for one of Heronite's or of
another app; its text is the toast's (one line, cleaned, at most 500
characters). It shows only while Heronite's window is not the one in front
(another window has the focus, or Heronite is in the tray): in front, the
toast is enough. No user action is needed, which is why it has a
permission and a rate of its own: at most one every 30 seconds for each
extension, on top of the toast's own limit. One asked for sooner shows as
the toast only, and the call still answers `true`. `system: true` without
the permission is refused ("system: true needs [permissions.ui]
notifications = true in the manifest"), never quietly turned into a toast.
The system notification has no button: an `action` is drawn on the toast
only.

`ui.copy`, `system: true` and `[permissions.ui] notifications` are new in
the Heronite release after 2.2. On an older one `ui.copy` is unknown and
throws (call it in a `try` and show the text in a surface the user can
select it from); an older release refuses the unknown `notifications` key
in the manifest, so an extension that should also install there ships
without it (and without `system: true`) until that release is out; an
older release ignores `system: true` and shows the toast only.

### Details an extension may write

`games.applyBatch` with `write = ["metadata"]` writes a game's details, the
ones its Details tab (the game's settings) and Fetch metadata set. A change's
`metadata` holds any of these fields; `games.get` gives them back in
`metadata` under the same names, as they were written (so a value read back
and written again changes nothing). `null` clears a field; so does an empty
text or list.

| Field | Shape |
| --- | --- |
| `title` | a text: the name shown |
| `sortName` | a text: the name the A–Z order uses |
| `description` | a text, line breaks allowed. It shows with the formatting of the Details tab: `**bold**`, `*italic*`, `<u>underline</u>`, `~~strikethrough~~`, `# heading` and `- list`. A description from a [metadata source](metadata.md) can also be a text-only HTML fragment. Preserve its markup when writing it back. |
| `releaseDate` | a text (`"2023-11-04"`) |
| `series` | a text |
| `developers`, `publishers`, `genres`, `themes`, `gameModes`, `platforms`, `features` | a list of names |
| `criticScore` | the score shown as "Score": a number from 0 to 100, rounded to a whole one as the Details tab rounds it (`87.4` is `87`) |
| `websites` | the game's links: a list of up to 20 `https://` or `http://` addresses, each once, without a user name or password (at most 2,048 characters each). Heronite names a link by its site |
| `ageRatings` | a list of `{ system, rating, descriptors? }`, one per board. `system` is one of `esrb`, `pegi`, `usk`, `classind`, `acb`, `cero`, `grac`, `steam`; `rating` is one the board gives: ESRB `EC`, `E`, `E10+`, `T`, `M`, `AO`, `RP`; PEGI `3`, `7`, `12`, `16`, `18`; USK `0`, `6`, `12`, `16`, `18`; ClassInd `L`, `10`, `12`, `14`, `16`, `18`; CERO `A` to `D`, `Z`; ACB `G`, `PG`, `M`, `MA15+`, `R18+`, `X18+`, `RC`; GRAC `ALL`, `12`, `15`, `18`, `19`; Steam an age from 1 to 21. It is written as Heronite keeps it (`"e10"` is `"E10+"`, `12` is `"12"`); a rating a board does not give is refused with the ones it does. `descriptors` (the reasons: `"Violence"`) is a list of up to 20 texts of at most 120 characters |

The texts of `websites` and `descriptors` are checked as a surface's are:
control or invisible characters are refused. Anything else in `metadata`
(the pictures, which [`games.setArt`](#a-games-pictures) gives, whether a game is hidden, which a change's own `hidden` sets, what runs it) fails the whole call
with "metadata.<field> cannot be written", and nothing of the call is
written. A value of the wrong shape fails it the same way, saying which
field and why (`metadata.ageRatings: PEGI has no rating "13" (it has 3, 7,
12, 16, 18)`). Each call is one entry of the extension's undo history,
which puts back what each field held before.

### Reading achievement lists

`games.achievements({ key })` returns the game's default list. Pass
`source: "local"` to inspect game files or
`source: "imported"` for an extension's list even when a store takes
precedence. Other selectors are `"steam"`, `"gog"`, `"epic"`,
`"retroachievements"`, `"rpcs3"`, `"shadps4"` and `"xenia"`.
`"primary"` is the default. Each record names its actual source.

The call reads Heronite's saved copy. It does not trigger a scan, contact a
store or give the extension access to paths, save files or account settings.
An absent or disabled source and a hidden game the extension cannot read
return an empty array. Unknown selectors cause an error.

`progress`, when present, is `[current, maximum]` as in
`games.setAchievements`. A locked secret has an empty name and no progress.
`unlockedAt` is an RFC 3339 timestamp or `null` when unknown.

With `read = ["games"]`, an extension can compare two lists for a game
without requesting permission to read local paths.

```js
const local = await ctx.call("games.achievements", { key, source: "local" })
const imported = await ctx.call("games.achievements", { key, source: "imported" })
const count = list => list.filter(a => a.unlocked).length
return { local: count(local), imported: count(imported) }
```

### Achievements a game has no source for

Heronite reads a game's achievements from its store, RetroAchievements, its
own files or its emulator. An extension can bring them for a game none of
those knows: from a program the user moves from, or a site that tracks them.

```toml
[permissions.library]
read = ["games"]
write = ["achievements"]
```

```js
const answer = await ctx.call("games.setAchievements", {
  key,
  achievements: [
    { id: "first-blood", name: "First blood", description: "Win a fight", unlocked: true, unlockedAt: "2024-03-02T20:15:00Z" },
    { id: "pacifist", name: "Pacifist", description: "Finish without a fight", unlocked: false, hidden: true },
    { id: "collector", name: "Collector", unlocked: false, progress: { current: 64, max: 100 }, rarity: 12.5 },
  ],
});   // { total: 3, unlocked: 1 }
```

The list replaces everything this extension gave that game before; an
empty list removes it. Each achievement has:

| Key | |
| --- | --- |
| `id` | required, at most 128 characters, once in the list |
| `name` | required, at most 120 characters, one line |
| `description` | at most 500 characters |
| `unlocked` | `true` or `false` (the default) |
| `unlockedAt` | when it was unlocked (RFC 3339), only with `unlocked: true`; more than a day in the future is refused |
| `hidden` | a secret achievement: its name and description stay hidden until it is unlocked (when the user hides secrets) |
| `progress` | `{ current, max }` in whole numbers, `max` at least 1 and `current` at most `max` |
| `rarity` | the share of players that have it, from 0 to 100 |
| `grade` | `platinum`, `gold`, `silver` or `bronze` |
| `kind` | `progression`, `winCondition` or `missable` |

A game takes at most 2,000 achievements, and a call at most 200 games. The
texts are checked as a surface's are: control or invisible characters are
refused. Keys this table does not list are ignored, so a newer key does no
harm on an older release. Anything malformed fails the whole call with
`achievement "<id>": <why>` (`game "<key>": achievement "<id>": <why>` in a
list of games) and changes nothing; so does a game the extension may not
see. There are no pictures yet: an imported achievement is drawn with
Heronite's own badge.

**Which list is shown.** Heronite keeps an extension's list separately,
under **Imported**, with the name of the extension. The Collection,
notifications and the default `games.achievements` call use the game's own
achievements when available. Otherwise the imported list is the default.
The achievements dialog can show either list in its own tab. Heronite
never sends imported achievements to a store and a refresh leaves them
alone. One extension's achievements per
game: when another extension already imported a game's achievements, the
call is refused ("… already has achievements imported by <name>") and
nothing of it is written, so two extensions never overwrite each other; an
extension replaces only its own.

**No notifications.** An import is history: it raises no
`achievement.unlocked`, no notification, no notice over a game and no
event of its own, however many unlocks it holds. The unlocks show on the
game's page and its Timeline days at their dates. To unlock achievements as
they happen, with a notice, see [A live source of
achievements](#a-live-source-of-achievements).

**What the user sees and how it goes away.** The game's Achievements
section shows them with an "Imported · <extension>" chip and a "Remove…"
link beside its update time, which asks before it removes them; "View all"
says who imported them and has "Remove these achievements…" too. Each call
is one entry of the extension's undo history (Settings → Extensions → the
extension → UI & Activity, with `label`, else "Imported achievements", as
its name), and undoing it gives each game what the extension had imported
there before. The achievements are the user's library data: they are kept
in Heronite's own achievements store with the game, not in the extension's
data, and stay when the extension is turned off, removed, or Heronite starts
in safe mode.

**Many games.** The call needs no user action, so an import runs from one
command. Give the games in lists of up to 200 (`{ games: [...] }`): each call
is a single entry in the undo history, which keeps an extension's last five,
while a call per game would leave only the last five games undoable. Host
calls are not counted in a turn, but the work between them is, and a command
has 30 seconds in all: build each list in a turn of its own and let the next
one wait with `await new Promise((r) => setTimeout(r, 0))`, keep each call
well under the 8 MB of text a call may hold, and say how far it got in a
toast.

```js
for (let i = 0; i < games.length; i += 200) {
  const chunk = games.slice(i, i + 200).map((g) => ({ key: g.key, achievements: toAchievements(g) }));
  await ctx.call("games.setAchievements", { games: chunk, label: "From the tracker" });
  await new Promise((r) => setTimeout(r, 0));
}
```

### A live source of achievements

An import is history. An extension can also follow a game while it is
played, and unlock its achievements as they happen, with Heronite's own
notice: for a tracker site that knows the game, or a tool that writes
what the game unlocked.

```toml
[activation]
on = ["event:game.started"]

[permissions.network]
hosts = ["tracker.example.org"]

[permissions.launch]
observe = true

[permissions.background]
playing = "30s"

[permissions.library]
read = ["games"]
write = ["achievements", "unlocks"]
```

```js
const TRACKER = "https://tracker.example.org/api";

// The tracker's game for a Heronite game, or null.
async function trackerGame(key, ctx) {
  const game = await ctx.call("games.get", { key });
  return game?.steamAppId ?? null;
}

// The whole set, imported once: it is what the unlocks change later.
async function importSet(key, ctx) {
  const id = await trackerGame(key, ctx);
  if (!id) return;
  const res = await ctx.call("http.get", { url: `${TRACKER}/games/${id}/achievements` });
  const list = JSON.parse(res.body);
  await ctx.call("games.setAchievements", {
    key,
    achievements: list.map((a) => ({ id: a.id, name: a.name, description: a.text, unlocked: a.done, unlockedAt: a.doneAt ?? undefined })),
  });
}

export async function onEvent({ name, payload }, ctx) {
  if (name === "game.started") await importSet(payload.key, ctx);
}

export async function backgroundTick(payload, ctx) {
  if (payload?.reason !== "playing") return;
  for (const key of payload.playing) {
    const id = await trackerGame(key, ctx);
    if (!id) continue;
    const res = await ctx.call("http.get", { url: `${TRACKER}/games/${id}/unlocked?since=10m` });
    const achievements = JSON.parse(res.body).map((a) => ({ id: a.id, unlocked: true, unlockedAt: a.doneAt }));
    if (achievements.length === 0) continue;
    try {
      await ctx.call("games.updateAchievements", { key, achievements });   // { unlocked: 1, announced: 1 }
    } catch (e) {
      await ctx.call("log.warn", { message: String(e) });   // an id it did not import: import again next start
    }
  }
}
```

**The tick while a game runs.** With `playing` in `[permissions.background]`,
Heronite calls `backgroundTick({ reason: "playing", playing: [...] })` every
`playing` (10 seconds to 10 minutes) while at least one game runs: the
first one an interval after the first game started, none while no game
runs. `playing` names the games running now that the extension may see
(hidden games only with `read = ["hidden"]`, as `launch.running` gives
them); while only games it may not see run, it is not called. A tick is
skipped while the extension's last one still runs. The scheduled tick
(`every`) goes on as before, with no payload, so tell the two apart by
`reason`. `playing` needs `[permissions.launch] observe`, and `every` is
not needed with it. The installer says "Runs every 30 seconds while you
play", ranked as `while_playing` is; like that one it may be optional
(`background.playing` in `[permissions.optional]`), and an update that
adds it or makes it more often waits for the user.

**Unlocking.** `games.updateAchievements` (needs `write = ["unlocks"]`,
which needs `"achievements"`; no user action) changes the achievements of
the set this extension imported for the game. Each entry names an `id` of
that set, at most 200 of them:

| Key | |
| --- | --- |
| `id` | required, an achievement this extension imported for the game |
| `unlocked` | `true` unlocks it; `false` says it is still locked, and is refused for one that is unlocked ("… is unlocked already: an unlock is not taken back") |
| `unlockedAt` | when it was unlocked (RFC 3339), only with `unlocked: true`; the default is now, and more than a day in the future is refused |
| `progress` | `{ current, max }`, as in the import, in place of what it had |

An entry needs `unlocked` or `progress`. Unlocking an achievement that is
unlocked changes nothing. Anything malformed, an id the set does not have,
a game whose imported set is another extension's or that has none, and a
game the extension may not see fail the whole call and change nothing.
The answer is `{ unlocked, announced }`: how many went from locked to
unlocked, and how many of those were announced.

**What the user sees.** An achievement this call unlocks is announced as
Heronite announces an unlock it found itself, when the game runs now and
the imported set is what the game shows (its own sources have none, so
`games.achievements` answers the imported ones): the desktop notification
and the notice over the game, each as the user chose in Settings →
Achievements, and `achievement.unlocked` for the other extensions (never
for this one). Otherwise it is recorded without any notice, as an import
is. At most 10 unlocks a minute are announced for an extension; past that
they are still recorded, without a notice. The game's Achievements section
shows the change at once.

**No undo entry.** A live unlock is not an entry of the extension's undo
history: an entry each would push the imports out of its last five. The
user removes the imported achievements with "Remove…" in the game's
Achievements section, as always, and `games.setAchievements` replaces the
set.

**The cost.** While a game runs, the extension's process runs too: with
ticks less than a minute apart it is never idle long enough to be stopped.
Keep the tick light: one request a game, the work in small turns, and a
`playing` no shorter than the tracker needs.

### A game's play history

A library is also the hours played and when. An extension that brings a
library over from another program, or from a site that tracks what the user
plays, writes it with `games.addSessions`:

```toml
[permissions.library]
read = ["games"]
write = ["playtime"]
```

```js
const answer = await ctx.call("games.addSessions", {
  games: [
    { key, sessions: [{ startedAt: "2023-11-04T19:02:00Z", durationSecs: 5400 }, { startedAt: "2023-11-05T20:10:00Z", durationSecs: 2700 }], added: "2023-01-15T12:00:00Z" },
    { key: other, playtimeMins: 7260, lastPlayed: "2024-06-01T21:00:00Z" },   // a total, with no sessions known
  ],
  label: "From my old library",
});   // { games: [{ key, added: 2, skipped: 0, playtimeMins: 135 }, { key: other, added: 0, skipped: 0, playtimeMins: 7260 }] }
```

Each game gives any of:

| Key | |
| --- | --- |
| `sessions` | past play sessions: `startedAt` (RFC 3339) and `durationSecs`, a whole number from 1 to 604,800 (7 days). Two sessions of a game that overlap are refused, and so is one that starts or ends more than a day in the future |
| `playtimeMins` | the time played in all, in whole minutes (at most 10,000,000), of which `sessions` are the part known |
| `lastPlayed` | when it was last played (RFC 3339), not in the future |
| `added` | when it joined the user's library (RFC 3339), not in the future |

**Sessions.** They go to the game's play history as Heronite's imports of
other programs add theirs: the game's page, Statistics, the Timeline and
`games.sessions` show them, and the session list in the game's settings
marks them "Imported by an extension". A session the game has already is skipped and
counted in `skipped`: one this extension gave before with the same start,
or one Heronite (or another import) recorded that overlaps it, the same play
counted twice otherwise. Running an import again adds nothing. Heronite
keeps at most 5,000 sessions a game; a call that would leave a game with
more is refused, naming the game.

**Time played and dates.** One rule: the game's time played becomes the
larger of what Heronite has and what the call gives, which is
`playtimeMins`, else the sessions' sum (with both, the larger of the two:
the total, of which the sessions are known). It is never lowered and never
added on top: hours the user played in Heronite and in the other program
both are not summed, as Heronite's imports of other programs do not sum them.
`lastPlayed` (or the end of the last session) moves the last play forwards
only, the first session moves the first play back only. `added` moves the
day the game joined the library (the Collection's "Date added") earlier
only: an import brings the older date, it never makes an old game look new.
`playtimeMins` in the answer is the game's time played after the call.

Anything malformed fails the whole call with `game "<key>": <why>`
(`game "<key>": session 3: it overlaps session 1`) and changes nothing; so
does a game the extension may not see. Keys this table does not list are
ignored.

**No events of play.** An import is history: it raises no `game.started`,
`game.stopped` or `session.recorded`. When the time played or the last play
of a game moves, the other extensions get `games.changed` with
`"playtime"`, caused by this extension, which does not get it back.

**Undo.** Each call is one entry of the extension's undo history (Settings →
Extensions → the extension → UI & Activity, with `label`, else "Imported
play history", as its name). Undoing it takes out exactly the sessions that
call added (each is marked as the call's) and never one Heronite recorded,
takes the call's raise off the time played (what was played since stays),
and puts the last and first play and the day added back where they are
still what the call made them.

**A large library.** The call needs no user action, so an import runs from
one command. Give up to 200 games and 100,000 sessions a call, well under
the 8 MB of text a call may hold, build each list in a turn of its own and
say how far it got in a toast:

```js
for (let i = 0; i < games.length; i += 100) {
  const chunk = games.slice(i, i + 100).map((g) => ({ key: g.key, sessions: toSessions(g), playtimeMins: g.minutes }));
  await ctx.call("games.addSessions", { games: chunk, label: "From my old library" });
  await new Promise((r) => setTimeout(r, 0));
}
```

The undo history keeps an extension's last five entries, so only the last
five lists of a long import can be undone from it.

### A game's pictures

A library brought over from another program has its pictures too: the
covers, backgrounds and logos the user chose there, kept in that program's
folder. An extension that has the user pick that folder gives them to the
games with `games.setArt`:

```toml
[permissions.library]
read = ["games"]
write = ["art"]

[permissions.files]
pick = [{ id = "old-library", kind = "folder", access = "read", purpose = "Read the pictures of your old library" }]
```

```js
const answer = await ctx.call("games.setArt", {
  games: [
    { key, cover: { handle, rel: "covers/abc.png" }, hero: { handle, rel: "backgrounds/abc.jpg" }, logo: { handle, rel: "logos/abc.png" } },
    { key: other, cover: null },   // null: take back the picture this extension gave
  ],
  label: "From my old library",
});
// { games: [{ key, set: ["cover", "hero"], removed: [], skipped: [{ kind: "logo", why: "there is no file logos/abc.png" }] },
//           { key: other, set: [], removed: ["cover"], skipped: [] }] }
```

**The kinds.** The pictures a game keeps, as the Covers dialog (a game's
menu → Covers…) names them: `cover` (the Tall cover), `coverSquare` (the
Square one), `coverWide` (the Wide one), `hero` (the Background) and `logo`
(the Logo). Each view draws the shape it shows; a Square or Wide cover is
kept even where no view draws that shape now. Any other key of a game fails
the call.

**Where a picture comes from.** Only a file inside a folder or file the user
granted the extension: `{ handle, rel }`, the handle of a pick or a setting
and the file inside it (`rel` may be left out for the handle of one file),
checked as `files.readBytes` checks it. Never a path of its own, never an
address on the internet: a store extension gives its own games a cover with
`coverUrl` or [`cover`](#covers-from-your-own-server), and an extension can
download a picture into a folder it was granted with `read-write` and give
it from there. Heronite reads the file itself and **copies** it into its own
art store, as it copies a picture the user chooses: the game keeps it when
the other program, or its folder, is gone, and when the extension is turned
off or removed.

**What it replaces.** A picture an extension gives takes the place of the
one Heronite found on its own (from the store, the game's metadata, its
sources), and no later update of the game's metadata or covers replaces it.
It **never** takes the place of a picture the user chose: one set in the
Covers dialog or the game's settings, or typed or locked in the game's
Metadata dialog. Then that kind is in `skipped` ("the user chose this
picture in Heronite") and nothing changes for it. A picture another
extension gave is left as well ("another extension (…) gave this
picture"); an extension replaces its own. The user choosing another picture
in the Covers dialog replaces the extension's, as any picture; Reset there
goes back to what Heronite finds. `null` takes back the picture this
extension gave (in `removed`), so the game shows what Heronite finds again;
`null` for a picture it did not give is in `skipped`.

**Formats and limits.** A PNG, JPEG, WebP, GIF or JPEG XL picture by its content
(not by its name), of at most 8 MiB and at most 120 million pixels (what
Heronite's image loader draws). It is kept as the type it is.

**What is left out.** A malformed call fails whole and changes nothing: a
kind Heronite does not know, a picture without `handle`, a handle the
extension does not hold, a `rel` with `..` or an absolute path, a game the
extension may not see. A picture whose file is the problem is only left out,
in `skipped` with why, and the game's other pictures are set: there is no
such file, it is a symbolic link (never followed) or a folder, it is not a
PNG, JPEG, WebP, GIF or JPEG XL picture, it is larger than 8 MiB or has too many
pixels.

**Undo.** Each call is one entry of the extension's undo history (Settings →
Extensions → the extension → UI & Activity, with `label`, else "Imported
pictures", as its name). Undoing it gives each game back the picture it
showed before: what Heronite found, or the picture this extension had
given it before. Heronite keeps that earlier picture until the extension
gives the same kind once more, so undoing an older call whose picture was
replaced twice since shows what Heronite finds. A picture the user chose
since the call stays. The Collection shows the pictures as soon as the call
returns.

**How many per call.** The call needs no user action, so an import runs
from one command. Give up to 100 games a call. Heronite reads, checks and
copies every picture before it answers, and that time counts in the 30
seconds of a command: pictures of a few hundred KB take a few milliseconds
each, so 100 games with three pictures each answer in a second or two on an
ordinary disk; with large pictures (several MB) or a slow disk (a network
share), give 20 to 30 games a call, and say how far it got in a toast:

```js
for (let i = 0; i < games.length; i += 25) {
  const chunk = games.slice(i, i + 25).map((g) => ({ key: g.key, cover: { handle, rel: `covers/${g.id}.png` } }));
  const answer = await ctx.call("games.setArt", { games: chunk, label: "From my old library" });
  await new Promise((r) => setTimeout(r, 0));
}
```

The undo history keeps an extension's last five entries, so only the last
five calls of a long import can be undone from it.

### The library's structure

An organiser, or an extension that brings a library over from another
program, sorts games into categories and statuses (`games.applyBatch`) and
can also shape what they sort into: the categories themselves, smart
categories, statuses of the user's own, which games are hidden, and which
leave the library. Each is done as the user's own editors do it, and the user
stays in charge: what deletes or renames something the user made waits for
something the user did, and every change but a removal (which the user
confirms in Heronite's own dialog) is one entry of the extension's undo
history (Settings → Extensions → the extension → UI & Activity), named by the
call's `label` or by what it did ("Renamed category “Shelf” to “Later”").

```toml
[permissions.library]
read = ["games", "hidden"]
write = ["categories", "status", "structure", "hidden"]
remove = true
```

The categories, smart categories and statuses themselves are a scope of
their own, `write = ["structure"]` (the installer: "Adds, renames and deletes
categories, smart categories and statuses", without the Sensitive mark):
`write = ["categories"]` and `["status"]` change games' categories and
statuses only, as before, so an extension installed with them gains nothing
it did not ask for. `games.createCategory` is the one call both
`["categories"]` and `["structure"]` allow: adding a game to a category that
is not there makes one under `["categories"]` already.

**Categories** (`write = ["structure"]`; `createCategory` also `["categories"]`):

```js
await ctx.call("games.createCategory", { name: "Climbing" });                  // { name: "Climbing" }, no user action
await ctx.call("games.renameCategory", { from: "Shelf", to: "Later" });        // { name: "Later" }, a user action
await ctx.call("games.deleteCategory", { name: "Later" });                     // true, or false when there is none; a user action
```

- `createCategory` makes an empty category, as "New category" in Manage
  categories does. Putting a game in a category that is not there
  (`addCategories` of `games.applyBatch`) still makes it, as before.
- `renameCategory` and `deleteCategory` work on any category, the user's
  own too, but only while answering something the user did (a click, a
  command). A rename carries the category's games along, and the smart
  categories' rules, the filter on screen, the saved views and its colour
  and pin follow it, as when the user renames one. A delete keeps its games
  in the library and drops it from the filter and the saved views, as when
  the user removes one; the smart categories' rules keep naming it (Manage
  categories shows such a rule's category as missing), as they do then.
- Names are one line of at most 64 characters, checked as a surface's text,
  and follow the category editor's rules: not empty, not the reserved
  `:uncategorized`. A name another category has, whatever its case, is
  refused ("a category named “Later” exists already"): an extension never
  merges two categories. `from` and `name` take the category's name as it is,
  of any length.
- Undo: a category made goes away again while it is empty (one the user put
  games in stays). A rename is renamed back, with the games put in it since;
  a smart category's rule gets back what it had, or, when the user edited it
  since, keeps the edit with the name renamed back in it. When the user made
  another category with the old name since, the undo is refused with why, and
  nothing is merged. A deleted category comes back with every game it held
  (also ones no longer in the library), its colour and pin, and picked again
  in the filter and the saved views that picked it.

**Smart categories** (`write = ["structure"]`, no user action):

```js
const { id } = await ctx.call("games.createSmartGroup", {
  name: "Long ones",
  rule: { field: "playtime", op: "gt", value: 10 },   // more than 10 hours played
  pinned: true,                                         // shown in the Collection's header; false by default
});
await ctx.call("games.deleteSmartGroup", { id });       // true, or false when there is none any more
```

`games.smartGroups` lists it with its `id` and `name`, and
`games.query({ smartGroup: id })` gives its games. `deleteSmartGroup` deletes
only a smart category this extension created (Heronite marks it so);
another one is refused ("… was not created by this extension: only the user
deletes it, in Manage categories"). The user may edit or delete it in
Heronite: one they deleted answers `false`. Undo of a creation takes it away
unless the user changed it since (then it is theirs); undo of a deletion
puts it back in its place in the list, picked again where it was.

A rule is the JSON Heronite keeps for a smart category: a condition
`{ field, op, value }`, or a list of rules that must all match
(`{ all: [...] }`), any of them (`{ any: [...] }`), or a rule that must not
(`{ not: rule }`). An empty `all` or `any` matches every game. The editor
shows the shape "these conditions, all or any, except these" (`{ all:
[conditions..., { not: { any: [exceptions...] } }] }`); a rule nested
otherwise works the same and the editor keeps it as it is.

| `field` | `op` and `value` | |
| --- | --- | --- |
| `installed`, `favourite`, `hidden`, `hasNotes`, `hasUpdate`, `runsOffline`, `alsoOnSteam`, `familyShared`, `played` | `is`, `true` or `false` | `hidden` matches only while hidden games are shown; `played`: any time played or a last play |
| `status` | `in`, a list of status ids (`games.statuses`) | any of them |
| `category` | `in`, a list of category names (`":uncategorized"`: in none) | any of them |
| `store`, `series`, `developer`, `publisher`, `genre`, `theme`, `feature`, `gameMode`, `tag`, `platform` | `in`, a list of names | any of them, whatever their case |
| `system`, `emulator` | `in`, a list of names | an emulated game's system or emulator |
| `playtime` | `lt`, `gt` or `eq`, a number | hours played |
| `recentPlaytime` | as above | hours played in the last 30 days |
| `timesPlayed` | as above | sessions |
| `sessionLength` | as above | the average session, in minutes |
| `lastPlayed`, `firstPlayed`, `dateAdded` | as above | days ago |
| `releaseYear` | as above | the year |
| `rating` | as above | the user's stars, up to 5, with halves |
| `criticScore` | as above | 0 to 100 |
| `ageRating` | as above | the youngest age the game's rating is for |
| `installSize` | as above | GB on disk, installed games |
| `hltb`, `progress` | as above | HowLongToBeat's main story in hours; time played against it, in percent |

A rule is read whole or refused, saying where (`rule.all[1]: "deckVerified"
is not a field Heronite knows`): every part must be one Heronite knows, a
condition has only `field`, `op` and `value`, an `in` list holds 1 to 100
texts of at most 120 characters, a rule nests `all`, `any` and `not` at most
6 levels deep and holds at most 50 conditions. The name is one line of at
most 64 characters; one another smart category has, whatever its case, is
refused.

**Statuses** (`write = ["structure"]`, no user action):

```js
const shelved = await ctx.call("games.createStatus", { name: "Shelved" });   // { id: "custom_…", name: "Shelved" }
await ctx.call("games.applyBatch", { changes: [{ gameKey: key, status: shelved.id }] });
```

Heronite's statuses are the user's own list (Manage statuses), which starts
with the built-in ones: an extension adds one as the user adds one there, a
name only, after the others. The name is one line of at most 40 characters;
one a status has, whatever its case, is refused. It does not rename,
reorder or delete statuses. Undo takes the status away while no game is on
it; one a game is on stays (the user removes it in Manage statuses, which
moves its games to another status).

**Hiding games** (`write = ["hidden"]`, no user action):

```js
await ctx.call("games.applyBatch", { changes: [{ gameKey: key, hidden: true }], label: "Hide the demos" });
```

A change's `hidden` hides a game (`true`) or shows a hidden one again
(`false`), as Hide and Unhide in the game's menu do, for that one game (the
menu does it for every copy of a game grouped with others). It needs
`read = ["hidden"]` as well: a manifest with `write = ["hidden"]` without it
is refused, as an extension that does not see the hidden games must not
probe them or flip a game it cannot tell is hidden. While the hidden games
are locked behind a PIN that was not typed since Heronite started, the call
is refused ("the hidden games are locked behind a PIN…"), and a hidden game
is not there at all. The installer shows `write = ["hidden"]` as **Sensitive
access** ("Hides games and shows hidden ones again"): showing a game the user
hid is a matter of privacy. It is undone with the rest of the batch. The
other extensions get a `games.changed` with `"hidden"`; the one that hid it
does not get it back. A game hidden leaves the Collection while "Show hidden
games" is off.

**Removing a game** (`[permissions.library] remove = true`, a user action):

```js
await ctx.call("app.removeGame", { key });   // true once Heronite's own dialog is open
```

It opens Heronite's own "Remove from Collection" for that game, as its menu's
item does: the same dialog, which says what goes (its time played, status
and Collection images; the game is not uninstalled) and which the user
confirms or cancels. Nothing is removed without that, there is no form for
several games, and the call answers once the dialog is open, not when the
game is gone (`games.changed` with `"removed"` tells that). A removal is the
user's, so it is not in the extension's undo history. Refused, with the
dialog's own reason, for a game from a store account ("Hades comes from a
store account: games from a store account cannot be removed from the
Collection") and a running one, for a game hidden to the extension, and for
a hidden game while the Collection does not show hidden games. The installer
lists it as "Opens Remove from Collection for a game", without the Sensitive
mark: the user confirms each one.

## Publishing data

An extension publishes small typed values that Heronite reads without
running its script: whether its menu items show, badges on covers, what a
theme draws. Each one is declared in `extension.toml`:

```toml
[[data]]
key = "ready"
scope = "global"     # one value for the extension
type = "bool"

[[data]]
key = "tier"
scope = "game"       # one value per game
type = "enum"
values = ["gold", "silver"]
sync = true          # optional
```

| Field | What it is |
| --- | --- |
| `key` | lowercase letters, digits and `_`, in parts joined by dots (`stats.month_h`), starting with a letter; 64 characters at most, each key once |
| `scope` | `global` (one value) or `game` (a value for each game, by its key) |
| `type` | `bool`, `number` (finite), `string`, `enum` (one of `values`), `color` (`#rrggbb` or `#rrggbbaa`, kept in lowercase), `status` (`{ tone?, text }`: `tone` one of `neutral`, `accent`, `info`, `success`, `warning`, `danger`, `muted`; `text` one line of at most 200 characters) or `list` (a JSON array) |
| `values` | an `enum`'s values: 1 to 32, each one line of at most 40 characters; only an `enum` has them |
| `sync` | `false` by default. `true`: the value is kept on this computer and published again when Heronite starts, before the script runs, and Heronite's sync carries it to the user's other computers |
| `expose` | `false` by default. `true`: the scripts of other extensions that name this one in `[permissions.extensions] read` may read it with `data.read` (see [Building on another extension](#building-on-another-extension)) |

Up to 64 keys. The script publishes with four calls; none needs a
permission:

- `data.set({ key, value })`: a `global` key. Answers `{ epoch }`.
- `data.setGame({ gameKey, key, value })`: a `game` key, for the game
  `gameKey` (at most 256 characters). Answers `{ epoch }`.
- `data.publishList({ list, gameKeys })`: an ordered list of game keys
  under the id `list` (lowercase letters, digits, `-`, `_` and `.`, 64
  characters at most; up to 500 keys). An empty list removes it. Answers
  `{ epoch }`.
- `data.setMany({ global, games, lists, replace })`: many of them in one
  call (below). Answers `{ epoch, changed }`.

A `value` of `null`, or none, clears it. A key not declared, one of the
other scope, a value not of its type and a value over 64 KiB as JSON are
refused, with a message that says which. Publishing a value that is
already there, clearing one that is not, or publishing the same list again
changes nothing: Heronite redraws nothing for it. An extension keeps at
most 100,000 `game` values at a time; a call that would publish more is
refused.

`data.setMany` publishes values and lists of many games at once, which is
much faster than a call per value for a large library:

```js
await ctx.call("data.setMany", {
  global: { ready: true },                              // global keys
  games: { [gameKey]: { tier: "gold", hours: 12 } },    // game keys, per game key
  lists: { plan: [gameKey, otherKey] },                 // as data.publishList takes them
  replace: ["tier", "hours"],                           // see below
}); // { epoch, changed }
```

- Each part is optional. `null` clears a value and an empty list removes
  it, as in the single calls.
- `replace` names `game` keys whose values are cleared for every game that
  `games` does not give that key: publish the whole set of games, and the
  ones gone from it lose their old values.
- It is all or nothing: every value is checked first, as the single calls
  check it, and when one is refused nothing is published. The message says
  which (`games["steam:620"].tier: …`).
- At most 20,000 values in one call (each global value, game value and list
  entry counts); split a larger set into several calls.
- `changed` is how many values and lists the call changed (0 when all of it
  was already there).

`data.setMany` is new in the Heronite release after 2.2. On an older one
the call is unknown and throws: call it in a `try` and publish with
`data.setGame` in a loop there. Values live for the run: when
Heronite starts, only the `sync` ones are there until the script publishes
the others again (with `on = ["startup"]`, say). When the extension is
turned off or removed, everything it published goes at once, and with
extensions off for the run (safe mode included) nothing is published.

Who reads them:

- **Its own expressions**: `when` and `checked` of `game_menu`, and the
  `when` of `hide`, `nav_tabs`, `keybindings`, `search` and `header_actions`,
  read `data.<key>`. In a game's menu, and in a header action's `when` for
  the selected game, a value of that game wins over a global one of the
  same name; the others read only global values.
  `ext.<extension id>.<key>` reads another extension's.
- **`card_badges`**: a badge reads a `game` key (`from`), and shows while it
  is set (or while it equals `when`).
- **[`game_fields`](#native-rows-on-a-games-page)** read their `from` and
  optional `tooltip_from` from the same extension and the same game.
- **Settings**: a `status` field shows a global `status` or `string` key
  (`bind = "data:<key>"`).
- **A widget with no `surface`**: its frame lists up to four of the
  extension's values (the game's first) as label and value.
- **Desktop themes**: conditions (`ext.<id>.<key>`), colours
  (`$ext.<id>.<key>`, from a `color` key) and texts (`{ext.<id>.<key>}`); see
  [Using what extensions add](themes.md#using-what-extensions-add). On the
  game page and the drawer they read the values of the game shown, and on
  a cover those of its game; a game's value wins over a global one of the
  same name.
- **Console mode**: a `console_shelves` entry shows the games of the list
  `data.publishList` published under its `id`, in that order (the games the
  library does not have, or does not show, are left out).
- **The desktop Collection**: a `collections` entry shows the games of the
  list its `from` names, a `filters` entry filters by a game-scoped `bool`,
  `enum` or `status` key and a `sorts` entry sorts by a game-scoped `number`
  or `string` key ([Collections, filters and sort orders](#collections-filters-and-sort-orders)).
  Nothing else reads a list.
- **Other extensions' scripts**: only the keys marked `expose = true`, and
  only an extension that names this one in `[permissions.extensions] read`
  (`data.read`, [Building on another extension](#building-on-another-extension)).

A `list` or `status` value is nothing to a condition or a theme's text; an
`enum` reads as its text. Every theme and every extension's expression can
read every published value, whatever `expose` says: publish nothing private
(an account's name, a token).

## Building on another extension

An extension can build on another one: one extension finds how long each
game takes to beat, and several others show it; one extension offers a
"Refresh" that others call.

The extension that offers marks what others may use with `expose = true`:
a `[[data]]` key, a command, or both.

```toml
# hltb-provider: the extension that offers
[[data]]
key = "main_h"
scope = "game"
type = "number"
expose = true        # other extensions' scripts may read it

[[data]]
key = "ready"
scope = "global"
type = "bool"
expose = true

[[contributes.commands]]
id = "refresh"
label = "Refresh"
expose = true        # other extensions may run it
```

The extension that uses it names it, by id:

```toml
# The extension that uses it
[permissions.extensions]
read = ["hltb-provider"]   # may read what these extensions expose
run = ["hltb-provider"]    # may run the commands these extensions expose
```

Reading with `data.read`:

```js
// A global key: its value, or null
const ready = await ctx.call("data.read", { extension: "hltb-provider", key: "ready" });
// A game key, for one game: its value, or null
const hours = await ctx.call("data.read", { extension: "hltb-provider", key: "main_h", gameKey });
// A game key, for up to 500 games: { "<gameKey>": value }, games without a value left out
const all = await ctx.call("data.read", { extension: "hltb-provider", key: "main_h", gameKeys: keys });
```

Running a command with `ext.run`:

```js
const answer = await ctx.call("ext.run", { extension: "hltb-provider", command: "refresh", args: { gameKey } });
```

The other extension's `onCommand` gets `{ command, args, from }`, `from`
being the id of the extension that ran it, and `ext.run` answers what it
returned (`null` when it returned nothing).

- `data.read` needs the extension in `read`, `ext.run` in `run`; else the
  call is refused ("… is not in [permissions.extensions] read"). The lists
  hold valid extension ids, each once, never the extension's own id, at
  most 16 each.
- `data.read` reads only the keys marked `expose = true`, `ext.run` runs
  only the commands marked so: anything else is an error that says so
  (`"hltb-provider" does not expose "main_h" to other extensions`).
  A global key read with `gameKey` or `gameKeys`, or a game key read
  without one, is an error that says which scope the key has.
- The other extension not installed, turned off, or stopped after its
  failures: `data.read` answers `null` (`{}` for `gameKeys`), so an
  extension works without the one it reads; `ext.run` fails with an error
  that says so. Call it in a `try`.
- `data.read` reads what was published: it starts nothing and asks the
  other extension nothing, so it is cheap. It needs no library permission
  (the values are the other extension's, by game key), but the values of
  hidden games are left out (`null`) unless the extension reads hidden
  games (`[permissions.library] read = ["hidden"]`, and the hidden games
  not locked behind the PIN).
- The command runs in the other extension's process with the limits of a
  command (500 ms a turn, 30 s in all). When it fails or runs over, that
  counts for that extension, as any of its failures does, and `ext.run`
  fails with its message. The time the caller waits for it is not counted
  in the caller's own call. Its answer is at most 64 KiB of JSON, its
  `args` at most 2,048 bytes.
- The command counts as something the user did only when the call that
  runs it does: an extension that answers a click may have the command
  open a surface, a file chooser or a page; from an event or a timer it
  cannot.
- No chains: a command another extension ran cannot call `ext.run` itself
  ("ext.run cannot be called from a command another extension ran"). An
  extension waits for one `ext.run` at a time (`await` each before the
  next), at most 30 a minute, and only from a handler that is running.
- Neither needs a user action.

The installer and `heronite-rs ext check` say it in one line each,
without the "Sensitive access" mark: "Reads what these extensions publish
for other extensions: hltb-provider" and "Runs commands of these
extensions: hltb-provider". An update that names one more extension in
either list waits for the user, as a new permission does. `ext check` also
lists what the extension itself exposes ("For other extensions: data
main_h, ready; commands refresh").

An extension still never learns which other extensions are installed
beyond the ones it names: the answer of `data.read` is the same `null` for
one that is not installed and one that published nothing yet. Themes and
expressions (`ext.<id>.<key>`) keep reading every published value,
whatever `expose` says.

`[permissions.extensions]` and a command's `expose` are new in the
Heronite release after 2.2. An older release refuses the unknown table and
key in the manifest, so the extension that uses another one does not
install there, nor does one that marks a command `expose`: ship a version
without them until that release is out. `expose` on a `[[data]]` key is
accepted by older releases, where it does nothing.

## Surfaces (HUI)

Use [responsive HUI layouts](hui-layout.md) to wrap a row of controls,
constrain page width or collapse a group of fields. A `card` or `layout`
can show [art behind its contents](hui-layout.md#background-images)
with `backgroundImage`.

A surface is drawn by Heronite from a JSON frame the script returns; the
script never touches pixels. `onSurface` answers
`{ surface, state, effects }`; `state` comes back with the next message.

```js
export function onSurface({ surface, phase, state, msg }, ctx) {
  let n = state?.n ?? 0;
  if (msg?.action === "inc") n += 1;
  if (msg?.action === "done") return { effects: [{ effect: "close" }] };
  return {
    surface: {
      kind: "dialog", title: "Counter",
      body: [{ type: "text", text: `Clicked ${n} times` }],
      footer: [
        { type: "button", label: "Click", action: "inc" },
        { type: "button", label: "Done", action: "done", variant: "primary" },
      ],
    },
    state: { n },
  };
}
```

- **Kinds**: `dialog`, `wizard`, `page`, `sheet`, `widget`, `overlay` (the
  whole window, dismissed by any key, click or controller button). A
  `widget` opens with `props: { target, gameKey }`. A toolbar or footer has
  a null `gameKey`. A game widget opens again for each game the focus rests on,
  answer at once (from a cache, or "loading" with
  an `http` effect) so the last game's frame does not linger. Heronite
  draws it as one of the page's sections, under its `label`; its
  `actions` (up to three `button`s with an `icon`, the label as tooltip)
  sit at the right of that title, like a refresh. Users place it among the
  page's own sections, or switch it off, in Settings → Appearance → Game
  sections. Until they do, it follows the section its `default_anchor`
  names (`default_anchor = "after:game.related"`; `game.overview`,
  `game.screenshots`, `game.details`, `game.dlc`, `game.achievements`,
  `game.timeline`, `game.related`, `game.media` or `game.links`), else
  Achievements. Heronite 2.1 and older place it after Achievements whatever
  it names; desktop themes read `default_anchor` in their own layouts, and
  a theme places it by its id, `<widget id="ext:<extension id>.<widget
  id>"/>`, in its `focus.xml` or `drawer.xml` (see
  [Using what extensions add](themes.md#using-what-extensions-add)).
- **Nodes**: `layout`, `disclosure`, `stack`, `row`, `section`, `card`, `tabs`, `divider`, `spacer`,
  `text`, `rich` (markdown), `image` (`ext-asset:`, `game-art:<key>`, `game-hero:<key>`,
  public `https://`), `video` (`ext-asset:` or `handle:<picked file>`, `onEnd`),
  `icon`, `badge`, `kv`, `stat`, `banner`, `empty`, `progress`, `list`,
  `table`, `chart`, `diff`, `gameGrid`, `externalGrid`, `textInput`, `search`,
  `number`, `switch`, `select`, `segmented`, `checkbox`, `folderPicker`,
  `filePicker`, `button` (`confirm` asks first), `link`.
- **Remote pictures** in `image`, `externalGrid` and `backgroundImage`
  use direct HTTPS connections to public addresses. The image loader
  bypasses proxies and checks each redirect. Package artwork you need
  offline under `assets/`.
- **Messages**: a button sends `{ action, values }` (the text fields'
  values); an input with `onChange` sends `{ action, name, value }`.
- **Effects**: `close`, `toast`, `navigate`, `openSurface`, `schedule`
  (`delay_ms`, `action`), `startJob`, `http` (`request_id`, `method`, `url`,
  `headers`, `body`, `redirect` as `http.request` takes it),
  `pickFolder` / `pickFile` (`pick_id`, `on_result`), `authWebSignIn`,
  `openMetadataEditor`, `openCovers`, `openGameSettings`, `moveDir` (below).
  An answer may hold only effects or state: the surface on screen stays as
  it is.
- **Moving a folder**: `moveDir` (`move_id`, `src_handle`, `src_rel`,
  `dest_handle`, `dest_name`, `on_progress`, `on_done`) does what
  `files.moveDir` does, with the same access rules, but outside the script:
  a copy to another drive that takes minutes has no time limit and counts no
  failure. It is carried out only for an answer to something the user did
  (a click, a submit); one from a timer's, a job's or a request's answer is
  refused. While the surface is open, `on_progress` (optional) gets
  `{ moveId, phase, bytesDone, bytesTotal, filesDone, filesTotal }` (`phase`:
  `scanning`, `copying`, `verifying`, `removing`; a few times a second at
  most) and `on_done` gets `{ moveId, ok: true, rel }` or
  `{ moveId, ok: false, error }`. A move on the same drive is one rename.
  `src_rel` `""` moves the whole folder of a `grant = "parent"` handle and
  then revokes it (see `grant = "parent"` above). At most 8 per answer. If the extension is turned off during a copy, the copy
  is removed and the source stays whole.

### Compact choices and scales

On the desktop, a `segmented` input with `variant: "compact"` fits a
short row of choices next to a heading. Options can carry an `icon`.
The `scale` variant draws equal segments in option order, using each
option's `tone`. The selected option and those before it are filled.
A `badge` with `size: "lg"` gives a short value extra space. Set its
`previewFor` to the scale's `name` to show the hovered option's label and
tone until the pointer leaves. Hovering stays local. Only a click sends
the usual `{ action, name, value }` message.

```js
const body = [
  { type: "badge", size: "lg", text: "2", tone: "warning", previewFor: "level" },
  {
    type: "segmented", variant: "scale", name: "level", label: "Level",
    value: "2", onChange: "choose",
    options: [
      { value: "1", tone: "danger" },
      { value: "2", tone: "warning" },
      { value: "3", tone: "success" },
    ],
  },
];
```

Console mode keeps the choices as text. Earlier desktop versions ignore
the extra fields, so give every option a readable label or value.
An `icon` node can use a new icon with a fallback, for example
`{ type: "icon", name: "gamepad", preferred: "brand-steam" }`. This
version also accepts `brand-epic-games`, `brand-gog`, `brand-igdb` and
`brand-metacritic`. Both icon names must be on the allowlist.

## Store extensions

A store extension brings the games of a store into the library, under the
store's name. Its manifest has both of these:

```toml
[permissions.library]
store = true

[library]
store = "mystore"          # 2 to 24 lowercase letters, digits and -; the games' source is ext:mystore
name = "My Store"          # shown as the games' store (at most 40 characters)
playtime = "raise"         # or "initial"
```

`store.sync({ games })` adds or updates up to 5,000 games in one call and
answers `{ added, updated, skippedRemoved, removed, notPlayable, missingRom }`
(the last two below); each game keeps its key from one sync to
the next (`store.appName({ storeGameId })` gives its app name, the game's
key being `sideload_<appName>`). `store.removeOwned({ keys })` removes games
it added (a key, an app name or a `storeGameId`) and answers
`{ removed }`; one removed by its `storeGameId` is left out of later
syncs. An entry:

| Key | |
| --- | --- |
| `storeGameId`, `title` | needed; the id is the store's own |
| `installed` | `false` by default: the game is listed with Install in place of Play. Heronite checks again at start and when its window is active again: an `exec` game is installed while its program is there, an `emulator` game while its ROM is there (Play says so when its emulator, a profile or the emulator's program is missing), whatever `installed` says; a `uri`, `steam` or `none` game stays as the last sync said |
| `installPath` | its folder |
| `playtimeMins` | the store's count. `playtime = "raise"` takes it when it is more than the library has; `"initial"` only for a game never played here |
| `lastPlayed` | when the store last saw it played, RFC 3339 (`2026-11-07T12:00:00Z`; kept as `games.get` gives it, `2026-11-07T12:00:00.000Z`). Taken only when it is later than the library's date; a value that is not a date and time, or is more than a day ahead, is ignored and the rest of the entry and of the call synced; the extension's recent errors (Settings → Extensions → the extension → UI & Activity) say so once for the call |
| `coverUrl` | an `https://` picture on the internet, which the app's image loader fetches as it fetches any cover (no token, public addresses only); another address is ignored |
| `cover` | `{ url, auth? }`: a picture on the extension's own server, which Heronite fetches with the token `auth` names. Used in place of `coverUrl` when both are given. See [Covers from your own server](#covers-from-your-own-server) |
| `launch` | `{ kind: "exec", path }` (a program; `args` and `cwd` are accepted, not used yet), `{ kind: "uri", uri }`, `{ kind: "steam", app_id }`, `{ kind: "emulator", emulator_id, profile_id, handle_id, rom_path }` or `{ kind: "none" }` (the default) |
| `platform` | for `exec`: `windows`, `linux` or `browser` (else by the file's extension). For `none` and `emulator`, use a [platform id](../../crates/metadata/src/platforms.rs) such as `android`, `nintendo_switch`, `nintendo_switch2` or `sony_playstation4`. Heronite shows that platform in place of Linux and ignores unknown ids. An `emulator` game's profile takes precedence when it names a platform. |

What Play does for each kind:

- `exec` starts the program.
- `uri` opens an `https://` or `http://` address in the user's browser.
  Another scheme (`romm://`, `file://`) does not open: Play says the
  address is not supported.
- `steam` opens `steam://rungameid/<app_id>` through Steam (or the user's
  own Steam command), as Heronite starts a Steam game; Play says so when
  Steam is not installed.
- `emulator` starts the ROM with one of the user's emulators, the way a
  game found by a ROM scan starts (the profile's arguments, save states,
  the game's settings).
- `none` does not start: Play or Install says "*title* is listed by *store
  name* and cannot be started from Heronite".

An `emulator` launch:

| Key | |
| --- | --- |
| `emulator_id`, `profile_id` | one of the user's emulators and one of its profiles, as `emulators.list` gives them (`profile_id` may also be the catalog's profile id, `snes`) |
| `handle_id` | a folder the user granted to the extension (a `folder` pick) |
| `rom_path` | the ROM inside that folder, `/`-separated (`Snes/Chrono Trigger.sfc`) |

`rom_path` is checked as `games.addLocal` checks a program: `..`, an
absolute path, a drive, or a symbolic link anywhere on the way fail the
whole call with `game "<storeGameId>": rom_path "<rom_path>": <why>`
(`parent traversal ('..') is not allowed`, `absolute paths are not
allowed`, `symbolic links are refused: "<name>"`, `unknown or revoked file
handle "<handle>"`, `names no file in the folder`). The file need not be
there: the game is then not installed, and Play and Install say "*title* is
not installed: *store name* has not downloaded its ROM yet". An entry given
as `installed: true` whose ROM is not there is written as not installed too,
and its `storeGameId` is in the answer's `missingRom`.

An emulator or a profile the user does not have does not fail the call: the
game is listed with its `platform`, Play says "*title* is listed by *store
name* and cannot be started from Heronite: there is no emulator *id*" (or
"*emulator* has no profile *id*"), and the answer's `notPlayable` has
`{ storeGameId, missing, message }`, `missing` being `"emulator"` or
`"profile"`. Such a game is installed while its ROM is there, as any
`emulator` game: Install downloads it, Uninstall deletes it. The next sync
that names one the user has makes it playable.

Each sync writes the game again, as a ROM scan writes one it found again:
its play time, status, notes, categories, the ROM the user selected, its
save states and its settings stay, and so does a profile the user picked
for it (one other than the store asked for last time) while the store asks
for the same one. A ROM scan of a folder that holds the extension's ROMs
leaves them to the extension's games: it neither imports them a second time
nor takes the games over. The games keep the store as their source (its
filter and badge) and go with the extension.

Keys of an entry that Heronite does not know are ignored.

### Downloading a ROM: `installPlan`

An `emulator` game whose ROM is not there yet can say how to get it, and
Install then downloads it: Heronite fetches the file from the extension's
server into the folder the user granted, and the game is installed and
plays. The entry's `installPlan`:

```js
installPlan: {
  kind: "download",
  url: "https://romm.example.org/api/roms/11/content",
  sha256: "4ec57890...",        // optional: 64 hexadecimal digits
  size: 8388608,                // optional: bytes
  auth: { secret: "token", header: "Authorization", scheme: "Bearer" }, // optional
}
```

| Key | |
| --- | --- |
| `url` | the file: an `http://` or `https://` address with no user name or password in it. A local server the user granted to the extension (a `local-origin` setting, `[permissions.network] local`) is reached as `http.local` reaches it, any other address as `http.request` does (its `hosts`, blocked ports, redirects and TLS); one neither allows is refused before anything is sent. The answer has no size limit |
| `sha256` | the file's SHA-256. The download is checked against it before it takes the ROM's place; a file that differs is deleted |
| `size` | for the progress and the free-space check when the server sends no length |
| `auth.secret` | the name of one of the extension's `secret` settings. Heronite reads its value from the system's keyring when the download starts and sends it as `<header>: <scheme> <value>` (the value alone without `scheme`) |
| `auth.header` | `Authorization` by default; not one of the headers extensions may not set (`Host`, `Cookie`, `Content-Length`, ...) |
| `auth.scheme` | one word (`Bearer`, `Token`), or nothing |

Where the file goes is not in the plan: it is the entry's own `emulator`
launch, `rom_path` in `handle_id`. The grant must be a `read-write` folder.
The token is not in the plan either, only its name: the value never reaches
the library, the download queue, a log or a message. It goes to the `url`'s
own origin only: a redirect to another address on the internet gets the
request without it (whatever the header is called), and a redirect away
from a granted local server fails, as `http.local` fails it.

`store.sync` checks each plan when it arrives, and a plan that fails fails
the whole call with `game "<storeGameId>": installPlan: <why>`:

- `the manifest's [library] install does not list "<kind>"`: the manifest
  has to list the kind, `install = ["download"]`.
- `a download plan needs an "emulator" launch: the file it downloads is the
  game's ROM, rom_path in handle_id`
- `url "<url>" is not an address`, `url "<url>" is not an http or https
  address`, `url "<url>" has a user name or password in it: send the token
  with auth`
- `sha256 is not 64 hexadecimal digits`
- `auth.secret "<name>" is not a secret's name`, `auth.header "<name>" is
  not a header name`, `auth.header "<name>" is a header extensions may not
  set`, `auth.scheme "<scheme>" is not one word such as Bearer`

The plan is kept with the game on every sync, while it is installed too,
and the next sync replaces it.

What the user sees: Install puts the download in the Downloads queue, with
its progress, speed, pause and stop, in the header and on the Downloads
page, as a store's game installs. The file is written next to the ROM as
`<ROM>.part` and takes the ROM's place once it is whole (and matches
`sha256`); a pause, a stop or a failure deletes the `.part` and leaves an
older ROM as it was. A download is not resumed: after a pause or a restart
it starts again from the beginning. When it is done the game is installed,
Play starts it with the emulator, and extensions get `game.installed`. A
download that fails says why on the Downloads page and in the header, as
other installs do: the store is off or removed, its secret is not set, the
server answered an error or sent nothing for a minute, the address is not
allowed, the folder was granted read-only, there is not enough space, the
file differs from `sha256`. Nothing is sent while the extension is off, stopped or removed,
or while its secret is missing.

Uninstall on such a game deletes the one ROM file (never a link, never
another file of the folder): the game stays in the library, not installed,
with its play time and status, Install downloads it again, and extensions
get `game.uninstalled`. A store ROM with no plan has no Uninstall, and its
Install still says the store has not downloaded its ROM yet.

`download` plans as described here are new in the Heronite release after
2.2. Heronite 2.2 and older read a different `download` shape (`urls`), so
there an entry with this plan fails the whole `store.sync` ("invalid store
games: ... `urls`"). An extension that should also run there catches that
failure and syncs again without `installPlan`; its games then list as not
installed until the user puts the ROM in the folder. Heronite 2.2 already
accepts `[library] install = ["download"]`.

### Installing a PC game

Declare `install = ["pc-download"]` in `[library]` and add the store and
download hosts to `[permissions.network]`. This requires a host newer than
2.6.0. Keep an earlier release in the catalog for older hosts. Heronite
shows the permission to offer games and installers during installation
and on updates that add it.

Sync the available builds with a stable product ID and a `none` launch.
Use one or both of the two platform names, each at most once.

```js
{
  storeGameId: "product-17",
  title: "Example",
  launch: { kind: "none" },
  installPlan: { kind: "pc-download", platforms: ["linux", "windows"] }
}
```

When the user chooses a build and directory, the queue calls the extension
for a fresh HTTPS URL. Export this handler from the entry module. In this
example `findOwnedBuild` is the store's own lookup in the signed-in account.

```js
export async function onResolveInstall({ storeGameId, platform }, ctx) {
  const build = await findOwnedBuild(storeGameId, platform, ctx)
  if (!build) return { error: "unavailable" }
  return { url: build.signedUrl, format: "zip" }
}
```

Return `zip`, `tar` (plain or gzip), or `installer` (Windows setup EXE).
Optional fields are `size` in bytes, `sha256` as 64 hex digits and
`executable` as a relative path with forward slashes. Omit unknown fields.
Return `{ error: "expired" }` for a session that needs a new sign-in or
`{ error: "failed" }` for other failures. Keep signed addresses, order
tokens and keys out of sync data, logs, storage and error messages.

Heronite checks the allowed host, downloads without browser credentials
and unpacks files into a new directory. A partial download can resume
when a checksum is available and the server accepts byte ranges. Otherwise
it starts over. The executable must be a detected program inside the game
folder. If the choice is ambiguous, open Install again to select a program.
Setup runs only on user confirmation. A user can also link an existing
program. Uninstall can remove the managed folder or leave it in place.
Linking an external program gives Heronite no ownership of its folder.

Publish regular files and directories with unique, portable paths.
Archives containing symbolic or hard links, case collisions, special
files, ambiguous directories, PAX size overrides or excessive expansion
are rejected. Use stored or Deflate ZIP entries. Deflate64 and XZ are
unsupported. A failed extraction leaves the existing game untouched.

### Opening another store

Declare `handoff` in `[library] install` and allow the destination host.
For example, a key-only product can provide the following plan.

```js
installPlan: {
  kind: "handoff", uri: "https://store.example/library",
  label: "Manage your Steam key", provider: "steam", productId: "123"
}
```

Use a stable HTTPS page without credentials, query or fragment. The
optional label can contain up to 64 characters. Omit both `provider`
and `productId` unless you have an exact numeric Steam or GOG product
ID. Heronite can offer a matching owned game or ask before opening the
store page. Redemption stays with the user. Older hosts ignored handoff
plans. Remove custom schemes, queries and undeclared hosts before syncing
with this version, since invalid plans now fail the sync. The reserved `script` and
`copy` plans fail validation.

### Covers from your own server

A store on a server of the user's (RomM, on the local network or on
Tailscale) keeps its covers there, often behind the same token as its ROMs.
The entry's `cover` names one, with the same `auth` as a `download` plan:

```js
cover: {
  url: "http://192.168.1.10:8080/covers/11.png",
  auth: { secret: "token", scheme: "Bearer" }, // optional
}
```

`url` is an `http://` or `https://` address with no user name or password
in it, reached as a `download` plan's is: through `http.local` when it is
on a local server the user granted to the extension, else through
`http.request` (its `hosts`), else not at all. The token is read from the
keyring when the picture is fetched, sent to the `url`'s origin only, and
never written anywhere. A `cover` that is not well formed fails the whole
`store.sync` with `game "<storeGameId>": cover: <why>` (the same whys as a
plan's `url` and `auth`).

`store.sync` only notes the cover: Heronite fetches the missing ones
afterwards, one at a time, at the extension's `rate`, after each sync and
once when the app starts. A picture is kept when it is a PNG, JPEG, WebP or
GIF of at most 4 MiB; it is kept in the extension's data folder, and fetched
again only when its `url` changes (put a version in the address to send a
new picture). It becomes the game's cover in place of
the one Heronite finds on its own, never in place of one the user chose.
A cover that fails (an error from the server, not a picture, too large, an
address not allowed, the secret not set) is written to Heronite's log,
without the address's query, and tried again at the next sync; meanwhile
Heronite may find a cover for the game on its own. A game removed with
`store.removeOwned`, or synced without `cover`, loses its fetched picture,
and removing the extension (without keeping its settings) removes them all.

For a server on Tailscale, put its Tailscale address in the extension's
`local-origin` setting (`http://100.101.102.103:8080`, or its MagicDNS name
`http://nas.tailnet.ts.net:8080`) and give its covers' addresses on that same
origin. Extensions that run on older Heronite releases do not know `cover`:
the key is ignored there, so give `coverUrl` too when the server also has a
public `https://` picture.

## Limits

An extension runs in a process of its own, and Heronite keeps it from
slowing the app. A **turn** is the script running without waiting (from a
call or an `await`ed answer to the next `await`); host calls and the
network are not counted in it, only the work in between.

| Handler | Each turn | The whole call |
| --- | --- | --- |
| `onSurface` (dialogs, pages, widgets, overlays) | 50 ms | 120 s |
| `onCommand` (commands, menu items, settings buttons) | 500 ms | 30 s |
| `onSearch` (a search in the command palette) | 500 ms | 5 s |
| `onEvent` | 500 ms | 3 s |
| `onBeforeLaunch` | 500 ms | 3 s (6 s for all extensions together) |
| `backgroundTick` (also the one while a game runs) | 500 ms | 300 s |
| The handler of a `startJob` effect | 500 ms | 300 s |

A `moveDir` effect is not a handler: it runs in Heronite, with no limit.
The time a call spends waiting for the user (`files.pick`, `files.saveAs`,
an optional permission's prompt, `ui.confirm`, `ui.prompt`, `ui.choose`) is
not counted in "the whole call"; the user has up to five minutes to answer.

A turn that runs over fails the call it is part of, and no other call. That
counts as a failure; after 5 failures in a row the extension is stopped
until the user turns it on again. Long work goes in chunks:
`await new Promise((r) => setTimeout(r, 0))` between them gives each chunk
a turn of its own, within the same call (a click's permission to open a
dialog is kept; a timer waits at least 100 ms, so make chunks of a few
milliseconds of work rather than many tiny ones). Library Exporter writes
its file this way. Answer a surface at once and fetch with an `http` effect,
or show "loading" and continue with a `schedule` effect.

| What | Limit |
| --- | --- |
| Memory | 32 MB (`memory = "64MB"`, up to 128 MB) |
| Network, per call | 32 requests and 6 MB of answers (2 MB each) |
| `storage` | 5 MB per extension, 1 MB per entry |
| HUI text | 4,000 characters (`rich` markdown 32,768); titles and most labels 120; button labels, `badge` text and `stat` values 64 (a list item's badge 40); a toast 500; no control or invisible characters (zero-width spaces, direction marks): a frame with one is refused whole |
| Text in one host call or answer (so a file `files.saveAs` writes, as `text` or base64 `bytes`) | 8 MB |

Running out of memory ends the call, even after an `await`. A script
cannot catch this error with `try`/`catch`.

Work that runs while no call is waiting for it (a timer set when the
module loads, a loop left running after its call returned or timed out)
may make 100 host calls and take 2 s of work in each 10 s; past that, or
with a turn over its budget, the extension is started again and a failure
is counted.

Text from the web (a post, a description) should be cut before it is
cleaned, and cleaned of invisible characters before it reaches a frame.

## If an extension breaks Heronite

An extension runs in a process of its own, but one can still keep
Heronite from opening (an intro that never ends, a surface that hangs the
window). Both ways out leave every extension installed, and on or off as
it was:

- **Safe mode.** `heronite-rs --safe-mode` starts without extensions (and
  without the desktop theme) for that run; `--ext-dev` folders do not run
  either. Metadata sources and console themes still do. ☰ → Add-ons →
  Extensions still lists what is installed (Settings → Extensions says why
  they are off and opens it): turn off the one at fault, and it stays off
  from the next start.
- **The start guard.** When a start with extensions on does not stay up,
  and one of them can still run, the next start runs without them and says
  so, with a button to Extensions. Not staying up means Heronite crashed,
  froze and was closed, or was ended by force before it had been up about
  20 seconds after its window showed and 20 seconds after the extensions
  got `startup`; or it was quit while an extension's boot intro that
  cannot be skipped still covered the window. Any other quit, a restart for an update included,
  or a start that stays up clears it: the following start is a normal
  one. Runs with `HERONITE_NO_SINGLE_INSTANCE` (the screenshot scripts)
  never use it.

`HERONITE_DISABLE_EXTENSIONS=1` also turns them off for a run (for tests).

To remove an extension by hand, close Heronite and delete its folder,
`extensions/general/<id>` in the data folder (`~/.local/share/heronite` on
Linux, `%APPDATA%\heronite\data` on Windows, `data` next to a portable
copy). What it keeps (settings, storage, grants) is in
`extensions/data/<id>`: delete it too to remove everything. Secrets it
saved stay in the system's keyring.

## Sharing it

[Publish compatible releases](catalog-releases.md) to keep earlier versions
installable when a new release needs a newer Heronite.

```sh
heronite-rs ext pack my-extension dist                      # dist/my-extension-1.0.0.heronite-ext
heronite-rs ext list /tmp/my-list my-extension other-extension
```

`ext list` writes a list Heronite can read: add its `index.json` in
☰ → Add-ons → Extensions → Lists…, or start Heronite with
`HERONITE_GENERAL_EXTENSIONS_INDEX=/tmp/my-list/index.json` to use it as the
store. A package can also be installed directly with "Install from file…".
To reach every user, its package goes in Heronite's own list,
[heronite-addons](https://github.com/RafaelGoulartB/heronite-addons), by a
pull request: the list pins each package by its SHA-256, so what was reviewed
is what installs.
