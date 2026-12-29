# Making a metadata source

A metadata source adds a site or a database that Heronite can ask about
games: descriptions, release dates, genres, covers and other pictures. It
shows in **Settings → Metadata** next to the built-in sources. The user can
turn it on or off, put it in their preferred order, give it settings such
as an API key, search and pin it, and it is asked by the same fetches,
updates and reviews as the others.

A source is a folder with two text files, shared as a zip of that folder:

```text
mysource/
  source.toml    what it is, what it fills, which sites it may reach
  source.js      how it finds a game and reads its details
  README.md      optional: what it does, for people
  icon.png       optional (or icon.svg)
```

Nothing else may be in the package: no other files, no folders, no links.
Limits: `source.toml` 64 KB, `source.js` 512 KB, `README.md` 64 KB, the
icon 256 KB, the zip 2 MB. In a zip the files sit at the top or in one
folder at the top. Everything Heronite shows about a source comes from
`source.toml`; no script runs to draw a screen.

Heronite's own sources are working examples, in
[heronite-addons-official](https://github.com/RafaelGoulartB/heronite-addons-official/tree/main/metadata):
`wikipedia` (simple, asked as a fallback), `vndb` (settings, names in
several scripts, adult pictures one by one, a service that asks clients to
slow down) and `dlsite` (finds games only by a product code, `[ids]
pattern`). Copies of the three are the tests' fixtures
(`crates/metadata-ext/tests/fixtures/sources/`).

## Quick start

1. Create the folder with the two files below.
2. In Heronite, open **Settings → Metadata → Install from a file…** and pick
   `source.toml`.
3. Open a game's metadata search and look for a game: your source answers
   with the others.
4. After a change, use **Update from a file…** on your source's row.

### source.toml

```toml
id = "exampledb"                  # lowercase letters, digits and single dashes, 2 to 40; never change it
name = "Example DB"               # 40 characters at most
version = "1.0.0"                 # raise it for each release
api = 1
author = "Your name"
kind = "details"                  # details, pictures or extras (see below)
description = "Games from Example DB."   # 300 characters at most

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

## source.toml in full

```toml
id = "exampledb"
name = "Example DB"
version = "1.2.0"                # semantic version
api = 1                          # the contract version it is written for
author = "Your name"
homepage = "https://example.org" # optional
kind = "details"                 # details | pictures | extras
adult = false                    # optional: a source about adult games
description = "Games from Example DB, the database of example games."

[provides]
fields = ["description", "releaseDate", "genres", "cover", "hero"]

[applies]                        # optional: every game, always asked
to = "all"                       # all | emulated | pc (not emulated) | steam (games with a Steam id)
# platforms = ["snes", "n64"]    # or: emulated games of these platforms
# stores = ["gog", "steam"]      # or: games of these stores
asked = "always"                 # always | fallback
# game_kind = { name = "Visual novels", signals = ["Visual Novel"] }   # for a fallback source

[ids]                            # optional: a code that names a game for sure
pattern = '\b(?:EX|EY)[0-9]{6,8}\b'
example = "EX01234567"

[network]
hosts = ["api.example.org", "*.cdn.example.org"]
images = ["images.example.net"]
rate = "2/s"                     # N/s or N/min; 1/s if left out; 10/s at most

[[settings]]                     # optional, 16 at most
key = "apiKey"                   # letters, digits and _, starting with a letter
label = "API key"
type = "secret"                  # text | secret | select | switch
required = true                  # the source is not asked while it is empty
help = "Get a key on your profile page."
link = "https://example.org/profile/api"

[[settings]]
key = "region"
label = "Region"
type = "select"
options = ["eu", { value = "us", label = "America" }]
default = "us"
```

- **id** must not be a built-in source's (`igdb`, `steam`, `store`,
  `lutris`, `playnite`, `launchbox`, `steamgriddb`, `libretro`,
  `webimages`, `howlongtobeat`, `steamtags`, `protondb`, `manual`, `keep`,
  `auto`). The user's settings for it are kept under this id.
- **kind**:

  | Kind | Use |
  | --- | --- |
  | `details` | Helps decide which game a game is (an unsure match sends it to the user's review), and fills its fields |
  | `pictures` | Only pictures: `cover`, `coverSquare`, `coverWide`, `hero`, `logo` |
  | `extras` | Fills fields beside the others; its match is used when it is sure, or the same game the details sources found, and it never sends a game to review |

- **fields**: `description`, `releaseDate`, `developers`, `publishers`,
  `genres`, `themes`, `gameModes`, `platforms`, `series`, `features`,
  `criticScore`, `ageRatings`, `cover` (the tall cover), `coverSquare`,
  `coverWide`, `hero` (the background) and `logo` (the title on a
  transparent background, for console mode). Anything else the script
  returns is ignored. A source's fields are taken after the sources already
  in a field's order; the user can move it like any source.
- **platforms**: the app's platform ids (`nintendo_super_nes`,
  `sony_playstation2`) or the names and short names it knows them by
  (`Super Nintendo Entertainment System`, `snes`, `ps2`). A name the app
  does not know is left out with a line in the log; a list with none it
  knows is refused.
- **asked = "fallback"**: asked only when no other online details source
  found the game for sure, when the record or the game's Steam tags carry
  its `game_kind` signal, when the game's title or folder has exactly one
  code of its `[ids] pattern`, when the game was already matched with it,
  or when the user asks it by name. Being asked does not put its fields
  first.
- **hosts**: a name (`api.example.org`), or `*.example.org` for its
  subdomains (not `example.org` itself: list both if needed). Requests are
  `https` only; write `http://old.example.org` to allow plain `http` to
  that host. No IP addresses, ports or paths.
- **adult = true**: every picture it gives counts as adult and is dropped
  unless the user allows adult covers.
- **name**, **author**, a setting's **label** and the other short texts
  are one line, with no control or invisible formatting characters (only
  `description` may have line breaks).
- Unknown keys are refused in `[network]` and for `api`; anywhere else they
  are left out with a line in the log, so a manifest for a later minor
  version of the contract still loads.

The script reads a setting with `ctx.settings.get("apiKey")`.

## The script

`source.js` is an ES module that exports `find` and `fetch`, and optionally
`test`. Each may be `async`.

### `find(game, ctx)` → hits

Heronite calls it to match a game (it takes the best hit and reads it with
`fetch`) and when the user searches by name (then `game` holds only the
typed `title`). `game` holds:

| Key | Value |
| --- | --- |
| `title` | The game's name |
| `year` | Its year, when the record knows it, else `null` |
| `platform` | An emulated game's platform id (`"nintendo_super_nes"`): the one its entry names, else what its ROM's extension, emulator or folders say; `null` for a PC game |
| `fileName` | An emulated game's ROM name with its extension (`"Super Metroid (Japan, USA) (En,Ja).sfc"`; for a boot file such as `EBOOT.BIN`, the folder that names it); another game's install folder; never a path |
| `store` | `steam`, `epic`, `gog`, `amazon`, `xbox`, `emulator`… or `null` |
| `ids` | Ids it already has: `{ steam: "620", igdb: "72" }`, and your `[ids]` code |
| `hashes` | ROM hashes by kind (`crc32`, `md5`, `sha1`), when the app has them |
| `fields` | For a pictures source: the fields asked, else `null` |

Nothing else about the user or their library is passed. Return up to 25
hits, best first (more are left out):

```js
{
  id: "12345",              // its id in your source; passed back to fetch, saved when pinned
  title: "Portal 2",        // its name as your source has it
  year: 2011,               // optional
  platform: "PC",           // optional
  thumb: "https://images.example.net/12345.jpg", // optional, on your hosts
  adult: true,              // optional: the thumb is adult
  altTitle: "ポータル2",     // optional: another name of it, shown beside the title
  confidence: 1,            // optional, 0..1
  matchedBy: { id: "steam" } // optional, see below
}
```

How sure a match is decides whether it is saved or sent to review:

- **By title** (the default): sure only when `title` or `altTitle` is the
  game's title once normalised the app's way (`ctx.normalize`), and
  `confidence`, when given, is at least 0.75. The record `fetch` returns
  should carry one of those names; another makes the match a guess.
  Several hits with the game's title are different games of one name: they
  are guesses, unless the game has a year and exactly one has that `year`.
- **`matchedBy: { id: "steam" }`**: found by one of `game.ids`. Sure, if
  the game has that id. For your `[ids]` code, sure only when the hit's
  `id` is that code.
- **`matchedBy: { hash: "md5" }`**: found by one of `game.hashes`. Sure, if
  the game has that hash.

A script cannot claim more: the app compares the titles.

### Product codes (`[ids] pattern`)

Some games carry a code that names them for sure: a DLsite product code
(`RJ01234567`) in a doujin game's title or folder, a disc's serial in a
dump's name. The app looks for the pattern in the game's `title` and
`fileName` (`_` counts as a space). When it finds exactly one code, the
script gets it as `game.ids.<your id>`, in upper case; two different codes
pass none. A code typed in the search is passed the same way, and for a
fallback source one code is also a reason to ask it.

The pattern is checked when the source is installed or loaded, and refused
with the rule it breaks:

- Rust `regex` syntax, 200 characters at most, ASCII mode: letter case is
  ignored, and `\b`, `\d`, `\w` are ASCII (a code against Japanese text is
  found). Nothing may match any character: no `.` or `[^…]`.
- It starts and ends with a word boundary around the whole pattern (`\b`,
  `\b{start}`, `\b{end}`): write `\b(?:RJ|BJ)[0-9]{6}\b`, not
  `\bRJ[0-9]{6}\b|\bBJ[0-9]{6}\b`.
- After the first boundary comes a literal prefix of two ASCII letters or
  more, or a few of them (`RJ`, `(?:RJ|BJ|VJ)`, `[RBV]J`), never a class
  such as `[A-Z]{2}`.
- What it matches is 4 to 64 bytes: every repeat has an upper bound
  (`{6,8}`, not `+`, `*` or `{6,}`).

`example` is a code the pattern finds, whole; the installer and the gallery
show it ("Recognises codes like RJ01234567"), never the pattern. One
pattern per manifest.

### `fetch(id, ctx)` → record

Returns the details of the hit the user or Heronite picked, or `null`.
Every key is optional; what the manifest does not provide is left out.

| Key | Value |
| --- | --- |
| `title` | Its name |
| `description` | Plain text (HTML tags are removed), 2000 characters at most; also the fallback for older hosts |
| `descriptionHtml` | Optional formatted description, preferred over `description` on hosts that support it; see below |
| `releaseDate` | `"YYYY-MM-DD"`, `"YYYY-MM"` or `"YYYY"` (`ctx.date.parse` helps) |
| `developers`, `publishers`, `genres`, `themes`, `gameModes`, `platforms`, `features` | Lists of names, 12 at most, 100 characters each |
| `series` | A name |
| `score` | 0 to 100 (the `criticScore` field) |
| `ageRatings` | `[{ system: "esrb", rating: "E10+", descriptors: ["Fantasy Violence"] }]` |
| `websites` | Addresses |
| `images` | `{ kind, url }`, kind `cover`, `background` or `logo`; a cover may add `shape: "square"` or `"wide"`; `adult: true` hides one unless the user allows adult pictures |

For a full formatted description (new in the release after 2.5.0), return
both `description` (a short plain text fallback for older hosts) and
`descriptionHtml` (an HTML fragment).
Both belong to the same `description` field in `[provides]` and obey the
usual field selection, source priority and manual-edit rules. No other
permission is needed.

```js
return {
  title: "Example game",
  description: "An adventure in a distant world.",
  descriptionHtml: "<p>An adventure in a <strong>distant world</strong>.</p><h2>Gameplay</h2><p>Explore at your own pace.</p>"
};
```

The formatted fragment may contain up to 64 KiB of UTF-8, 2,048 tags and
32 nested tags. Use balanced, lower-case, attribute-free tags:
`p`, `div`, `h1`–`h6`, `ul`, `ol`, `li`, `b`, `strong`, `i`,
`em`, `u`, `s`, `del`, and `br` (also `br/` or `br /`).
Escape literal less-than signs as `&lt;`. Images, links with attributes,
scripts, styles and other tags are not accepted; keep link text in the
description and put game links in `websites`. Invalid or oversized fragments
fall back to `description` rather than storing partial or unsafe markup.
Older hosts ignore `descriptionHtml` and use the original plain-text field.

Both kinds of list use bullets. Keep one item per `li`. Paragraphs and
line breaks inside an item become spaces. Prefer Unicode text or numeric
entities for punctuation. The named entities are `amp`, `lt`, `gt`, `quot`,
`apos`, `nbsp`, `mdash`, `ndash`, `hellip`, `trade`, `reg` and `copy`.
Unknown names stay as written. Use tabs, carriage returns and newlines
only for whitespace. Other control characters, bidirectional overrides,
embeddings and isolates cause fallback, even when encoded as entities.
Ordinary joining and direction marks are supported.

Pictures must be `https` addresses (or `http` where the manifest allows
it) on the manifest's `hosts` or `images`; others are left out. The first
picture of each kind and shape is used. The app downloads them, now or
later, from public addresses only, checking every redirect.

### `test(ctx)`

Optional. Adds a **Test** button to the source's settings. Return `true`
when the source works with the user's settings, or a short text that says
what is wrong.

### `ctx`

```js
const r = await ctx.http.get("https://api.example.org/search", {
  query: { q: game.title },              // added to the address
  headers: { Authorization: "Bearer " + ctx.settings.get("apiKey") },
});
r.status;   // 200 (an HTTP error status is not an exception)
r.url;      // the address after redirects
r.headers;  // { "content-type": "...", ... } (lowercase names)
r.text;     // the body as text
r.json();   // the body parsed as JSON

await ctx.http.post(url, { json: { ... } });        // or form: { ... }, or body: "..."

const doc = ctx.html.parse(r.text);    // a read-only HTML document
doc.text("h1.title");                  // text of the first match (spaces squashed), or null
doc.attr("img.cover", "src");          // an attribute of the first match, or null
doc.all("ul.genres li").map((li) => li.text());   // each match: text(), attr(name), all(sel), html()

ctx.settings.get("region");    // its own settings only
ctx.date.parse("April 18, 2011");   // "2011-04-18"; also "2011-04", "18 Apr 2011", "April 2011"...; or null
ctx.normalize("Pokémon: Red!");     // the title the way Heronite compares titles
ctx.language;                  // the interface language: "en", "pt-BR", "de"...
ctx.log("found 3 pages");      // a line in Heronite's log, tagged with the source's id
throw ctx.unreachable("busy"); // the service cannot be asked now (see below)
```

Requests carry Heronite's user agent (a script cannot set `User-Agent`,
`Host` and the like), go out at the manifest's rate, and follow redirects
only to its hosts.

