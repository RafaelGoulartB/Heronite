# Making a console theme

A console theme changes how console mode looks: its tabs and their layouts,
the shelves, the covers, the background, the colours, the hints and the
menu. It is one JSON file, `console-theme.json`, and optionally its own
background picture. Nothing in it runs: Heronite only reads it.

## Quick start

You do not need to write the JSON by hand.

1. Open **Settings → Console mode**, pick the theme closest to what you
   want and press **All options**. Every change shows at once, in the
   picture beside the options and on the TV.
2. Press **New theme** to save it with a name, then **Export…** on its
   card. That writes the whole theme as JSON.
3. Make a folder named after your theme and turn the export into a
   package:

```text
my-console-theme/
  console-theme.json   required: the export, with the fields below
  preview.webp         required: a picture of the theme, 960 × 540
  images/              optional: its own background picture
  README.md            optional
  LICENSE              optional (or LICENSE.md, LICENSE.txt)
```

4. Check and pack it:

```sh
heronite-rs theme check my-console-theme   # lists anything wrong
heronite-rs theme pack my-console-theme    # writes my-console-theme-1.0.0.heronite-console-theme
```

On Flatpak, write `flatpak run app.heronite.Heronite` in place of
`heronite-rs`.

Anyone can install that file: drop it on **Settings → Console mode** (or on
the library), or choose it with **Import…** there. Heronite shows the theme,
where it comes from and what it changes before anything is installed.

[Dusk Shelves](https://github.com/RafaelGoulartB/heronite-addons-official/tree/main/themes/console/dusk-shelves)
is a small complete example.

## What the package adds to an export

An export already holds the theme. A package needs these fields to be
right:

```json
{
  "format": 1,
  "id": "my-console-theme",
  "name": "My Console Theme",
  "author": "Your name",
  "version": "1.0.0",
  "description": "What it looks like, in a sentence or two.",
  "license": "MIT",
  "homepage": "https://github.com/you/my-console-theme",
  "tags": ["dark", "carousel"]
}
```

- `id`: 2 to 40 lowercase letters, digits and dashes. Never change it: it
  is how updates find the theme. It cannot be a built-in theme's id
  (`classic`, `minimal`, `pulse`, `cinema`, `worlds`, `arcade`, `hub`,
  `living-room`).
- `name` up to 40 characters, `author` 64, `description` 300.
- `version`: `1.0.0`, `1.0.1`, `1.1.0`... Raise it for every release.
- `license` is required; `homepage` (https) and `tags` (up to 6 lowercase
  words) are optional.

### Its own background picture

An export carries its picture inside the JSON. In a package the picture is
a file: put it in `images/` and name it there, with the source set to the
theme's own picture:

```json
"background": { "source": "image", "image": "images/sky.webp" }
```

WebP, PNG or JPEG, 4 MB and 4096 px a side at most. Only `images/` is read.

## The options

Every key is optional: one left out keeps console mode's own value. The
editor writes them all, so the easiest way to learn a key is to change it
in **All options** and export.

| Key | What it sets |
| --- | --- |
| `tabs` | One or more tabs, each with a `name`, `layout`, `source` (`all`, `installed`, `favourites`, `status:<id>`, `category:<name>`, `platform:<system>`, `genre:<name>`…) and optional `sort` and `shelves` |
| `shelves`, `shelfLimit`, `dimOthers` | The shared rows of covers in Shelves, Cinema, Series X and Worlds. Use `statuses` for one row per status and `systems` for one per emulated system. |
| `hero` | the focused game's name or logo, facts and overview |
| `tiles` | `shape`, `fit` (`crop` by default or `whole` to show the full cover in its original proportions), `compactGrid`, `size`, `titles`, `badges`, `corners`, `focus` |
| `background` | `source` (`art`, `cover`, `screenshots`, `game-colour`, `solid`, `image`), `dim`, `blur`, `motion`, `image`, `silhouette` |
| `interface` | `accent`, `font`, `scale`, `clock`, `date`, `statusIcons` (controller, Bluetooth, network and battery), `tabBar`, `headings` |
| `colors` | `background`, `panel`, `text`, `muted`, `focusText`, `on` (`#rrggbb`) |
| `controls` | `hints`, `hintStyle`, `colourGlyphs`, `sounds`, `soundStyle` |
| `gamePage` | `classic`, `hero`, `tabs`, `sheet`, `showcase` |
| `menu` | the ☰ menu: `style`, `side`, `items` |
| `layouts` | each layout's own options (`gridPanel`, `gridPanelArt`, `carouselStyle`, `carouselReflect`, `spotlightSections`, `dashboard`...); `dashboard.art` is `art` (the game's art), `square` or `portrait` (covers of that shape) |
| `launch` | the screen while a game starts and the card when it ends |

