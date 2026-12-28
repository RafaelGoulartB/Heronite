# Building a desktop experience

A [theme](themes.md) arranges native parts, displays values and offers
actions. An [extension](extensions.md) can fetch or store data, implement
a workflow and render its own controls. Either package works on its own.
They can also meet at public commands, data keys and widget regions.

## Run the examples

From the Heronite source tree, with the new binary on your PATH:

```sh
heronite-rs --theme-dev docs/extension/examples/relay --ext-dev docs/extension/examples/shelves
heronite-rs --ext-dev docs/extension/examples/choose-source
```

Run one command at a time. Use development mode only for code you trust.
[Relay](examples/relay) changes the library, the focused game, the cards
and two other pages. [Shelves](examples/shelves) puts presets in the
footer. Pick Covers A to Z and watch the grid shortcut appear in the
header. [Choose a source](examples/choose-source) changes what Ctrl+N opens.

![Relay in Focus view](examples/relay/preview.webp)

## Discover what a build supports

These commands print JSON without opening a window.

```sh
heronite-rs theme capabilities
heronite-rs ext capabilities
```

For desktop theme API **2**, start with `targets`. Each target lists its
widgets, template fields, numeric meter fields and native actions. The
other keys describe elements, dimensions, styles, colours, icons and limits.
For the extension manifest keep `api = 1`. Its capability list describes
operations, events, view choices, icons, HUI features and replacement points.

Look in `conditions` and `choices` for XML expressions and attribute values.
The extension response lists surface kinds, nodes, effects and limits in
`huiControls`. `gestureOperations` names operations that always require a user
action. Some calls add a check for particular arguments such as overwriting
a file. Check each operation's permissions before using it.

The commands describe features in this particular build. An older build
can understand the same manifest version and still lack a new control.
Validate with the oldest build you intend to support. The release of
Heronite 2.5.0 predates desktop theme API 2.

An extension can check the same data at runtime with no extra permission.

```js
let features
try {
  features = await ctx.call("app.capabilities", {})
} catch {
  // A host from before feature discovery.
}
if (features?.operations.includes("app.setView")) {
  // Offer the preset button. Wait for a click before changing the view.
}
```

Discovery describes support, independently of installed packages, private
data, permissions and the current screen. An operation can still fail if
permission is denied, the desktop is busy or a page is unavailable. New
manifest declarations must be understood at installation, before a script
can check for support.

## Compose controls in XML

Add this section to `layouts/focus.xml`. Use the same controls in the
drawer. Put the theme's own words in [translation tables](theme-translations.md).

```xml
<col gap="12">
  <row gap="8" align="center">
    <text template="{game.title}" font="display" size="24" lines="2" flex="1"/>
    <button action="toggle.info" label="More" icon="chevron-down"/>
  </row>
  <when expr="state.info">
    <text template="{game.store} · {game.playtime}" color="$muted"/>
    <when expr="game.score > 0">
      <row gap="6" align="center">
        <meter field="game.score" color="$accent" bg="$lift" width="45%" height="6"/>
        <text template="{game.score|percent}" font="mono"/>
      </row>
    </when>
    <button action="game.metadata" icon="edit"/>
  </when>
</col>
```

- Use [components](theme-components.md) to share a block within a layout.
  A percentage is relative to the parent. Combine it with `min-w` or
  `max-w` to keep a sidebar usable at both extremes.
- A text node takes either a literal `value` or a `template`. Use `ui`,
  `display` or `mono` for `font`. `lines` limits wrapping to 1–12 lines.
  Templates are expanded once. Values cannot introduce markup or actions.
  Missing data leaves an empty string. Put separators inside a condition
  if either side is optional.
- `library.count` counts library entries, `library.visible` counts cards
  in expanded groups and `library.selected` counts selected items.
  `view.filtered`, `view.searching`, `view.drawer` and `view.expanded` are flags.
  Theme expressions keep the existing layout names. `view.mode` is `grid`
  for the full-width Grid and List layouts and `list` for the Focus sidebar.
  Check `view.table` to identify the full-width List specifically.
  In extension presets, `mode` selects `grid`, `focus` or `list`.
- On a game, `game.score` is a number out of 100. Values such as
  `game.playtime` and `game.lastPlayed` are already display strings.
  `game.status` is the id, `game.statusLabel` the name. Cards have their own
  short list of template fields. A card is already clickable, so buttons
  and local toggles belong outside it.
- A meter uses a numeric field or a published numeric extension value.
  `max` defaults to 100. The fill stays between empty and full. Missing
  values take no room. Templates can also format values with `number`,
  `percent`, `hours`, `date` and `relative`.
- A native `button` gets the app's translated label unless you give it
  a `label`. Pick an optional `icon` from capabilities. `toggle.info` flips
  `state.info` for this window until the theme reloads. Choose your own
  identifier for each flag and supply a label for a toggle.