**Unreachable is not a failure.** A request that cannot reach the service
(offline, DNS, timeout) throws; when the call ends with that error, the
lookup counts as unreachable: the game is asked again later and it never
counts towards "Stopped after errors". When the service answers but cannot
be asked now (a 429, a 503), throw `ctx.unreachable(message)` for the same
outcome; `r.headers["retry-after"]` says how long it asked to wait. Only
those errors, thrown and not caught, count this way: an error of the
script's own is a failure. A request whose turn at the manifest's rate
would come after the call's time is not sent, so a slow rate (`2/min`)
makes calls wait their turn, never fail.

## Limits

Each call of an exported function may use:

| What | Limit |
| --- | --- |
| Time, requests and waits included | 10 s |
| Memory of the script's engine | 32 MB |
| Stack (recursion) | 1 MB |
| Requests (each redirect counts) | 12 |
| One answer's size / all the call's answers | 2 MB / 6 MB |
| Time of one request | 8 s (never more than the call has left) |
| Log lines | 20 |
| Hits of `find` | 25 |
| Data returned | 100,000 values, 8 MB of text, 32 levels deep |
| A request's address / its headers, query and form | 8 KB / 64 KB |
| HTML documents parsed | 8, 8 MB and 200,000 tags together; 4 MB each |

