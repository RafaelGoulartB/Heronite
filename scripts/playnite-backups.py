#!/usr/bin/env python3
"""Generate Playnite 10 ZIPs for trying Heronite without a Playnite install."""

import argparse
import json
import math
import struct
import zipfile
import zlib
from pathlib import Path

FIXTURE = Path(__file__).resolve().parents[1] / "crates/import/tests/fixtures/playnite10"

# Sky gradient, sun and three ridges. Matching numbers on the cover and
# background make a picture assigned to the wrong game easy to spot.
PALETTES = (
    "30285c f09a90 ffe6ad 9e4a77 57295b 211d45",
    "164962 80dcca fff3ce 3d9095 226175 142f4b",
    "772736 f6ac62 fff4b2 cc5140 76293c 2c1c37",
    "252b61 82a7e8 d5fcff 515fbe 32387a 1e2048",
    "5a385d e9c7bd ffffdb 817084 40576b 173143",
    "1b504d d0da9f fff7cc 69a887 33756f 173f4d",
)
DIGITS = ((7, 5, 5, 5, 7), (2, 6, 2, 2, 7), (7, 1, 7, 4, 7), (7, 1, 7, 1, 7), (5, 5, 7, 1, 1),
          (7, 4, 7, 1, 7), (7, 4, 7, 5, 7), (7, 1, 1, 1, 1), (7, 5, 7, 5, 7), (7, 5, 7, 1, 7))


def png(width, height, number):
    """Draw synthetic covers and backgrounds without Pillow or downloaded art."""
    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    colours = bytes.fromhex(PALETTES[number % len(PALETTES)])
    sky = bytes((a * (63 - i) + b * i) // 63 for i in range(64) for a, b in zip(colours[:3], colours[3:6]))
    palette = sky + colours[6:]
    radius = min(width, height) // 5
    cx, cy = width * (3 + number * 3 % 5) // 10, height * (32 + number % 8) // 100
    rows = []
    for y in range(height):
        row = bytearray([min(63, y * 96 // height)]) * width
        if abs(y - cy) <= radius:
            dx = math.isqrt(radius ** 2 - (y - cy) ** 2)
            row[cx - dx:cx + dx + 1] = bytes([64]) * (2 * dx + 1)
        rows.append(row)
    for layer in range(3):
        period = width * (5 + layer + number % 3) // 10
        for x in range(width):
            slope = abs((x + number * 29 + layer * 71) % period - period // 2)
            horizon = height * (42 + 15 * layer) // 100 + slope * height // (period * 2)
            for y in range(horizon, height):
                rows[y][x] = 65 + layer
    unit = max(1, min(width, height) // 45)
    for pos, digit in enumerate(f"{number:02d}"):
        for y, mask in enumerate(DIGITS[int(digit)]):
            for x in range(3):
                if mask & (4 >> x):
                    left = width - (10 - pos * 4 - x) * unit
                    top = height - (8 - y) * unit
                    for row in rows[top:top + unit]:
                        row[left:left + unit] = bytes([64]) * unit
    pixels = b"".join(b"\0" + row for row in rows)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 3, 0, 0, 0))
            + chunk(b"PLTE", palette) + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))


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
