# Desktop toolbars and footers

A [widget](extensions.md#surfaces-hui) can add shortcuts near the search
field, a tracker below the library, or both. The same controls follow the
user between Focus, Grid, List and other desktop pages. Settings stays clear so
the user can always reach the switches. These targets never appear in
console mode.

| Widget target | Default position | Theme API 2 shell widget |
| --- | --- | --- |
| `toolbar` | Below the main header | `ext.region.toolbar` |
| `footer` | Below the main content | `ext.region.footer` |

The existing `shell` target still goes in the header. Use a desktop bar
when a control needs more space. To show information specific to a game,
see [replacing a game information panel](game-panel-widgets.md).

## Try a shortcut bar

Save these two files in a folder named `desk-tools`. The toolbar offers a
row of native actions. The footer shows the current version and language.

**extension.toml**

```toml
api = 1
id = "desk-tools"
name = "Desk tools"
version = "1.0.0"
author = "Your name"
license = "MIT"
main = "main.js"

[permissions.ui]
desktop = true

[[contributes.widgets]]
id = "shortcuts"
label = "Desk tools"
targets = ["toolbar", "footer"]
surface = "tools"
```

**main.js**

```js
export async function onSurface({ props, state, msg }, ctx) {
  const target = props?.target ?? state.target
  if (target === "footer") {
    const info = await ctx.call("app.info", {})
    return {
      state: { target },
      surface: {
        kind: "widget",
        body: [{ type: "text", size: "sm", text: "Heronite " + info.version + " · " + info.language }],
        actions: [{ type: "button", icon: "refresh", label: "Refresh", action: "refresh" }]
      }
    }
  }

  const { desktopActions } = await ctx.call("app.capabilities", {})
  const buttons = [
    ["view.grid", "Grid", "grid"],
    ["view.list", "List", "list"],
    ["nav.downloads", "Downloads", "download"],
    ["settings.extensions", "Extensions", "puzzle"]
  ].filter(([id]) => desktopActions.includes(id))
  if (buttons.some(([id]) => id === msg?.action)) {
    await ctx.call("app.runAction", { id: msg.action })
  }
  const children = buttons.map(([action, label, icon]) => ({
    type: "button", label, icon, action
  }))
  const row = { type: "layout", direction: "row", wrap: true, gap: 6, children }
  return {
    state: { target },
    surface: { kind: "widget", body: children.length ? [row] : [] }
  }
}
```

Close Heronite, then check and run the extension from its parent folder.

```sh
heronite-rs ext check desk-tools
heronite-rs --ext-dev desk-tools
```

Click **Grid**, **List** or **Downloads** and the native view changes.
**Extensions** opens Settings. Select **UI & Activity** for Desk tools,
switch off **Desktop toolbar** and close Settings. Only the footer returns.

The example calls `app.capabilities` to show only supported actions.
Discovery grants no access by itself. Calling `app.runAction` requires
`[permissions.ui] desktop = true` and a user gesture, such as a button
click. A read-only version footer can omit that permission.

## How each bar works

- Declare a live `surface` and list each target once. Heronite opens a
  separate surface for each placement. The first turn receives
  `props.target` and `props.gameKey` is always `null`. Keep the target in
  `state` for later messages. A bar receives no selection from the widget
  system and needs the usual permissions to read library data.
- Return `kind: "widget"` with a HUI `body`. A pending frame or
  `body: []` takes no space. Up to three icon buttons in `actions` appear
  at the end of the row. Hover the puzzle piece to identify the extension.
- Use a [wrapping layout](hui-layout.md) for multiple controls. Each edge
  has one scroll area for all its widgets, limited to 15% of the window
  height or 144 logical pixels, whichever is smaller. Short windows reserve
  at least 320 pixels for the header and page. Both bars disappear below
  384 pixels of height.
- A bar can be unmounted when hidden, when the user enters Settings or
  when the window becomes too small. It starts with fresh surface state
  when it returns. Save persistent choices in extension storage.
- The installer lists the requested placements. An update that first
  adds a toolbar or footer asks for approval. Each placement has its own
  switch under **Settings → Extensions → UI & Activity**.

## Place the bars in a theme

Desktop themes can keep automatic placement. If a shell builds its own
header from separate pieces, the automatic toolbar sits above the shell.
To choose a position, include the region once in the active layout in
`layouts/shell.xml`. An explicit placement consumes that region and
prevents a second copy.

```xml
<col flex="1">
  <widget id="header.bar" />
  <widget id="ext.region.toolbar" />
  <widget id="library.body" />
  <widget id="ext.region.footer" />
</col>
```

To show only the regions named in the shell, add the following to
`theme.toml`. This is the same option used for
[game widgets](themes.md). With automatic placement off, a page without
a custom shell shows neither bar. This includes Downloads and any fallback
to the standard library shell.

```toml
[extensions]
auto_place = false
```

Keep a region outside fixed-height panels so it can grow with its content.
A theme cannot turn on a widget that the user has switched off.
