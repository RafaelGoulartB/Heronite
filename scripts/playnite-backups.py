#!/usr/bin/env python3
"""Generate Playnite 10 ZIPs for trying Heronite without a Playnite install."""

import argparse
import json
import zipfile
from pathlib import Path

from library_art import png

FIXTURE = Path(__file__).resolve().parents[1] / "crates/import/tests/fixtures/playnite10"


def pictures():
    games = json.loads((FIXTURE / "expected.json").read_bytes())["files"]["library/games.db"]["Game"]
    for number, game in enumerate(games, 1):
        for field in ("CoverImage", "BackgroundImage", "Icon"):
            name = game.get(field)
            if not name or name.startswith(("http", "{PlayniteDir}")) or "missing" in name:
                continue
            size = {"CoverImage": (180, 270), "BackgroundImage": (640, 360), "Icon": (48, 48)}[field]
            # Like the Rust fixture, some PNGs intentionally have a .jpg name.
            yield name.replace("\\", "/"), png(*size, number)


def backups():
    config = {"config.json": (FIXTURE / "config.json").read_bytes()}
    library = {**config, **{f"library/{p.name}": p.read_bytes() for p in sorted((FIXTURE / "library").iterdir()) if p.is_file()}}
    media = dict(pictures())
    addon = FIXTURE / "ExtensionsData"
    sessions = {p.relative_to(addon).as_posix(): p.read_bytes() for p in sorted(addon.rglob("*.json"))}
    # Backup.cs uses Path.Combine on Windows, and the singular "extensiondata".
    full = {**library, **{f"libraryfiles/{k}": v for k, v in media.items()},
            **{f"extensiondata/{k}": v for k, v in sessions.items()}}
    yield "PlayniteBackup-2026-01-02-03-04-05.zip", {k.replace("/", "\\"): v for k, v in full.items()}
    yield "PlayniteBackup-library-only.zip", library
    portable = {**library, **{f"library/files/{k}": v for k, v in media.items()},
                **{f"ExtensionsData/{k}": v for k, v in sessions.items()}}
    yield "Playnite-portable.zip", {f"Playnite/{k}": v for k, v in portable.items()}
    yield "Playnite-settings-only.zip", config  # Missing library, should show an error.


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="new or empty folder for the simulated backups")
    args = parser.parse_args()
    args.directory.mkdir(parents=True, exist_ok=True)
    if any(args.directory.iterdir()):
        parser.error(f"choose a new or empty directory: {args.directory}")
    for filename, entries in backups():
        path = args.directory / filename
        with zipfile.ZipFile(path, "x") as archive:
            for name, data in entries.items():
                info = zipfile.ZipInfo(name, date_time=(2026, 1, 2, 3, 4, 6))
                info.filename = name  # Keep backslashes on Windows too.
                info.create_system = 0
                archive.writestr(info, data, compress_type=zipfile.ZIP_DEFLATED)
        print(path)


if __name__ == "__main__":
    main()