The layouts are `shelves`, `spotlight`, `cinema`, `dashboard`, `grid`,
`wheel`, `carousel`, `xbox` (shown as Series X) and `worlds`.

### Game order by tab

In **Customize → Screens → Tabs (LB / RB)** or the [desktop theme editor](../../assets/screenshots/console-tab-sort.png),
expand a tab and choose **Sort**. For example, set `"source": "installed"`
and `"sort": "recentActivity"` to put newly added and recently played
games first. Each game uses the later of its date added and its last play.
Other values are `title`, `lastPlayed`, `playtime` and `dateAdded`.

- **Cinema, Spotlight, Carousel and Series X** sort the main row. Spotlight
  takes the first 40 games and Series X takes the first 12. Turning on
  **Series A–Z, then release date** in **Filters** rearranges that selection.
  Turn it off to see the tab's order again.
- **Grid, Wheel and Worlds** use the tab's order when opening a game list.
  With a tab order set, changing **Sort** in the filters affects only that
  list for the session. In Worlds the system and genre pickers keep their
  own order.
- **Shelves** and **Dashboard** have no tab sort. Individual shelves and
  widgets keep their own rules in every layout.

Omit `sort` for **Default order**. Carousel and Cinema's **Not played yet**
tab default to A–Z. The other main rows default to last played. Grid,
Wheel and Worlds inherit the library's saved sort.

### Rows for individual tabs

In **Customize → Screens → Shelves**, choose the tab under **Edit shelves for**
and turn on **Custom shelves**. This copies the shared rows once. Changing
their titles, order or visibility now affects only that tab. Turning the
option off discards its copy and reconnects the tab to the shared rows.
On desktop, open the theme editor in [**Settings → Console mode**](../../assets/screenshots/console-shelf-settings.webp)
and search for **Shelves** to find the same controls.

On a controller, press RT to rename a shelf, X to move it or LT to
remove it. The keyboard equivalents for LT and RT are Shift+Page Up
and Shift+Page Down. Leave a title blank to use the default name.

For example, this theme fragment gives the PlayStation 2 tab two rows.
The RPG tab inherits the shared rows. Each row only contains games that
match its tab's source, including when you open **View all**.

```json
{
  "tabs": [
    {
      "name": "PS2", "layout": "cinema", "source": "platform:PlayStation 2",
      "shelves": [{ "kind": "recent" }, { "kind": "genre:RPG", "title": "Quests" }]
    },
    { "name": "RPG", "layout": "shelves", "source": "genre:RPG" }
  ],
  "shelves": [{ "kind": "favourites" }, { "kind": "added" }]
}
```

Omit `shelves` on a tab to inherit. An empty array hides every shelf on that
tab. The theme's `shelfLimit` still controls the number of covers per row.

### Worlds

Pick the **Worlds** theme, or give any tab the `worlds` layout. The
picker groups the games in that tab’s `source`. For instance, a tab with
`"source": "installed"` counts only installed games. If you group copies,
one game can appear under two systems and still count once in a genre.

