# Replace a game information panel

A live [widget](extensions.md#surfaces-hui) can take the place of a
built-in panel on the game page or in the Grid drawer. Heronite keeps the
original panel until the extension has content for the current game. This
lets a guide, a playtime tracker or a custom description share the layout
the user already chose.

## Try the example

The [Playtime milestones extension](../../crates/ext/tests/addons/playtime-panel)
uses local playtime to show the next milestone. With Heronite closed,
run these commands from the repository root.

```sh
heronite-rs ext check crates/ext/tests/addons/playtime-panel
heronite-rs --ext-dev crates/ext/tests/addons/playtime-panel
```

Open a game with recorded playtime. Switch between 10 and 25 hour goals,
then use the undo icon to return to the original overview. Switch games
to start a fresh widget. Games without playtime keep their overview.

## Choose the native panel

The example declares the following in `extension.toml`.

```toml
[permissions.library]
read = ["games", "playtime"]

[[contributes.widgets]]
id = "milestone"
label = "Next milestone"
surface = "milestone"
targets = ["focus", "drawer"]
replaces = "game.overview"
```

| `replaces` | Native position |
| --- | --- |
| `game.overview` | Overview |
| `game.details` | Details |
| `game.related` | Related games when there are recommendations |
| `game.hltb` | How Long To Beat once Heronite has checked for a match |

Choose either view or both. Use a separate widget for any other target.
Scripts can discover supported panel IDs in the `widgetReplacements`
array returned by `ctx.call("app.capabilities", {})`.
Each extension may take a panel once per view. A replacement requires a
`surface` and inherits the panel's position, so omit `default_anchor`.
A manifest cannot also hide the panel it replaces. Play, install, account
and permission controls are outside this list.

## Return content for one game

The [example handler](../../crates/ext/tests/addons/playtime-panel/main.js)
receives `props.gameKey` and `props.target` when the focus settles. Retain
any values needed for later button clicks in `state`. The replacement
starts fresh when the game or view changes. An earlier game's frame
cannot appear in the new game's slot.

Request only the permissions needed for your data. The example uses
`games.get` to read playtime. Replacing a panel grants no additional access
to game data. Return the following when there is nothing useful to show.

```js
return { surface: { kind: "widget", body: [] } }
```

An empty body, an unavailable or failed surface, a disabled provider and
safe mode leave Heronite's panel in place. Content published separately
with `data.set` cannot displace the native panel. Hiding the native section
also hides its replacement.

## User control and conflicts

Heronite asks for approval before an update can take over another panel
or view. Under **Settings → Extensions → UI & Activity**, users can switch
off a replacement for Focus while keeping the one in Grid, or vice versa.

If several enabled extensions request the same panel in the same view, the
up and down arrows change their priority. The number beside each entry
shows its position. Saved order comes first, then the full widget ID in
alphabetical order. Only the first eligible provider runs. If it returns
an empty frame or fails, Heronite displays its own panel. To use another
provider, move it up or switch off the first one.

## Desktop themes

Normally the replacement occupies the native widget in `focus.xml` or
`drawer.xml`. To choose a different position, name the extension widget
explicitly and keep the native widget as a fallback. For example, the
following layout places a live milestone before Details. The original
overview appears after Details if the milestone has no content.

```xml
<col gap="16">
  <widget id="ext:playtime-panel.milestone" />
  <widget id="game.details" />
  <widget id="game.overview" />
</col>
```

An explicit placement in the active tab wins. Heronite skips the second
copy at the native slot and never appends a replacement to a general
extension region. With `[extensions] auto_place = false` in `theme.toml`,
only explicitly named replacement widgets are eligible. A theme that
omits both widgets leaves the panel out.