- A button with `action="ext:shelves.resume"` appears only when the extension
  exposes that command and the user allows it. Its label and icon come from
  the extension. The host asks for confirmation before running the command
  with no arguments. Data such as `{ext.shelves.grid}` can also drive a
  [condition](themes.md#conditions).

### Keep the library reachable

Each visible branch of `layouts/shell.xml` needs both of these:

- `header.bar`, or both `nav.menu_button` and `search.box`
- `library.body`, `library.panel` or `focus.panel`

The package as a whole must provide the combined library body or both
individual panels. You can show the individual panels one at a time.
Keep navigation outside tabs and conditions when it should always be
visible. If a tab or flag hides the last way back, Heronite retries the
shell with its defaults. It keeps unrelated tabs and flags. When even
the defaults cannot serve this window, the built-in layout takes over
without erasing the choices.

### Frame another page

Keep the original page in a flexible `page.content` widget. Its navigation
and scrolling stay native. In `layouts/page.xml` this example only changes
the Downloads page.

```xml
<col flex="1">
  <when expr="page.route == 'downloads'">
    <row gap="10" align="center" padding="12">
      <button action="nav.collection" icon="arrow-left"/>
      <text template="{page.title}" weight="bold"/>
      <spacer/>
      <button action="settings.downloads" icon="settings"/>
    </row>
    <widget id="page.content" flex="1"/>
  </when>
</col>
```

The simplest layout keeps `page.content` outside tabs and toggles. If you
use tabs, give the group `flex="1"` so the active tab has room to scroll.
In a page or shell the tab body fills the remaining height unless you
supply its own size. If a tab or flag hides `page.content`, Heronite
retries the layout defaults for this page. If a route has no
frame even with the defaults, Heronite shows the original page without
changing the theme's choices. Settings always keeps its own frame so the
user can change themes.
For a new page or a different implementation of an existing one, see
[page contributions](extensions.md#taking-the-place-of-a-page).

## Control the library from JavaScript

Declare `desktop = true` under `[permissions.ui]`. This requires its own
approval. The existing `layout` permission covers grid policy only.
Read `app.view` at any
time. Run `app.setView` and `app.runAction` from a user action such as a
button click or a command.

```js
export async function onCommand({ command }, ctx) {
  if (command === "installed") {
    await ctx.call("app.setView", {
      mode: "grid", install: "installed", sort: "title", group: "none",
      descending: false
    })
  } else if (command === "stats") {
    await ctx.call("app.runAction", { id: "nav.stats" })
  }
}
```

| Operation or event | Data |
| --- | --- |
| `app.view` | Returns `mode`, `list`, `sort`, `descending`, `group`, `install`, `favourites`, `updates` and `offline`. An extension or table column order outside the built-in sort choices yields `null`. |
| `app.setView` | Supply one or more of those fields, or write `search` (up to 256 characters, empty to clear). Omitted fields keep their values. Unknown fields, nulls and invalid choices reject the entire patch. Applying a preset returns to the library. |
| `app.runAction` | Supply an `id` from `desktopActions`. Opens the native control directly. Game-specific actions use the existing explicit game operations with their own permission checks. |
| `view.changed` | Subscribe to `event:view.changed` in `[activation].on` or use `ctx.on`. The payload matches `app.view`. The first desktop frame publishes a value. If extensions are still loading, the latest view is delivered after registration. Rapid changes can coalesce. Reading it requires the desktop permission. |

Use `{ mode: "list" }` or the `view.list` action to open the full table.
The user controls its columns. For the compact rows next to a game in
Focus, use `{ mode: "focus", list: "rows" }` or `view.rows`.
The `list` property only changes the Focus sidebar.

Both write calls return `true` on success. A button inside your own open
HUI dialog, sheet or wizard can call either operation to hand off to the
desktop. The host validates the request, closes the calling dialog and
performs the operation. A different extension's dialog, a native dialog
or a permission prompt keeps control. A hosted page or widget stays open
unless the action navigates away.

The view omits search text,
hidden-game settings, game identifiers and custom names. Read the actual
options in the `view` object of the capabilities response. To clear search
without changing any other filter, send `{ search: "" }`.

## Replace a desktop workflow

A command can take over a built-in action. Each replacement is shown in
the approval dialog. The user can turn it off in Settings → Extensions →
UI & Activity. Pick one id from `actionReplacements`.

```toml
[[contributes.commands]]
id = "source"
label = "Choose a game source"
replaces = "library.add"
```

Heronite calls `onCommand({ command: "source", args: { action: "library.add" } }, ctx)`
for a direct Add game request. Return `{ handled: true }` when done,
including a deliberate cancellation. Return `{ handled: false }` to open
the built-in form. A missing answer, error or timeout gives control back to
Heronite when the original request is still current. Repeated shortcuts
for the same pending action reuse the first request. If the user asks for
Add game, Categories and then Add game again, only Add game may open a
built-in fallback, in either order of completion. A waiting indicator
appears for slow commands. A standalone invocation
from the palette may have no `args.action` and has no automatic fallback.

Other choices are `library.scanFolder`, `library.categories`,
`library.statuses` and `library.fields`. When several active extensions claim
one action, the first by extension id wins. File drops, prefilled editors,
console mode, native theme buttons and `app.runAction` keep their direct
paths. A replacement can open the native form without calling itself again.

## Add live UI

- [Toolbars and footers](widget-regions.md) follow the desktop between pages.
- [Game panel widgets](game-panel-widgets.md) can take over Overview, Details,
  Related games and HowLongToBeat and yield back to the native panel.
- [Responsive HUI layouts](hui-layout.md) wrap controls, set page width and
  collapse sections while keeping the user's input.
- [Publishing data](extensions.md#publishing-data) and
  [offering commands](extensions.md#building-on-another-extension) let
  several independent packages work together.
