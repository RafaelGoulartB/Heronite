# Making a metadata source

A metadata source adds a site or a database that Heronite can ask about
games: descriptions, release dates, genres, covers and other pictures. It
shows in **Settings → Metadata** next to the built-in sources. The user can
turn it on or off, put it in their preferred order and give it settings
such as an API key.

A source is a folder with two files:

```text
mysource/
  source.toml    what it is, what it fills, which sites it may reach
  source.js      how it finds a game and reads its details
  README.md      optional
  icon.png       optional (or icon.svg), 256 KB at most
```

## Quick start

1. Create the folder with the two files below.
2. In Heronite, open **Settings → Metadata → Install from a file…** and pick
   `source.toml`.
3. Open a game's metadata search and look for a game: your source answers
   with the others.
4. After a change, use **Update from a file…** on your source's row.

### source.toml

```toml
id = "exampledb"                  # lowercase letters, digits and dashes; never change it
name = "Example DB"
version = "1.0.0"                 # raise it for each release
api = 1
author = "Your name"
kind = "details"                  # details, pictures or extras (see below)
description = "Games from Example DB."

[provides]
fields = ["description", "releaseDate", "developers", "genres", "cover", "hero"]

[network]
hosts = ["api.example.org"]       # the only sites the script may call; "*.example.org" allowed
images = ["images.example.org"]   # where its pictures may come from
rate = "2/s"                      # at most 2 requests a second
```

### source.js

```js
// The games your source may be, best first.
export async function find(game, ctx) {
  const r = await ctx.http.get("https://api.example.org/search", { query: { q: game.title } });
  if (r.status !== 200) return [];
  return r.json().results.map((g) => ({ id: String(g.id), title: g.name, year: g.year }));
}

// The details of one game, or null.
export async function fetch(id, ctx) {
  const r = await ctx.http.get(`https://api.example.org/games/${id}`);
  if (r.status !== 200) return null;
  const g = r.json();
  return {
    title: g.name,
    description: g.summary,
    releaseDate: g.released,          // "2011-04-18", "2011-04" or "2011"
    developers: g.developers,
    genres: g.genres,
    images: [
      { kind: "cover", url: g.cover_url },
      { kind: "background", url: g.art_url },
    ],
  };
}
```

## What a source fills

`kind` decides how Heronite uses the source:

| Kind | Use |
| --- | --- |
| `details` | Helps decide which game is which, and fills its fields |
| `pictures` | Only pictures: `cover`, `coverSquare`, `coverWide`, `hero`, `logo` |
| `extras` | Fills fields beside the others, without deciding which game it is |

`[provides] fields` lists what it fills: `description`, `releaseDate`,
`developers`, `publishers`, `genres`, `themes`, `gameModes`, `platforms`,
`series`, `features`, `criticScore`, `ageRatings`, `cover`, `coverSquare`,
`coverWide`, `hero` (the background art) and `logo`. Anything else the
script returns is ignored.

### Which games it is asked about

By default every game, every time. To narrow it, use one of `to`,
`platforms` or `stores`:

```toml
[applies]
to = "emulated"                # all, emulated, pc or steam
# platforms = ["snes", "n64"]  # or: emulated games of these platforms
# stores = ["gog", "steam"]    # or: games from these stores
asked = "fallback"             # only when the other sources did not find the game
```

### Settings

```toml
[[settings]]
key = "apiKey"
label = "API key"
type = "secret"            # text, secret, select or switch
required = true
help = "Get a key on your profile page."
link = "https://example.org/profile/api"
```

The script reads it with `ctx.settings.get("apiKey")`.

## The script

`source.js` exports `find` and `fetch`, and optionally `test`. Each may be
`async`.

### `find(game, ctx)`

Heronite calls it to match a game, and when the user searches by name.
`game` holds:

| Key | Value |
| --- | --- |
| `title` | The game's name |
| `year` | Its year, when known |
| `platform` | An emulated game's platform (`"nintendo_super_nes"`), else `null` |
| `fileName` | The ROM's or the install folder's name, never a path |
| `store` | `steam`, `epic`, `gog`… or `null` |
| `ids` | Ids it already has: `{ steam: "620", igdb: "72" }` |

Return up to 25 results, best first:

```js
{ id: "12345", title: "Portal 2", year: 2011, thumb: "https://images.example.org/12345.jpg" }
```

A match counts as sure only when the result's `title` is the game's name.
If you found it by an id the game already has, say so with
`matchedBy: { id: "steam" }` and it counts as sure too. Unsure matches go to
the user's review.

### `fetch(id, ctx)`

Returns the details of the result the user or Heronite picked, or `null`.
Every key is optional:

| Key | Value |
| --- | --- |
| `title` | Its name |
| `description` | Plain text, 2000 characters at most |
| `releaseDate` | `"YYYY-MM-DD"`, `"YYYY-MM"` or `"YYYY"` |
| `developers`, `publishers`, `genres`, `themes`, `gameModes`, `platforms`, `features` | Lists of names |
| `series` | A name |
| `score` | 0 to 100 (the `criticScore` field) |
| `ageRatings` | `[{ system: "esrb", rating: "E10+" }]` |
| `websites` | Addresses |
| `images` | `{ kind, url }`, where kind is `cover`, `background` or `logo`; a cover may add `shape: "square"` or `"wide"`; `adult: true` hides it unless the user allows adult pictures |

Pictures must be `https` addresses on your `hosts` or `images`.

### `test(ctx)`

Optional. Adds a **Test** button to the source's settings. Return `true`
when the source works with the user's settings, or a short text that says
what is wrong.

### `ctx`

| Call | Does |
| --- | --- |
| `ctx.http.get(url, { query, headers })` | A request; `post(url, { json })` too |
| `r.status`, `r.text`, `r.json()`, `r.headers` | The answer |
| `ctx.html.parse(text)` | An HTML page you read with `text(selector)`, `attr(selector, name)`, `all(selector)` |
| `ctx.settings.get(key)` | One of your settings |
| `ctx.date.parse("April 18, 2011")` | `"2011-04-18"` |
| `ctx.normalize(title)` | The name the way Heronite compares names |
| `ctx.language` | The interface language: `"en"`, `"pt-BR"`… |
| `ctx.log(text)` | A line in Heronite's log |
| `throw ctx.unreachable(text)` | The site is busy or down: try later, not an error |

## Limits

The script runs in a sandbox. It can call only the sites in `[network]`,
over `https` (or `http`, for a host written `http://…`). It cannot read
files, the user's library or other sources' settings. It gets only the game
it is asked about.

Each call has 10 seconds and 12 requests. A source that fails 5 times in a
row is stopped until the user turns it on again.

## Sharing

- **A file**: zip the folder. Users install the zip with **Install from a
  file…**.
- **Your own list**: publish an `index.json` that names your sources. Users
  add its address with **Get more sources → Lists…**.
- **The Heronite list**: keep your source in your own repository and open a
  pull request on [heronite-addons](https://github.com/RafaelGoulartB/heronite-addons) that adds one small entry
  pointing to it (its `CONTRIBUTING.md` shows how). After a review it
  appears in **Get more sources**; every update is a new pull request.

Heronite's own sources are working examples:
[`wikipedia`](https://github.com/RafaelGoulartB/heronite-addons-official/tree/main/metadata/wikipedia) (simple) and
[`vndb`](https://github.com/RafaelGoulartB/heronite-addons-official/tree/main/metadata/vndb) (settings, fallback, adult
pictures). Every rule and limit is in the
[full reference](metadata-reference.md).
