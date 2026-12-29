"""Numbered PNG fixtures for simulated launcher libraries."""

import math
import struct
import zlib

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