Going over a limit ends the call: the source answers "not found" for that
game and the fetch goes on with the others. After 5 failures in a row the
source is stopped: Settings shows "Stopped after errors" with the last
error, until the user switches it on again or installs an update. Messages
and the log show addresses without their query, which may hold a key.

Running out of memory ends the call, even after an `await`. A script
cannot catch this error with `try`/`catch`.

The time limit holds at the module's top level too. Some work cannot be
interrupted (a loop inside one of the engine's built-in functions, parsing
a document nested tens of thousands of levels deep): the app waits 2 s
past the limit, then stops the source and leaves that thread running until
it ends or the app quits, at most one per source and three in all.

## What a source can and cannot do

The script runs in QuickJS, an embedded JavaScript engine, in a sandbox of
its own:

- It can send `GET` and `POST` requests to the hosts its manifest lists,
  at its rate. It cannot reach any other host, an IP address, a port, a
  name that leads to this computer or the local network (a name is
  resolved once, and a name with any address that is not public is
  refused), or an address with a user and password. Its pictures are
  downloaded the same way.
- It can read its own settings. It cannot read Heronite's settings, other
  sources' keys, the user's library or files, or anything beyond the game
  it is asked about.
- It has no file system, processes, sockets, timers, `eval`, `import`,
  `fetch` or `XMLHttpRequest`: only standard JavaScript and `ctx`.
