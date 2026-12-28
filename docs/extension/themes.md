# Making a theme

A theme changes how Heronite looks on the desktop: its colours, fonts, icons
and, if you want, the layout of the library, the game page, the covers and
the grid's details panel. A theme can also frame other desktop pages,
bind labels to data and offer actions. Heronite reads the XML and handles
each action. A theme contains no scripts.

See [Building a desktop experience](desktop-api.md) and the working
[Relay theme](examples/relay) for API 2 layouts that work with and without
a companion extension.

> Console mode has themes of its own, made in Settings → Console mode:
> [Making a console theme](console-themes.md).

## Quick start

```sh
heronite-rs theme new my-theme --name "My Theme" --author "Your name"
heronite-rs --theme-dev my-theme
```

On Flatpak, write `flatpak run app.heronite.Heronite` in place of
`heronite-rs`. (On Windows these commands print nothing yet: check and pack
on Linux.)

The first command writes a starter theme into `my-theme/`. The second opens
Heronite drawing it. Every time you save a file in the folder, the window
updates. To link the folder in Heronite, open **☰ → Add-ons → Themes →
Link folder…**.

Change the colours in `theme.toml`, save, and watch. When you are happy:

```sh
heronite-rs theme check my-theme     # lists anything wrong
heronite-rs theme pack my-theme      # writes my-theme-0.1.0.heronite-theme
```

Anyone can install that file with **☰ → Add-ons → Themes → Install from a file…**.

For themes installed from a list, the **Themes** row shows how many
have a compatible update on the list they came from. The **Add-ons** row
totals all four categories. Point at it to see the full label.