- Use left and right to choose a world, LT or RT to switch between
  systems and genres, and X to switch between the panorama and gallery.
  The genre list uses the games’ metadata. Games without a genre are
  still available under their system. Press Y here to search the whole tab.
- Press A to enter. LB and RB cycle through Home, All games and the
  second picker. If you entered a system, the second picker shows its
  genres. If you entered a genre, it shows the systems with that genre.
  A world with no matching shelves opens All games.
- Pick a second group to see the intersection. Y opens the usual search
  and filters. Clearing a filter keeps the world and the tab’s source.
  B returns to the previous picker.

With the game panel on the right, Worlds shows the focused game’s genre,
critic rating, release year and developer when available. The overview
uses the theme’s usual `hero.overview` option.

In the [desktop theme editor](../../assets/screenshots/console-worlds-settings.webp),
search for **World** to choose the starting group and artwork. The example
below opens the gallery of genres and shows the focused game beside its grid.

```json
{
  "tabs": [{ "name": "Worlds", "layout": "worlds", "source": "all" }],
  "layouts": {
    "worldAxis": "genres",
    "worldStyle": "gallery",
    "gridPanel": "right"
  }
}
```

`worldAxis` defaults to `systems` and `worldStyle` to `panorama`. Per-tab
shelves work here too. For different rows on particular systems, give
each one its own tab with a `platform:<system>` source.

On Linux, **Settings → Library → Combine PC and Linux games** shows native
Linux games under PC. `platform:PC` then includes them, and `platform:Linux`
still shows only the native ones.

### Layout options

A few options exist for themes that copy a console's look:

- `tiles.compactGrid` defaults to `false`. With `tiles.fit` set to `"whole"`,
  turn it on to align covers along the bottom of each row on Grid tabs.
  Each front cover sets its own width, so Adaptive grid ignores Shape
  (`tiles.shape`). Even in Landscape and Square themes, Grid tabs switch
  to front covers. Other layouts still use Shape. The normal cover has priority.
  If it is missing or unreadable, Grid tries the square and wide covers,
  skipping backgrounds. The side panel keeps its usual artwork. Worlds
  and **View all** on a shelf keep their fixed slots.
- `layouts.carouselStyle: "arc"`: the carousel as a cover flow across the
  screen, the covers turned towards the focused one, each with its
  reflection, and a silver plate for its name; with `tiles.header`, every
  cover sits in a case of the focus colour with its store on the strip;
- `controls.hintStyle: "panel"`: the hints in a box in the bottom-left
  corner instead of a bar;
- `controls.colourGlyphs`: A, B, X and Y in their classic colours;
- `interface.tabBar: "heading"`: the tab's name as the page's heading;
- `background.silhouette`: a large, faint controller behind the games.

[Green Arc](https://github.com/RafaelGoulartB/heronite-addons-official/tree/main/themes/console/green-arc)
uses all five.

## The preview

`preview.webp`: a static WebP, exactly 960 × 540, 512 KB at most. Take a
screenshot of console mode with your theme (a 16:9 window) and scale it
down.

## Limits

At most 32 files and 24 MB in all; `console-theme.json` 256 KB. Nothing
but the files above: no other folders, no links.

## Sharing

[Publish compatible releases](catalog-releases.md) to keep earlier versions
installable when a new release needs a newer Heronite.

- **A file**: send the `.heronite-console-theme` file that `theme pack`
  writes.
- **The Heronite list**: keep the theme's folder and its package in your
  own repository and open a pull request on
  [heronite-addons](https://github.com/RafaelGoulartB/heronite-addons/tree/main/themes/console)
  that adds one small entry pointing to them. After a review it appears in
  **Settings → Console mode → Get more themes**; every update is a new
  pull request.

Heronite checks every package before installing it: its files and sizes,
that its pictures are pictures, and that its id is not a built-in theme's.
A console theme cannot run code, reach the network or read your files.