- Each lookup runs in a fresh engine thrown away afterwards: two lookups
  never share anything.
- What it returns is checked like the built-in sources' answers: plain
  text, capped lengths and lists, real dates, pictures only from its hosts,
  only the fields its manifest provides.

What a user should still know: it sends what it is given (the game's
title, ids) and what they enter in its settings, keys included, to its
hosts; a `*.example.org` host is every subdomain; its author can change it
in an update (the installer says so when an update comes from someone else
or reaches new hosts, and asks before saved settings go to it); and the
author's name is the author's own word.

## Installing, updating, removing

The installer shows what the source is, what it fills, who it is for,
where it connects, its settings, whether it is about adult games, where it
comes from and the package's SHA-256, and installs that package by its
SHA-256 (a file that changed in between is refused). An installed source
starts switched on, in `extensions/metadata/<id>/` of the data folder with
an `install.json` (when, from where, its SHA-256, its list).

A newer version replaces the files and keeps what the user set; the same or
an older one asks first. Removing a source keeps its settings for a later
install, unless the user chooses to forget them. In Settings → Metadata an
installed source shows "Extension · 1.2.0" beside its name, with "Update
from a file…" and "Remove"; under the sources, "Get more sources" opens the
gallery of the lists.

## Sharing

[Publish compatible releases](catalog-releases.md) to keep earlier versions
installable when a new release needs a newer Heronite.