![Add-ons menu showing the total and each category's update count](../../assets/screenshots/addon-updates.webp)

## The folder

```text
my-theme/
  theme.toml           required: name, colours and settings
  preview.webp         required: a picture of the theme (dark scheme), 960 × 600
  preview-light.webp   optional: the same in the light scheme
  README.md            optional
  LICENSE              optional
  layouts/             optional: shell.xml, focus.xml, card.xml, drawer.xml, page.xml
  icons/               optional: SVG icons that replace the app's
  fonts/               optional: .ttf or .otf files
  images/              optional: background pictures
```

## theme.toml

### About the theme

```toml
id = "my-theme"          # lowercase letters, digits and dashes; never change it
name = "My Theme"        # 40 characters at most
version = "0.1.0"        # raise it for each release: 0.1.1, 0.2.0, 1.0.0
api = 2
kind = "desktop"
author = "Your name"
license = "MIT"          # required to be in a list
homepage = "https://…"   # optional
description = "One or two sentences shown in the gallery."  # 300 characters at most
tags = ["dark", "minimal"]   # optional, 6 at most
base = "dark"            # used when the user's scheme is one the theme lacks
schemes = ["dark", "light"]  # the schemes the theme supports
```

`api` tells Heronite which desktop theme features the package needs. New
themes use API 2. Heronite still loads API 1 themes. Use `api = 2` if
any layout, including a conditional branch, uses a feature marked API 2.
Older builds can list these themes but cannot install them. Raise
`version` when publishing an update, even when the API stays the same.
Use `heronite-rs theme capabilities` to see which API 2 controls a build
understands. [Translate your own labels](theme-translations.md) in
`[translations.<language>]` tables.

### Colours

Give a `[palette.dark]` and/or a `[palette.light]`, one for each scheme you
list. Colours are `#rrggbb`.

```toml
[palette.dark]
page = "#1b2838"      # the window background
panel = "#171d25"     # side panels and the header
lift = "#2a3b4e"      # cards, buttons, raised surfaces
text = "#dcdedf"      # main text
muted = "#8f98a0"     # secondary text
accent = "#66c0f4"    # links, selection, highlights
play = "#3d8213"      # optional: the Play button
play_text = "#ffffff" # optional: text on the Play button
```

Optional keys: `on_accent` (text on the accent colour), `border`,
`selection_ring`, `success`, `warning`, `danger`.

Text must stay readable: `text`, `muted` and `accent` need a contrast of at
least 4.5:1 against `page` and `panel`, and so do `on_accent` against
`accent` and `play_text` against `play`. Heronite shifts a colour that falls
short, and a list refuses it. `theme check` tells you which pair fails.

### Variants and options

Variants are extra colour sets the user picks from. Each one changes only
the keys it lists:

```toml
[[variants]]
id = "midnight"
name = "Midnight"

[variants.palette.dark]
page = "#121a23"
accent = "#4fb3ff"
```

Options are switches or choices. Your layouts can read them (see
[Conditions](#conditions)), and they can change colours like a variant:

```toml
[[options]]
id = "warm"
label = "Warm accent"
type = "switch"
default = false

[options.on.palette.dark]     # the colours while it is on
accent = "#ff8a3d"
```

A choice is `type = "select"` with a `default` and its `[[options.choices]]`,
each an `id`, a `label` and, if you like, its own `palette`.

Up to 16 variants and 16 options.

### Recommended look and first view

`[look]` is the cover style you designed the theme for. The user applies it
with **Apply theme's recommended look**:

```toml
[look]
cover_corners = "soft"     # square, soft, round
density = "comfortable"    # comfortable, compact
cover_hover = "lift"       # none, lift, glow
cover_label = "none"       # auto, playtime, lastPlayed, status, title, none
cover_stores = false
cover_badges = false
```

`[start]` sets the view that opens when the user turns the theme on. After
that, their own choices stay, and when they turn the theme off (or pick
another), the views it set go back to what they had:

```toml
[start]
view = "focus"   # focus, grid or list
list = "rows"    # covers or rows in the Focus sidebar
```

Set `view = "list"` to open the Collection table. Its columns, order and
widths follow the user's preferences. The separate `list` option only
controls the sidebar in Focus.

### Grid and game panel

The optional `[grid]` table suggests the layout for Grid view. The user's
column and drawer choices and a non-default gap take precedence. If the
covers would be too small, the app fits fewer columns.

```toml
[grid]
columns = 8             # 2 to 16, or omit to fit automatically
gap = "tight"           # tight, normal or loose
drawer = "bar"          # reflow, overlay or bar
expanded_width = 1200   # API 2, whole logical px from 480 to 1600
```

`reflow` moves the covers to make space for a side panel. `overlay` floats
it over them. `bar` puts the selected game at the bottom. Expanding the bar
opens `drawer.xml` over the covers and reserves the compact bar's full row,
so the grid keeps the same height and scroll position. Keyboard
navigation keeps the selected row in view above the panel. The panel grows
up to `expanded_width` (804 by default), leaving a margin inside the window.
The collapsed bar keeps its own width.
Use `panel.width` in the layout to switch to two columns when they fit.

![Circuit in Grid view with the game bar expanded over the covers and space on both sides of the footer](../../assets/screenshots/desktop-theme-bar.webp)

### Hiding parts of Heronite

`[interface]` changes Heronite's own interface beyond its looks, while the
theme is on, whether or not it has `layouts/`. `hide` takes parts away;
`tabs` puts pages in the header as tabs (below):

```toml
[interface]
hide = ["view.quick_toolbar", "game.hltb", "card.caption"]
tabs = ["downloads", "stats"]
```

| Key | What it does |
| --- | --- |
| `hide` | a list of parts to take away: the same list as an extension's [`[[contributes.hide]]`](extensions.md#hiding-parts-of-heronite) (`action.play`, `nav.downloads`, `game.overview`, `card.title`, ...) |
| `tabs` | the pages of Heronite to put in the header as tabs, in order, by their [route names](extensions.md#route-names) (`downloads`, `stats`, `wine`, `emulators`, `recomps`, `software`, a store's page, `settings`) |

- A part that is not in the list, or one that always stays (the ☰
  button, the search box, the window's controls, Settings, Extensions and
  Add-ons, the Collection), makes the theme fail to load, with the list in
  the error. A part named twice counts once.
- A hidden widget takes no room in a layout, as a widget with nothing to
  show; Heronite's own screens leave it out too.
- It applies only while the theme is active, never in safe mode. Variants
  and options do not change it.
- Hiding is a matter of looks: a hidden Play button does not stop a launch
  started another way.

### Tabs in the header

`tabs` gives the desktop window a strip of tabs at the top, as some
launchers have ("Library, Downloads, Statistics"), instead of reaching
those pages through the ☰ menu only:

- The strip starts with a tab for the Collection, which Heronite adds by
  itself so the user can always get back: naming `collection` is an error
  that says so. Then come the theme's tabs, then those the running
  extensions add with [`[[contributes.nav_tabs]]`](extensions.md#tabs-in-the-header);
  a page named twice shows once. With no tab to show there is no strip.
- A name that is not a page of Heronite makes the theme fail to load, with
  the list in the error. A theme cannot name an extension's page
  (`ext:...`). A page named twice counts once.
- The tab of the page on screen is marked; a click opens the page as its
  ☰ menu row does. The `software` tab opens a menu under it instead, with
  the user's tools and the way to their page. A page hidden with `hide` (`nav.downloads`, ...) or not
  available on this system has no tab. A page an extension's page
  [takes the place of](extensions.md#taking-the-place-of-a-page) keeps its
  tab, with its own title and icon: the tab opens the extension's page, and
  is marked while it is on screen.
- The strip is in Heronite's own header between the ☰ button and the
  search field, and in the top bar of every other page, so the way back is
  always there. A layout of your own places it with the `nav.tabs` widget
  (`header.bar` has it already); without it the Collection shows no tabs,
  the other pages still do.
- In a narrow window the tabs that do not fit are left out from the end
  (the ☰ menu still lists every page); when not even the Collection's and
  one more fit, the strip goes away.
- Console mode does not show them: its tabs are a console theme's.

`[interface]` is new in the Heronite release after 2.2. Older ones leave
the table out with a warning ("unknown key interface left out"): they
hide nothing and show no tabs. A `shell.xml` that places `nav.tabs` does
not load there (`"nav.tabs" is not a shell widget`): a theme that must
also run on them uses `header.bar`, which shows the tabs where they are
supported.

### Fonts, icons and background

```toml
[fonts]
ui = { family = "Inter", file = "fonts/Inter.ttf" }
display = { family = "Noto Serif", file = "fonts/NotoSerif-Bold.ttf" }   # titles

[icons]
play_arrow = "icons/play_arrow.svg"
settings = "icons/settings.svg"

[background]
image = "images/background.webp"   # behind the window
vignette = 0.3                     # darkens the edges, 0 to 1
```

- **Fonts**: `ui` (interface), `display` (titles), `mono` (code). Four files
  at most, 2 MB each, static `.ttf` or `.otf` (not variable fonts). `family`
  must be the name stored in the font file. Include the font's licence in
  `LICENSE`.
- **Icons**: the key is the name of an icon in
  [`app/assets/icons`](../../app/assets/icons), with `_` instead of `-`. An
  icon is a single-colour SVG, 64 KB at most; the app paints it in the
  colour of the text around it.
- **Glass and shape**: `[glass]` controls the frosted panels
  (`border_alpha`, `highlight_alpha`, `shadow_alpha`). `[geometry]
  radius_scale` (0 to 1.5) makes every corner sharper or rounder.

API 2 adds two optional settings for layouts.

```toml
[geometry]
radius_scale = 0.75
control_radius = 6       # logical px, 0 to 24

[glass]
layout_opacity = 0.6     # 0.25 to 1
```

`control_radius` sets the corners of desktop controls such as Play, the
status picker and the view switch. Leave it out for their usual shapes.
The value is independent of `radius_scale`.

`layout_opacity` sets the tint of `<glass>` elements at the default
interface opacity. The user's opacity slider still works. High contrast,
solid panels and missing background art give a solid fill. Menus and
dialogs keep the app's own opacity.

## Layouts

Without a `layouts/` folder, the theme uses Heronite's own layout with your
colours. Each file you add replaces one part:

| File | What it lays out |
| --- | --- |
| `shell.xml` | The window: header, library and game page |
| `focus.xml` | The game page (Focus view) |
| `card.xml` | One cover in the library |
| `drawer.xml` | The game panel that opens in the grid |
| `page.xml` | [Frame a desktop page](desktop-api.md#frame-another-page), including an extension page (API 2) |

A layout arranges pieces the app draws. These pieces are called widgets:

```xml
<col flex="1" bg="$page">
  <panel bg="$panel" px="14" py="5">
    <widget id="header.bar" />
  </panel>
  <split flex="1">
    <panel width="380" bg="$panel">
      <widget id="library.panel" />
    </panel>
    <col flex="1">
      <widget id="focus.panel" />
    </col>
  </split>
</col>
```

### Elements

| Element | Use |
| --- | --- |
| `<col>` `<row>` | Children in a column or a row |
| `<stack>` | Children on top of each other (for art with text over it) |
| `<panel>` `<glass>` | A box; `glass` is frosted |
| `<scroll>` | Content that scrolls |
| `<split>` | Library and game page side by side; the user can drag the library's edge |
| `<tabs default="…">` `<tab id="…" label="@overview">` | Tabs; `@overview`, `@details`, `@screenshots`… use the app's translated names |
| `<when expr="…">` | Its children show only when the condition is true |
| `<widget id="…"/>` | A piece the app draws (see below) |
| `<image source="game.hero"/>` | `game.hero`, `game.cover`, `game.logo` or `theme:images/file.webp` |
| `<text value="…"/>` | Your own text (`size`, `weight="bold"`, `color`). API 2 adds `font` and `lines` |
| `<text template="{game.title}"/>` | Display one or more values (API 2) |
| `<button action="view.grid" icon="grid"/>` | [Native actions, local toggles and exposed commands](desktop-api.md#compose-controls-in-xml) (API 2) |
| `<meter field="game.score"/>` | Numeric fill with optional `max` and `color` (API 2) |
| `<defs>`, `<component>`, `<slot/>`, `<use/>` | [Reusable components with parameters](theme-components.md) (API 2) |
| `<spacer/>` `<divider/>` | Empty room, a thin line |

### Attributes

- **Size**: `width`, `height`, `min-w`, `max-w`, `min-h`, `max-h` in px or
  `full`. API 2 accepts percentages of the parent for `width` and `height`,
  for example `width="24%"`. `flex="1"` takes the room left.
- **Spacing**: `gap`, `padding`, `px`, `py`, `pt`, `pb`, `pl`, `pr`.
- **Alignment**: `align` (start, center, end, stretch), `justify` (start,
  center, end, between), `wrap="true"`.
- **Position** (inside a `<stack>`): `top`, `right`, `bottom`, `left`, or
  `inset="0"` to fill it.
- **Look**: `bg`, `border`, `border-top`…, `border-color`, `radius`,
  `opacity`, `clip="true"`, `shadow` (sm, md, lg).

In API 2, `<widget id="game.title" size="36" />` sets the title's font
size in logical px (16 to 72). Without `size`, it follows the window.
Titles wrap up to three lines. Allow room for a long title and a translated
status in a banner. When using `game.logo`, the app trims transparent
margins and adapts monochrome artwork to the scheme. Use `game.has_logo`
to fall back to the title.

**Colours** are your palette: `$page`, `$panel`, `$lift`, `$text`,
`$muted`, `$accent`, `$play`, `$border`, plus `$ink` (the text colour, for
faint lines) and `$bright` (white on dark, black on light). Add a
transparency after a slash: `$panel/55` is 55 %. Gradients:
`bg="gradient(180deg, $page/0, $page)"`.

**Corners**: a number in px, or `$card`, `$item`, `$tile`, `$drawer`,
`$full`. In `card.xml`, `$tile` follows the user's **Covers → Corners**
setting.

### Conditions

```xml
<when expr="window.width >= 1280 &amp;&amp; option.warm">
```

| Name | Value |
| --- | --- |
| `window.width` | The window's content width in logical px |
| `window.height` | The window's content height in logical px, including the app's header and excluding the window frame (API 2) |
| `panel.width` | Width available to this layout in logical px (API 2). The game page in `focus.xml`, drawer or expanded bottom bar in `drawer.xml`, one card in `card.xml` and whole window in `shell.xml`. |
| `scheme` | `'dark'` or `'light'` |
| `view.mode` | `'grid'` or `'list'` |
| `variant` | The variant's id, `''` for none |
| `option.<id>` | Your option's value |
| `game.selected`, `game.installed`, `game.playing`, `game.favourite` | true or false |
| `game.has_logo`, `game.has_hero` | The game has a logo, or hero art |
| `game.has_cover` | A cover is available or still loading (API 2) |
| `ext.<extension id>.installed` | The extension is installed and turned on (see [Using what extensions add](#using-what-extensions-add)) |
| `ext.<extension id>.<key>` | A value the extension publishes: true or false, a number or a text; nothing when it has none |

Combine them with `==`, `!=`, `<`, `<=`, `>`, `>=`, `&&`, `||`, `!` and
parentheses. In XML, write `&&` as `&amp;&amp;` and `<` as `&lt;`.

In API 2, [layout fields and local flags](desktop-api.md#compose-controls-in-xml)
can also drive conditions. Use `heronite-rs theme capabilities` to check
each target. Cards have their own template fields and keep the game flags
above for conditions.

All layouts see the same `window.height`. In `focus.xml` you can
shorten the banner on a laptop to keep the Play button in view.

```xml
<col>
  <when expr="game.has_hero &amp;&amp; window.height &lt; 800">
    <image source="game.hero" height="180" />
  </when>
  <when expr="game.has_hero &amp;&amp; window.height >= 800">
    <image source="game.hero" height="300" />
  </when>
  <widget id="game.play_button" />
</col>
```

Use `panel.width` to let the game page switch to one column when the user
widens the library. It accounts for the shell's spacing and borders and
stays the same inside nested rows and panels. Allow for the padding you
add in `focus.xml` itself.

```xml
<scroll flex="1">
  <when expr="panel.width >= 900">
    <row gap="24">
      <widget id="game.overview" flex="1" />
      <widget id="game.details" width="360" />
    </row>
  </when>
  <when expr="panel.width &lt; 900">
    <col gap="16">
      <widget id="game.overview" />
      <widget id="game.details" />
    </col>
  </when>
</scroll>
```

Wrap the entire cover column in `<when expr="game.has_cover">` to give
its space back to the other columns when the game has no artwork or all
sources have failed. The shell, Focus and drawer check the selected
game's `game.cover` image, including fallback artwork. A card checks
its own cover in the user's chosen shape. The placeholder never counts.
Testing the condition alone does not start a download.

### Widgets

| File | Widgets |
| --- | --- |
| `shell.xml` | `header.bar` (or its parts: `nav.menu_button`, `nav.tabs` (the [tabs](#tabs-in-the-header), nothing without any), `search.box`, `view.filter_button`, `view.quick_toolbar`, `view.filter_chips`, `view.mode_switch`, `status.pills`, `ext.header_actions` (the extensions' buttons and header widgets), `window.controls` (nothing while the user has the window buttons off)), `library.panel`, `focus.panel`, [`ext.region.toolbar` and `ext.region.footer`](widget-regions.md) (API 2) |
| `page.xml` | `page.content` (API 2). The standard page remains available if a branch omits it |
| `focus.xml` | `game.title`, `game.logo`, `game.meta_line`, `game.cover`, `game.hero_banner`, `game.play_button`, `game.install_health`, `game.play_stats`, `game.status_picker`, `game.action_buttons`, `game.rating`, `game.quick_facts`, `game.left_off`, `game.copies`, `game.overview`, `game.screenshots`, `game.media`, `game.details`, `game.dlc`, `game.hltb`, `game.achievements`, `game.timeline`, `game.related`, `game.links`; `game.left_column` is the app's whole left column; an extension's widget `ext:<extension id>.<widget id>`, and `ext.region.focus_panels` for the extensions' widgets you do not name |
| `card.xml` | `card.cover`, `card.title`, `card.caption`, `card.play_overlay`, `card.store_badges`, `card.category_badges`, `card.favourite_star`, `card.status_dot`, `card.install_progress`, `card.copies_badge`, `card.ext_badges` (the extensions' badges) |
| `drawer.xml` | `drawer.head` (the art, title and close button), `game.play_button`, `game.install_health`, `game.play_stats`, `game.status_picker`, `game.action_buttons`, `game.rating`, `game.quick_facts`, `game.left_off`, `game.copies`, `game.overview`, `game.screenshots`, `game.details`, `game.dlc`, `game.hltb`, `game.achievements`, `game.timeline`, `game.related`, `game.media`, `game.links`, `game.open_page_button`; an extension's widget `ext:<extension id>.<widget id>`, and `ext.region.drawer_panels` for the extensions' widgets you do not name |

The `view.mode_switch` widget shows Focus, Grid and List. Selecting the
active view opens its options. Give the widget room for translated labels.
It shows names alone when the icons and names do not fit together, then
falls back to three icons. Allow at least 95 logical pixels for the icons
and the active view's chevron.

The `game.hero_banner` widget defaults to 340 logical pixels high. Set its
`height` to choose a different crop, or set both vertical edges in a stack.
The height stays the same when a game's only artwork is a portrait cover.
Without any artwork it leaves a 120 px placeholder by default.

In API 2 both game layouts can show `game.play_stats` (time played, last
played and session count) and `game.install_health` (a warning and actions
when the installation needs attention). Put the latter near Play.
The drawer can also show `game.media` and `game.links`, available in Focus
since API 1.

`card.play_overlay` is the bar that slides up under the pointer with Play
at its right, as on Heronite's own covers: place it along the cover's foot,
`<col left="0" right="0" bottom="0">` in the `<stack>` with `card.cover`.

A widget with nothing to show (no achievements, no screenshots…) takes no
room. A box you style on the widget itself (`<widget id="game.details"
bg="$lift" padding="16"/>`) disappears with it. A tab whose widgets are all
unavailable drops out, and the remaining tab fills the area without a tab
bar when only one remains. If the selected tab disappears, Heronite uses
the default tab when available, then the first one with content.

Look at Heronite's own themes in
[heronite-addons-official](https://github.com/RafaelGoulartB/heronite-addons-official/tree/main/themes/desktop) for
complete examples.

### Using what extensions add

Extensions can [publish values](extensions.md#publishing-data) (a colour,
a switch, a game's rank) and [widgets](extensions.md#surfaces-hui). A layout
can show them, and stays the same theme without them: nothing in it needs an
extension to load or to look right.

**Conditions.** `ext.<extension id>.installed` is true while that extension
is installed and turned on. `ext.<extension id>.<key>` reads one of its values
(true or false, a number or a text):

```xml
<when expr="ext.hltb-pro.installed &amp;&amp; ext.hltb-pro.main_h >= 40">
  <text value="A long one" />
</when>
```

On the game page, the drawer and the window, a value of the game shown wins
over a value of the same name for every game. In `card.xml`, each cover reads
the values of its own game the same way. A ribbon for the gold tier, the
game's hours and a colour of the extension:

```xml
<stack>
  <widget id="card.cover"/>
  <when expr="ext.x.tier == 'gold'">
    <panel top="8" left="8" padding="4" radius="4" bg="$ext.x.tier_color">
      <text value="GOLD" size="11" weight="bold"/>
    </panel>
  </when>
  <text value="{ext.x.hours|hours}" bottom="8" right="8" color="$ext.x.tier_color"/>
</stack>
```

A cover whose game has no value shows nothing for it: the condition is
false and the text is empty. The badges an extension puts on covers are the
`card.ext_badges` widget.

Each condition on `ext.` values in `card.xml` is read for every game the
library shows. Keep them few: a cover reads its game's values in the first 16
only, and the ones after them read only the values for every game (`theme
check` warns). Texts and colours cost nothing more.

On Heronite 2.2 and older, a cover reads only the values for every game: such
a condition is false there and such a text empty.

**Colours.** `$ext.<extension id>.<key>` is a colour the extension publishes,
with a transparency after a slash as for your own (`$ext.aniki.accent/40`).
It works wherever a colour does, a gradient's stops included.

**Text.** In `<text value="…">`, `{ext.<extension id>.<key>}` is replaced by
the value. Add a format after a bar: `|number` (`12,345`), `|hours`
(`12.5h`), `|percent` (`87.5%`), `|date` (`2026-11-28`) or `|relative`
(`2d ago`): `value="Main story: {ext.hltb-pro.main_h|hours}"`.

**Widgets.** `<widget id="ext:<extension id>.<widget id>"/>` places one
widget of an extension in `focus.xml` or `drawer.xml`, framed as the page's
own sections (bare inside a box you style on it). It shows only there if the
extension lists that place in the widget's `targets`. The widgets you do not
name go where you put `ext.region.focus_panels` (in `focus.xml`) or
`ext.region.drawer_panels` (in `drawer.xml`), in the order the user chose in
Settings. Without that region, each one goes where its extension asks
(`default_anchor`, after or before one of the widgets of your layout), else
at the end of the layout (of its `<scroll>`, when the layout is one); to keep the extensions' widgets
to the places you name, turn that off in `theme.toml`:

```toml
[extensions]
auto_place = false
```

If you also write the extension, you can put [art behind the controls](hui-layout.md#background-images)
with `backgroundImage` on a HUI `card` or `layout`. Your theme places
the widget and sets its colours. The extension chooses the image, crop
and opacity. Check the widget in both the wide game page and the drawer.

In `shell.xml`, `ext.header_actions` (or `ext.region.header_actions`) is the
extensions' buttons beside the search field, with their header widgets.
`header.bar` holds it already.

**Without the extension.** When it is not installed or is turned off, when
extensions are off for the run, and in safe mode, there is nothing to read:

- `ext.<id>.installed` is false and every `ext.<id>.<key>` has no value: a
  condition on it is false (`!ext.<id>.installed` and `ext.<id>.<key> !=
  'x'` are true), and so is a comparison of a missing number.
- A `$ext.…` colour is your `$accent`, with its transparency.
- A `{ext.…}` text is empty.
- An extension's widget takes no room, nor does a region with no widget in
  it. A widget the user switched off in Settings → Appearance → Game
  sections, or one with nothing to show for this game, takes no room either.

A value the extension has not published yet (it publishes most of them
when it starts) reads as missing too; once published it shows without a
restart. A complete example, in `drawer.xml`:

```xml
<col flex="1">
  <widget id="drawer.head" />
  <scroll flex="1">
    <col px="18" pt="16" gap="12">
      <widget id="ext:aniki.tips" bg="$panel/55" radius="$tile" padding="14" />
      <when expr="ext.aniki.installed &amp;&amp; ext.aniki.ready">
        <panel bg="$ext.aniki.accent/30" radius="$tile" padding="10">
          <text value="Score: {ext.aniki.score|number}" weight="bold" />
        </panel>
      </when>
      <when expr="ext.aniki.tier == 'gold'">
        <text value="Gold tier" color="$ext.aniki.accent" />
      </when>
      <widget id="game.play_button" />
      <widget id="game.details" bg="$panel/55" radius="$tile" padding="14" />
      <widget id="ext.region.drawer_panels" />
    </col>
  </scroll>
</col>
```

`theme check` refuses a name that is not written as above (an extension id
or key in capitals, `$ext.aniki` with no key, a region in a layout that has
none), but it cannot know which extensions and keys exist: test with the
extension running (`heronite-rs --theme-dev my-theme --ext-dev
my-extension`) and without it.

## Pictures

- `preview.webp`: a static WebP, 960 × 600, 512 KB at most. `theme new`
  writes a placeholder: replace it with a screenshot of the theme
  in use. `preview-light.webp` is the same in the light scheme. On Linux
  with Hyprland, `scripts/theme-previews.sh <folder> <game>` captures both
  from Heronite with your own library.
- Images in `images/`: WebP, PNG or JPEG, 4 MB and 3840 × 2160 at most. No
  animations.

The whole package can be 16 MB at most.

## Sharing

[Publish compatible releases](catalog-releases.md) to keep earlier versions
installable when a new release needs a newer Heronite.

- **A file**: send the `.heronite-theme` file that `theme pack` writes.
- **A repository**: put the theme's folder in a public repository on
  GitHub, GitLab, Codeberg or Bitbucket. Anyone can install it with **☰ →
  Add-ons → Themes → From a repository…** and the repository's address. When the
  repository holds several themes, give the address of the theme's folder
  (`…/tree/main/my-theme`). Only the theme's files are taken.
- **Your own list**: publish an `index.json` in Heronite's format (the
  [heronite-addons](https://github.com/RafaelGoulartB/heronite-addons)
  scripts build one from entries: `scripts/addons.py build`) and serve it
  over https; users add
  its address with **Themes → Get more themes → Lists…**.
- **The Heronite list**: keep your theme in your own repository, commit its
  package (`theme pack`) or attach it to a release, and open a pull request
  on [heronite-addons](https://github.com/RafaelGoulartB/heronite-addons) that adds one small entry pointing to it
  (its `CONTRIBUTING.md` shows how). After a review it appears in **Get
  more themes**; every update is a new pull request.

A list needs `license` in `theme.toml`, a 960 × 600 preview and readable
colours.

Heronite checks every package before installing it: its files, sizes and
colours, that its layouts use only the elements above, and that its
pictures and icons hold nothing else. A theme cannot run code, reach the
network or read your files.
