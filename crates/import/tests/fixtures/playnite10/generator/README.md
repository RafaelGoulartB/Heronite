# Playnite 10 golden library

`Program.cs` writes everything in `../` (the fixture of
`crates/import/tests/playnite_migration.rs`) with the real LiteDB 4.1.4 engine,
the version Playnite 10 ships, mapped the way Playnite maps its collections.
Nothing built is committed: no binaries, no NuGet packages, no pictures (the
test makes its PNGs, the 3 MB background included).

## Try the ZIP importer

From the repository root, run this with Python 3.8 or later and a new or empty output
directory. The script uses the checked-in LiteDB files and Python's standard
library. On Windows, `py -3` also works in place of `python3`.

```sh
python3 scripts/playnite-backups.py target/playnite-backups
```

Open **Settings → Connected apps → Other launchers → Choose ZIP…** in a
throwaway Heronite profile. Check the count and filters before importing.

| File | Expected result |
|---|---|
| `PlayniteBackup-2026-01-02-03-04-05.zip` | The Playnite 10 backup layout with Windows separators, `libraryfiles` artwork and `extensiondata` Game Activity sessions. With both filters on, a fresh Collection gains 23 games including 3 favourites and 2 hidden games. |
| `PlayniteBackup-library-only.zip` | The same 23 games with metadata and total play time. Import the full ZIP afterwards to add the missing pictures and sessions. |
| `Playnite-portable.zip` | A zipped portable folder with `Playnite/library/files` and `Playnite/ExtensionsData`. Importing it after the full backup adds no duplicates. |
| `Playnite-settings-only.zip` | Rejected because the game library is missing. |

The full backup includes 18 covers, 10 backgrounds and 9 valid sessions.
Matching covers and backgrounds have the same number in the bottom right.
Turning both filters off selects 12 games on either platform.

The importer leaves new games uninstalled, keeps existing launch settings and
never enables sync. The automated tests build their own archives from the
same fixture and run without Python or Playnite.

```sh
cargo test -p heronite-import --test playnite_migration
```

## Regenerating the LiteDB fixture

You need a .NET runtime (8 or later), and two NuGet packages, unpacked (a
`.nupkg` is a zip) anywhere outside the repository:

| Package | Version | sha256 of the `.nupkg` |
|---|---|---|
| `LiteDB` | 4.1.4 | `5a9a882396e274a42376d9a636788cd826f8755d9df1a285bea9cab12b2a22bd` |
| `Microsoft.Net.Compilers.Toolset` (Roslyn, only to compile without an SDK) | 4.12.0 | `fe24ef31a6ffcb7c49383d2fd362763dee291ad9b9d98cc0c19ef80203b99ebc` |

```sh
R=/usr/share/dotnet/shared/Microsoft.NETCore.App/<version>   # the runtime's assemblies
CSC=<roslyn>/tasks/netcore/bincore/csc.dll
cp <litedb>/lib/netstandard2.0/LiteDB.dll .                  # in a scratch folder
refs=$(ls $R/*.dll | grep -v -e Native -e mscorlib.dll -e Microsoft.VisualBasic.dll | sed 's/^/-r:/')
dotnet $CSC -nologo -nostdlib -target:exe -out:Generator.dll -langversion:latest \
  -nowarn:CS1701,CS8632 $refs -r:LiteDB.dll <repo>/crates/import/tests/fixtures/playnite10/generator/Program.cs
echo '{"runtimeOptions":{"tfm":"net10.0","framework":{"name":"Microsoft.NETCore.App","version":"10.0.0"}}}' \
  > Generator.runtimeconfig.json   # the runtime's major version
TZ=UTC dotnet Generator.dll <repo>/crates/import/tests/fixtures/playnite10
```

With a .NET SDK, a console project with `PackageReference LiteDB 4.1.4` and
this `Program.cs` should do the same (not tried).

It replaces only what it writes (`library/`, `crash/`, `ExtensionsData/`,
`config.json`, `expected.json`), never `generator/`.

## Deterministic

Running it twice gives the same bytes. Ids come from a seeded `Random`, every
date is fixed, and `TZ=UTC` is required (it refuses to run otherwise: LiteDB 4
stores dates as local time converted to UTC). LiteDB's index skip lists draw
their levels from an unseeded `Random` (`IndexService._rand`); the generator
seeds it by reflection on each open, so the index pages come out the same.

## What it writes

- `library/`: `games.db` and the files of named items Playnite 10 keeps
  (`genres`, `companies`, `tags`, `features`, `categories`, `platforms`,
  `series`, `ageratings`, `regions`, `sources`, `emulators`,
  `completionstatuses` with its `CompletionStatusSettings`),
  `database.json`, and Playnite's mapper settings (no null values, empty
  strings as null, `ReleaseDate` as text, `Id` as `_id`). The games cover
  scenarios S1–S8: a rich standalone game whose 12 KB description sits on extend
  pages that are not in order (pages of deleted games were reused); games
  that are not installed; installed games without a folder; emulated games
  (a 120-ROM collection); store games of every store; custom, localized,
  deleted and empty statuses; hidden games; edge values (`DateTime.MinValue`,
  BSON dates, year-only releases, `UserScore` 0/5/100, an unnamed game); and
  deleted games.
- `config.json`: a portable Playnite's (UTF-8 BOM, `{PlayniteDir}\library`).
- `ExtensionsData/…/GameActivity/`: Game Activity's session files (BOM and
  not, the legacy `ItemsDetails` layout, localized default-action names, a
  0-second and an underflowed session, a corrupt file, a deleted game's).
- `crash/`: `games.db` as a write cut short leaves it. The last write upserts
  three games in one transaction (v1 → v2). LiteDB 4.1.4 appends the old
  pages of a transaction (its journal) after the new last page, sets the
  header's recovery byte (offset 4095), writes the pages, clears that byte
  and truncates the journal. The files are built from LiteDB's own v1 and v2
  bytes:
  - `games_crash_uncommitted.db`: v1, grown to v2's last page, the journal
    after it, recovery byte 0 (cut before the header was written): reads as
    v1;
  - `games_crash_midwrite.db`: the same with v2's header, its recovery byte
    set, and the first half of the other changed pages written: LiteDB rolls
    it back to v1;
  - `games_crash_untruncated.db`: v2 written whole, the journal not yet
    truncated: reads as v2.

  The generator opens each with LiteDB and checks it reads as said.
- `expected.json`: what LiteDB's `FindAll` reads of every collection, in
  order, with BSON types spelled out (`$guid`, `$int64`, `$double`, `$date`
  in ms), and for each crash file its game ids and the games that differ
  from `games.db`.