- **A file**: zip the folder. Users install the zip (or the folder's
  `source.toml`) with **Install from a file…**.
- **The Heronite list**: keep the source in your own repository and open a
  pull request on [heronite-addons](https://github.com/RafaelGoulartB/heronite-addons)
  that adds `metadata/entries/<id>.json`: you as owner, your repository,
  and its two files by an address pinned to a commit with their SHA-256
  (its `CONTRIBUTING.md` shows one). Its checks download and check them, a
  maintainer reviews the script and the sites it reaches, and once merged
  it appears in **Get more sources**. Every update is a new pull request.
- **Your own list**: publish an `index.json` (below) over `https`; users
  add its address with **Get more sources → Lists…**. heronite-addons'
  `scripts/addons.py` builds one from entries.

Nothing updates by itself: a source whose list offers a newer version is
flagged in the gallery ("Updates"), and the user installs it. Being on a
list means only that the files are the ones the list names: Heronite's own
list holds what a pull request merged; a list someone adds is kept by
whoever publishes it.

### The list format

```json
{
  "index": 1,
  "type": "metadata",
  "name": "Heronite",
  "extensions": [
    {
      "id": "wikipedia",
      "name": "Wikipedia",
      "version": "1.0.0",
      "api": 1,
      "author": "Heronite",
      "homepage": "https://www.wikipedia.org",
      "kind": "details",
      "adult": false,
      "description": "The first paragraphs of the game's Wikipedia article, in your language when there is one.",
      "fields": ["description", "releaseDate"],
      "applies": { "to": "all", "asked": "fallback" },
      "hosts": ["*.wikipedia.org"],
      "images": [],
      "settings": [{ "label": "API key", "required": true }],
      "files": {
        "source.toml": { "url": "https://raw.githubusercontent.com/<owner>/<repo>/<commit>/wikipedia/source.toml", "sha256": "5d12…", "size": 659 },
        "source.js": { "url": "https://raw.githubusercontent.com/<owner>/<repo>/<commit>/wikipedia/source.js", "sha256": "3825…", "size": 3199 }
      }
    }
  ]
}
```

- `index` is the format's version (a later one is refused); `type` is
  `"metadata"` (optional for a list written by hand); `name` is optional.
- Each entry copies its manifest: `id`, `name`, `version`, `api`, `author`,
  `homepage`, `kind`, `adult`, `description`, `fields`, `applies`, `ids`
  (only `example`), `hosts`, `images` and each setting's `label` and
  `required`. An entry whose `api` is higher than the app's is listed but
  cannot be installed.
- `files` gives `source.toml` and `source.js` (an `https` address, the
  SHA-256 in lowercase hex, the size); or `package` (`{ url, sha256, size }`,
  a zip up to 2 MB). `repo` (where its code is) and `license` are optional.
- Installing downloads the files, checks their SHA-256 and size, and the
  manifest must be what the entry says (same id, version and kind, no
  other field, host or adult flag); otherwise nothing is installed.
- The list is read strictly: `https` addresses, valid ids that are not a
  built-in source's, each id once, at most 500 entries and 1 MB. One wrong
  entry refuses the whole list.
- A list can also be a file on this computer (the path of an `index.json`,
  or a `file://` address): each entry's files are read from
  `<its folder>/<id>/`, their SHA-256 and sizes checked all the same. What
  is installed from it is updated only by that list.

Heronite always reads its own list, `metadata/index.json` of
heronite-addons (Heronite 1.7 and 1.8 read a copy in this repository,
`extensions/metadata/index.json`). The last good copy of each list is kept
in `store_cache/extensions/metadata/`, so the gallery opens offline.

## Trying a source

Run it against a game with the real network and a throw-away data folder:

```sh
cargo run -p heronite-metadata-ext --example run -- path/to/mysource inspect
cargo run -p heronite-metadata-ext --example run -- path/to/mysource find "Portal 2" --steam 620 --language pt-BR
cargo run -p heronite-metadata-ext --example run -- path/to/mysource find "Super Metroid" --platform snes --file "Super Metroid (Japan, USA) (En,Ja).sfc"
cargo run -p heronite-metadata-ext --example run -- path/to/mysource search "Portal"
cargo run -p heronite-metadata-ext --example run -- path/to/mysource fetch 12345 --set apiKey=...
cargo run -p heronite-metadata-ext --example run -- path/to/mysource test
```

`find` prints the candidate the app would merge and how the match was
found. `RUST_LOG=info` shows the script's `ctx.log` lines and errors. The
path may be the folder or its zip.

To try it through the gallery: with a clone of heronite-addons next to
this repository, `python3 scripts/addons.py mirror mirror` there writes the
lists with their files beside them, and a debug build reads
`mirror/metadata/index.json` as Heronite's list. Any build reads another
list with `HERONITE_EXTENSIONS_INDEX` set to its address or the path of an
`index.json`. For tests in this repository,
`crates/metadata-ext/tests/integration/` serves recorded answers to a
source via `crates/metadata-ext/tests/support/mod.rs` (`endpoints`).

## Versions of the contract

`api` is the version of everything this page describes. A build reads
manifests of its version and older ones; a higher one is refused at
install ("made for a newer Heronite") and, once installed, shows as "Could
not be loaded". Additions old scripts do not notice (a new `ctx` helper, a
new optional key, such as `ctx.unreachable`, `altTitle`, `[ids]`) do not
change the number; a change that would break a script does. Version 1 is
the first.
