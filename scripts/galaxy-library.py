#!/usr/bin/env python3
"""Create a synthetic GOG Galaxy 2 library for a debug build of Heronite."""

import argparse
import json
import sqlite3
from pathlib import Path

from library_art import png

FIXTURE = Path(__file__).resolve().parents[1] / "crates/import/tests/fixtures/galaxy"


def populate(root, two_accounts):
    galaxy = root / "ProgramData/GOG.com/Galaxy"
    storage = galaxy / "storage"
    storage.mkdir(parents=True)
    db = sqlite3.connect(storage / "galaxy-2.0.db")
    try:
        db.executescript((FIXTURE / "library.sql").read_text(encoding="utf-8"))
        for product, title in [(1900000001, "Amber Horizon"), (1900000002, "Boreal Signal"), (1900000004, "Dusk Relay")]:
            folder = root / "GOG Games" / title
            folder.mkdir(parents=True)
            info = {"gameId": str(product), "name": title, "playTasks": []}
            (folder / f"goggame-{product}.info").write_text(json.dumps(info), encoding="utf-8")
            db.execute("INSERT INTO InstalledBaseProducts VALUES (?, ?)", (product, str(folder)))

        # Inert placeholder for a game registered by hand. No executables are shipped or run.
        manual = root / "Games/Fallow Skies/game.exe"
        manual.parent.mkdir(parents=True)
        manual.touch()
        db.execute("INSERT INTO PlayTaskLaunchParameters VALUES (1, ?, '')", (str(manual),))
        for number, user, key in db.execute("SELECT id, userId, releaseKey FROM WebCache"):
            cache = galaxy / "webcache" / str(user) / Path(*key.split("_", 1))
            cache.mkdir(parents=True)
            (cache / "portrait.png").write_bytes(png(360, 540, number))
            (cache / "landscape.png").write_bytes(png(960, 540, number))

        if two_accounts:
            db.executescript((FIXTURE / "second-account.sql").read_text(encoding="utf-8"))
        db.commit()
    finally:
        db.close()
    return galaxy


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="a new folder for the simulated Windows installation")
    parser.add_argument("--two-accounts", action="store_true", help="also include a second account with different history")
    args = parser.parse_args()
    root = args.directory.resolve()
    if root.exists():
        parser.error(f"choose a new directory: {root}")
    root.mkdir(parents=True)
    print(populate(root, args.two_accounts))


if __name__ == "__main__":
    main()
