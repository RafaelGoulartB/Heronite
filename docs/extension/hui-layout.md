# Responsive extension pages and widgets

Use a `layout` to group [HUI controls](extensions.md#surfaces-hui) and
a `disclosure` to keep less-used controls within reach. Heronite arranges
them inside the space the surface actually gets. A widget in a narrow
game drawer can use the same nodes as a page in a large window.

## Try a game night planner

Make a folder named `game-night`. Save these two files in it. This
extension works without library, network or file permissions.

**extension.toml**

```toml
api = 1
id = "game-night"
name = "Game night"
version = "1.0.0"
author = "You"
license = "MIT"
description = "Plan rounds and breaks for a game night."
main = "main.js"

[[contributes.nav_pages]]
id = "planner"
label = "Game night"
icon = "clock"
surface = "planner"
```

**main.js**

```js
export function onSurface({ state, msg }) {
  let rounds = state?.rounds ?? 3;
  let minutes = state?.minutes ?? 25;
  if (msg?.action === "add") rounds = Math.min(12, rounds + 1);
  if (msg?.action === "remove") rounds = Math.max(1, rounds - 1);
  if (msg?.action === "duration") minutes = msg.value;
  const breaks = (rounds - 1) * 5;

  return {
    state: { rounds, minutes },
    surface: {
      kind: "page", title: "Game night", maxWidth: 1200,
      body: [
        {
          type: "layout", direction: "row", minItemWidth: 200, gap: 12,
          children: [
            { type: "stat", label: "Rounds", value: String(rounds) },
            { type: "stat", label: "Breaks", value: breaks + " min" },
            { type: "stat", label: "Total time", tone: "accent",
              value: (rounds * minutes + breaks) + " min" },
          ],
        },
        {
          type: "layout", direction: "row", wrap: true,
          align: "center", justify: "between", gap: "tight",
          background: "panel", border: true, padding: 12, radius: 12,
          children: [
            { type: "button", action: "remove", label: "Remove a round",
              disabled: rounds === 1 },
            { type: "button", action: "add", label: "Add a round",
              variant: "primary", disabled: rounds === 12 },
          ],
        },
        {
          type: "disclosure", id: "timing", title: "Round length",
          children: [
            { type: "number", name: "minutes", label: "Minutes per round",
              value: minutes, min: 5, max: 90, step: 5, onChange: "duration" },
            { type: "text", tone: "muted",
              text: "Each break between rounds lasts five minutes." },
          ],
        },
      ],
    },
  };
}
```

```sh
heronite-rs ext check game-night
heronite-rs --ext-dev game-night
```

Open **☰ → Game night**. Narrow the window until the three stats wrap.
Open **Round length** and increase the minutes. The total updates and
the section stays open. The example keeps the plan while the page is open.

## Choosing a layout

Size values are whole logical pixels. The desktop centres a `page` within
its optional `maxWidth` (320–4096, default 920) and shrinks it to fit
the window. Inside the page, put any HUI nodes in a layout's `children`.

| Layout property | Accepted values and behaviour |
| --- | --- |
| `direction` | `"column"` (default) or `"row"` |
| `align` | Cross axis. `"stretch"` (default), `"start"`, `"center"` or `"end"` |
| `justify` | Main axis. `"start"` (default), `"center"`, `"end"` or `"between"` |
| `wrap` | Set `true` on a row to let children flow onto more lines. Defaults to `false` unless the row sets `minItemWidth` |
| `minItemWidth` | 32–2048. Each child starts this wide and shares remaining space on its line. Requires a wrapping row. A single tile can shrink to fit a narrower panel |
| `gap` | 0–64, `"tight"` (6), `"normal"` (12, default) or `"loose"` (20) |
| `padding` | 0–96 on all sides, default 0 |
| `maxWidth`, `minHeight` | 32–4096 and 0–1024 respectively. Both optional |
| `basis`, `grow` | Starting size along the parent's main axis (0–2048, default automatic) and share of extra space (0–12, default 0) |
| `background` | `"none"` (default), `"panel"`, `"card"` or `"accent"`. All fills follow the current theme |
| `border`, `radius` | Optional one-pixel border (`true` or `false`, default `false`) and corner radius (0–64, default card radius). The desktop theme scales the corners |

To give the first panel twice as much extra room, set `basis` and `grow`
on the two children directly. They move onto separate lines when their
starting widths plus the gap no longer fit.

```js
const split = (overview, facts) => ({
  type: "layout", direction: "row", wrap: true,
  children: [
    { type: "layout", basis: 320, grow: 2, children: overview },
    { type: "layout", basis: 200, grow: 1, children: facts },
  ],
});
```

## Opening and closing a section

Give a `disclosure` a stable `id`, a non-empty `title` (up to 120 characters)
and `children`. The optional `open` boolean defaults to `false`. A click,
Enter or Space on the header toggles it locally without calling the script.
The choice lasts until the script changes `open`, removes the node or
closes the surface.

Collapsed fields keep their text. Values still travel with button clicks,
and a required file or folder picker still counts in a wizard. Keep required
pickers in view. The desktop requests images and plays videos only in
open sections and selected tabs. The same [size and nesting limits](extensions.md#limits)
apply to all children, even when closed.

Console mode presents layout children in order, with every disclosure
expanded below its title. Older versions of Heronite that predate these
nodes show an unsupported component in their place.

## Supporting older versions

Ask `app.capabilities` for `huiFeatures` and check for `"layout"`,
`"disclosure"` and `"page.maxWidth"` separately. The call works without
permissions. In a build that predates the call, catch the error and
use a `row`, `stack` or `section` so the controls stay available.

```js
async function timingOptions(ctx, children) {
  let features = [];
  try {
    features = (await ctx.call("app.capabilities")).huiFeatures ?? [];
  } catch {
    // This build predates feature discovery.
  }
  return {
    type: features.includes("disclosure") ? "disclosure" : "section",
    id: "timing", title: "Round length", children,
  };
}
```
