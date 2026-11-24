#!/usr/bin/env python3
"""Renders the showcase themes' pictures: each theme's preview.webp (and
preview-light.webp) as a 960x600 mockup of the launcher in that theme, and
CyberGrid Neon's two synthwave wallpapers. Everything is drawn procedurally
(no outside art), at 2x and scaled down, so the output is the same each run.

    python3 extensions/themes/tools/render-previews.py

Needs Pillow (with WebP) and numpy. Not part of any theme package.
"""

import math
import random
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageFont

HERE = Path(__file__).resolve().parent.parent
S = 2  # supersampling
W, H = 960, 600

FONTS = {
    "sans": "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "sans-md": "/usr/share/fonts/noto/NotoSans-Medium.ttf",
    "sans-b": "/usr/share/fonts/noto/NotoSans-Bold.ttf",
    "sans-k": "/usr/share/fonts/noto/NotoSans-Black.ttf",
    "serif": "/usr/share/fonts/noto/NotoSerif-Regular.ttf",
    "serif-b": "/usr/share/fonts/noto/NotoSerif-Bold.ttf",
    "serif-k": "/usr/share/fonts/noto/NotoSerif-Black.ttf",
    "serif-i": "/usr/share/fonts/noto/NotoSerif-Italic.ttf",
    "mono": "/usr/share/fonts/TTF/JetBrainsMonoNerdFont-Regular.ttf",
    "mono-b": "/usr/share/fonts/TTF/JetBrainsMonoNerdFont-Bold.ttf",
}
_font_cache = {}


def font(name, size):
    key = (name, size)
    if key not in _font_cache:
        _font_cache[key] = ImageFont.truetype(FONTS[name], int(size * S))
    return _font_cache[key]


def rgb(h, a=255):
    h = h.lstrip("#")
    if len(h) == 8:
        a = int(h[6:8], 16)
    return (int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16), a)


def mix(a, b, t):
    a, b = rgb(a) if isinstance(a, str) else a, rgb(b) if isinstance(b, str) else b
    return tuple(int(round(a[i] + (b[i] - a[i]) * t)) for i in range(3)) + (255,)


def gradient(w, h, stops, angle=90.0):
    """stops: [(pos 0..1, colour)]; angle 90 = top to bottom, 0 = left to right."""
    a = math.radians(angle)
    dx, dy = math.cos(a), math.sin(a)
    ys, xs = np.mgrid[0:h, 0:w].astype(np.float32)
    t = (xs / max(w - 1, 1) - 0.5) * dx + (ys / max(h - 1, 1) - 0.5) * dy
    span = abs(dx) * 0.5 + abs(dy) * 0.5
    t = np.clip((t + span) / (2 * span), 0, 1)
    pos = np.array([p for p, _ in stops], np.float32)
    cols = np.array([rgb(c) if isinstance(c, str) else c for _, c in stops], np.float32)
    out = np.zeros((h, w, 4), np.float32)
    for ch in range(4):
        out[..., ch] = np.interp(t, pos, cols[:, ch])
    return Image.fromarray(out.astype(np.uint8), "RGBA")


class Canvas:
    def __init__(self, w=W, h=H, bg="#000000"):
        self.w, self.h = w, h
        self.im = Image.new("RGBA", (w * S, h * S), rgb(bg) if isinstance(bg, str) else bg)

    @staticmethod
    def _box(box):
        x0, y0, x1, y1 = box
        return int(round(x0 * S)), int(round(y0 * S)), int(round(x1 * S)), int(round(y1 * S))

    def rect(self, box, fill=None, r=0, outline=None, width=1):
        x0, y0, x1, y1 = self._box(box)
        if x1 <= x0 or y1 <= y0:
            return
        layer = Image.new("RGBA", (x1 - x0, y1 - y0), (0, 0, 0, 0))
        d = ImageDraw.Draw(layer)
        f = (rgb(fill) if isinstance(fill, str) else fill) if fill else None
        o = (rgb(outline) if isinstance(outline, str) else outline) if outline else None
        d.rounded_rectangle((0, 0, x1 - x0 - 1, y1 - y0 - 1), radius=int(r * S), fill=f, outline=o, width=int(round(width * S)) if o else 0)
        self.im.alpha_composite(layer, (x0, y0))

    def glow(self, box, color, r=0, blur=12, strength=1.0, width=None):
        pad = int(blur * S * 3)
        x0, y0, x1, y1 = self._box(box)
        layer = Image.new("RGBA", (x1 - x0 + 2 * pad, y1 - y0 + 2 * pad), (0, 0, 0, 0))
        d = ImageDraw.Draw(layer)
        c = rgb(color) if isinstance(color, str) else color
        c = c[:3] + (int(c[3] * strength) if len(c) > 3 else int(255 * strength),)
        if width:
            d.rounded_rectangle((pad, pad, pad + x1 - x0, pad + y1 - y0), radius=int(r * S), outline=c, width=int(width * S))
        else:
            d.rounded_rectangle((pad, pad, pad + x1 - x0, pad + y1 - y0), radius=int(r * S), fill=c)
        layer = layer.filter(ImageFilter.GaussianBlur(blur * S))
        self.im.alpha_composite(layer, (x0 - pad, y0 - pad))

    def image(self, img, box, r=0, opacity=1.0):
        x0, y0, x1, y1 = self._box(box)
        img = img.convert("RGBA")
        # Cover-fit.
        tw, th = x1 - x0, y1 - y0
        scale = max(tw / img.width, th / img.height)
        img = img.resize((max(1, int(img.width * scale + 0.5)), max(1, int(img.height * scale + 0.5))), Image.LANCZOS)
        lx, ly = (img.width - tw) // 2, (img.height - th) // 2
        img = img.crop((lx, ly, lx + tw, ly + th))
        mask = Image.new("L", (tw, th), 0)
        ImageDraw.Draw(mask).rounded_rectangle((0, 0, tw - 1, th - 1), radius=int(r * S), fill=int(255 * opacity))
        alpha = Image.fromarray((np.array(img.getchannel("A"), np.float32) * np.array(mask, np.float32) / 255).astype(np.uint8))
        img.putalpha(alpha)
        self.im.alpha_composite(img, (x0, y0))

    def grad(self, box, stops, angle=90.0, r=0):
        x0, y0, x1, y1 = self._box(box)
        g = gradient(x1 - x0, y1 - y0, stops, angle)
        if r:
            mask = Image.new("L", g.size, 0)
            ImageDraw.Draw(mask).rounded_rectangle((0, 0, g.width - 1, g.height - 1), radius=int(r * S), fill=255)
            a = (np.array(g.getchannel("A"), np.float32) * np.array(mask, np.float32) / 255).astype(np.uint8)
            g.putalpha(Image.fromarray(a))
        self.im.alpha_composite(g, (x0, y0))

    def text(self, xy, s, f, fill, anchor="la", tracking=0.0):
        x, y = xy[0] * S, xy[1] * S
        c = rgb(fill) if isinstance(fill, str) else fill
        layer_needed = len(c) == 4 and c[3] < 255
        target = Image.new("RGBA", self.im.size, (0, 0, 0, 0)) if layer_needed else self.im
        d = ImageDraw.Draw(target)
        if not tracking:
            d.text((x, y), s, font=f, fill=c, anchor=anchor)
        else:
            total = sum(f.getlength(ch) for ch in s) + tracking * S * (len(s) - 1)
            if anchor[0] == "m":
                x -= total / 2
            elif anchor[0] == "r":
                x -= total
            for ch in s:
                d.text((x, y), ch, font=f, fill=c, anchor="l" + anchor[1])
                x += f.getlength(ch) + tracking * S
        if layer_needed:
            self.im.alpha_composite(target)

    def textlen(self, s, f, tracking=0.0):
        return (f.getlength(s) + tracking * S * max(len(s) - 1, 0)) / S

    def lines(self, x, y, w, n, color, gap=11, h=4, seed=0, last=0.6, r=2):
        rnd = random.Random(seed)
        for i in range(n):
            lw = w * (last if i == n - 1 else rnd.uniform(0.86, 1.0))
            self.rect((x, y + i * gap, x + lw, y + i * gap + h), fill=color, r=r)

    def poly(self, pts, fill):
        d = ImageDraw.Draw(self.im)
        d.polygon([(px * S, py * S) for px, py in pts], fill=rgb(fill) if isinstance(fill, str) else fill)

    def play_icon(self, cx, cy, size, color):
        self.poly([(cx - size * 0.38, cy - size * 0.5), (cx + size * 0.5, cy), (cx - size * 0.38, cy + size * 0.5)], color)

    def star(self, cx, cy, r, color):
        pts = []
        for i in range(10):
            a = -math.pi / 2 + i * math.pi / 5
            rr = r if i % 2 == 0 else r * 0.45
            pts.append((cx + rr * math.cos(a), cy + rr * math.sin(a)))
        self.poly(pts, color)

    def save(self, path, size=(W, H), quality=86):
        out = self.im.resize(size, Image.LANCZOS).convert("RGB")
        out.save(path, "WEBP", quality=quality, method=6)
        return path


# ---- procedural art -------------------------------------------------------


def ridge(w, rnd, base, amp, freq):
    phases = [rnd.uniform(0, math.tau) for _ in range(4)]
    out = []
    for x in range(0, w + 8, 8):
        t = x / w
        y = base
        for k, ph in enumerate(phases):
            y -= amp / (k + 1.3) * math.sin(t * freq * (k + 1) * 1.7 + ph)
        out.append((x, y))
    return out


def landscape(w, h, sky, sun, mountains, seed=1, stars=0, sun_pos=(0.66, 0.42), sun_r=0.17, haze=None):
    """A sky gradient, a sun with a glow, and layered mountain ridges."""
    rnd = random.Random(seed)
    img = gradient(w, h, sky, 90)
    d = ImageDraw.Draw(img)
    for _ in range(stars):
        x, y = rnd.uniform(0, w), rnd.uniform(0, h * 0.5)
        a = rnd.randint(90, 230)
        rr = rnd.choice((1, 1, 1, 2))
        d.ellipse((x - rr, y - rr, x + rr, y + rr), fill=(255, 255, 255, a))
    if sun:
        sx, sy, sr = w * sun_pos[0], h * sun_pos[1], h * sun_r
        glow = Image.new("RGBA", img.size, (0, 0, 0, 0))
        ImageDraw.Draw(glow).ellipse((sx - sr * 2.2, sy - sr * 2.2, sx + sr * 2.2, sy + sr * 2.2), fill=rgb(sun, 110))
        glow = glow.filter(ImageFilter.GaussianBlur(sr * 0.9))
        img.alpha_composite(glow)
        ImageDraw.Draw(img).ellipse((sx - sr, sy - sr, sx + sr, sy + sr), fill=rgb(sun))
    for i, (color, base, amp, freq) in enumerate(mountains):
        pts = ridge(w, rnd, h * base, h * amp, freq)
        layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
        ImageDraw.Draw(layer).polygon(pts + [(w, h), (0, h)], fill=rgb(color))
        if haze and i < len(mountains) - 1:
            layer = layer.filter(ImageFilter.GaussianBlur(0.6))
        img.alpha_composite(layer)
    return img


def abstract(w, h, bg, colors, seed=1, kind="circles"):
    rnd = random.Random(seed)
    img = gradient(w, h, bg, 120)
    layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    if kind == "circles":
        for _ in range(7):
            r = rnd.uniform(0.15, 0.5) * w
            x, y = rnd.uniform(0, w), rnd.uniform(0, h)
            d.ellipse((x - r, y - r, x + r, y + r), fill=rgb(rnd.choice(colors), rnd.randint(70, 170)))
        layer = layer.filter(ImageFilter.GaussianBlur(w * 0.04))
    elif kind == "blocks":
        for _ in range(9):
            x, y = rnd.uniform(-0.2, 1) * w, rnd.uniform(-0.2, 1) * h
            bw, bh = rnd.uniform(0.2, 0.7) * w, rnd.uniform(0.1, 0.4) * h
            d.rectangle((x, y, x + bw, y + bh), fill=rgb(rnd.choice(colors), rnd.randint(150, 235)))
    elif kind == "rays":
        cx, cy = w * rnd.uniform(0.3, 0.7), h * rnd.uniform(0.2, 0.5)
        for i in range(18):
            a0 = i * math.tau / 18
            a1 = a0 + math.tau / 36
            R = w * 2
            d.polygon([(cx, cy), (cx + R * math.cos(a0), cy + R * math.sin(a0)), (cx + R * math.cos(a1), cy + R * math.sin(a1))], fill=rgb(colors[i % len(colors)], 70))
        r = w * 0.16
        d.ellipse((cx - r, cy - r, cx + r, cy + r), fill=rgb(colors[0], 230))
    img.alpha_composite(layer)
    return img


def city(w, h, sky, neon, seed=1, window=("#00e5ff", "#ff2e97")):
    rnd = random.Random(seed)
    img = gradient(w, h, sky, 90)
    d = ImageDraw.Draw(img)
    for layer_i, (shade, hmin, hmax) in enumerate(((neon[0], 0.25, 0.55), (neon[1], 0.35, 0.75))):
        x = -10
        while x < w:
            bw = rnd.uniform(0.05, 0.12) * w
            bh = rnd.uniform(hmin, hmax) * h
            d.rectangle((x, h - bh, x + bw, h), fill=rgb(shade))
            if layer_i == 1:
                for wy in range(int(h - bh + 8), h - 4, 9):
                    for wx in range(int(x + 5), int(x + bw - 5), 8):
                        if rnd.random() < 0.28:
                            d.rectangle((wx, wy, wx + 3, wy + 4), fill=rgb(rnd.choice(window), rnd.randint(140, 255)))
            x += bw + rnd.uniform(1, 6)
    return img


def cover_art(kind, w=300, h=450, seed=1):
    return ART[kind](w, h, seed)


ART = {
    "dusk": lambda w, h, s: landscape(w, h, [(0, "#1b1440"), (0.55, "#c8506a"), (0.8, "#f6b26b")], "#ffe3a8",
                                      [("#3a1f45", 0.62, 0.10, 3), ("#24142f", 0.72, 0.08, 5), ("#120a19", 0.84, 0.06, 7)], s, stars=40),
    "glacier": lambda w, h, s: landscape(w, h, [(0, "#0d1b2e"), (0.6, "#3f7fa8"), (1, "#bfe3f0")], "#f0fbff",
                                         [("#7fa8c4", 0.58, 0.14, 2), ("#3d6683", 0.7, 0.10, 4), ("#16283b", 0.84, 0.07, 6)], s, sun_pos=(0.3, 0.3), sun_r=0.08),
    "desert": lambda w, h, s: landscape(w, h, [(0, "#f4c27a"), (0.6, "#f08a4b"), (1, "#9b3b2a")], "#fff1cf",
                                        [("#c4673d", 0.66, 0.06, 2), ("#8e3b25", 0.76, 0.05, 3), ("#4a1c14", 0.88, 0.04, 4)], s, sun_pos=(0.5, 0.5), sun_r=0.12),
    "forest": lambda w, h, s: landscape(w, h, [(0, "#0c1f1a"), (0.6, "#2f6b55"), (1, "#a9d6b5")], "#f3ffe8",
                                        [("#2a5b48", 0.6, 0.12, 6), ("#173d30", 0.72, 0.1, 9), ("#081a14", 0.86, 0.06, 13)], s, sun_pos=(0.72, 0.26), sun_r=0.07),
    "noir": lambda w, h, s: abstract(w, h, [(0, "#16161d"), (1, "#3b2f4a")], ["#f2c464", "#c8506a", "#6b5b95"], s, "circles"),
    "bauhaus": lambda w, h, s: abstract(w, h, [(0, "#efe7d6"), (1, "#e2d6bd")], ["#b8441e", "#1c1917", "#d9a441", "#3f6b6b"], s, "blocks"),
    "sunburst": lambda w, h, s: abstract(w, h, [(0, "#2b1240"), (1, "#5b1846")], ["#ff7b29", "#d946ef", "#ffd23d"], s, "rays"),
    "neoncity": lambda w, h, s: city(w, h, [(0, "#070316"), (0.7, "#3a0f5c"), (1, "#ff2e97")], ("#160c33", "#0b0620"), s),
    "acid": lambda w, h, s: city(w, h, [(0, "#020a04"), (0.75, "#0b3a16"), (1, "#39ff14")], ("#06200d", "#03120a"), s, ("#39ff14", "#b6ff9e")),
}


# ---- wallpapers -----------------------------------------------------------


def synthwave(w, h, seed, sun=True, skyline=False, accent="#00e5ff", hot="#ff2e97"):
    rnd = random.Random(seed)
    horizon = int(h * 0.58)
    img = gradient(w, h, [(0, "#05030d"), (0.30, "#120a2e"), (0.50, "#3b0d4f"), (0.58, "#a3206e"), (0.585, "#14081f"), (1, "#05030c")], 90)
    d = ImageDraw.Draw(img)
    for _ in range(260):
        x, y = rnd.uniform(0, w), rnd.uniform(0, horizon * 0.85)
        a = rnd.randint(60, 220)
        rr = rnd.choice((0.6, 0.8, 1, 1, 1.4))
        d.ellipse((x - rr, y - rr, x + rr, y + rr), fill=(255, 255, 255, a))
    if sun:
        sx, sy, sr = w * 0.5, horizon - h * 0.12, h * 0.21
        glow = Image.new("RGBA", img.size, (0, 0, 0, 0))
        ImageDraw.Draw(glow).ellipse((sx - sr * 1.9, sy - sr * 1.9, sx + sr * 1.9, sy + sr * 1.9), fill=rgb(hot, 120))
        img.alpha_composite(glow.filter(ImageFilter.GaussianBlur(sr * 0.7)))
        disc = gradient(int(sr * 2), int(sr * 2), [(0, "#ffe66b"), (0.55, "#ff8a3d"), (1, hot)], 90)
        mask = Image.new("L", disc.size, 0)
        md = ImageDraw.Draw(mask)
        md.ellipse((0, 0, disc.width - 1, disc.height - 1), fill=255)
        # Stripes cut out of the lower half, thicker towards the horizon.
        y = sr * 1.0
        k = 0
        while y < sr * 2:
            band = 2 + k * 1.6
            md.rectangle((0, y, disc.width, y + band), fill=0)
            y += band + max(4, 15 - k * 1.8)
            k += 1
        disc.putalpha(Image.fromarray((np.array(disc.getchannel("A"), np.float32) * np.array(mask, np.float32) / 255).astype(np.uint8)))
        # Nothing of the sun below the horizon.
        cut = int(horizon - (sy - sr))
        if cut < disc.height:
            disc = disc.crop((0, 0, disc.width, max(cut, 1)))
        img.alpha_composite(disc, (int(sx - sr), int(sy - sr)))
    # Mountains on the horizon.
    for color, base, amp, freq in (("#1a0b33", 0.0, 0.07, 4), ("#0e0620", 0.0, 0.035, 9)):
        pts = ridge(w, rnd, horizon - h * base, h * amp, freq)
        pts = [(x, min(y, horizon)) for x, y in pts]
        d.polygon(pts + [(w, horizon), (0, horizon)], fill=rgb(color))
    if skyline:
        x = -4
        while x < w:
            bw = rnd.uniform(18, 52)
            bh = rnd.uniform(0.04, 0.22) * h * (1.2 - abs(x / w - 0.5))
            d.rectangle((x, horizon - bh, x + bw, horizon), fill=rgb("#0a0518"))
            for wy in range(int(horizon - bh + 5), horizon - 3, 7):
                for wx in range(int(x + 4), int(x + bw - 4), 6):
                    if rnd.random() < 0.22:
                        d.rectangle((wx, wy, wx + 2, wy + 3), fill=rgb(rnd.choice((accent, hot, "#ffd23d")), rnd.randint(120, 255)))
            x += bw + rnd.uniform(0, 4)
    # The grid floor, glowing.
    grid = Image.new("RGBA", img.size, (0, 0, 0, 0))
    gd = ImageDraw.Draw(grid)
    vx = w / 2
    for i in range(-26, 27):
        x_far = vx + i * w * 0.012
        x_near = vx + i * w * 0.11
        gd.line((x_far, horizon, x_near, h), fill=rgb(accent, 210), width=2)
    # Horizontal lines: far apart near the viewer, bunching up at the horizon.
    z = 1.0
    while z > 0.004:
        y = horizon + (h - horizon) * z
        gd.line((0, y, w, y), fill=rgb(accent, int(110 + 140 * z)), width=2)
        z *= 0.8
    fade = gradient(w, h - horizon, [(0, (0, 0, 0, 255)), (0.12, (0, 0, 0, 140)), (1, (0, 0, 0, 0))], 90)
    mask = np.array(grid.getchannel("A"), np.float32)
    mask[horizon:] *= 1 - np.array(fade.getchannel("A"), np.float32) / 255 * 0.85
    mask[:horizon] = 0
    grid.putalpha(Image.fromarray(mask.astype(np.uint8)))
    img.alpha_composite(grid.filter(ImageFilter.GaussianBlur(5)))
    img.alpha_composite(grid)
    # Horizon line.
    hl = Image.new("RGBA", img.size, (0, 0, 0, 0))
    ImageDraw.Draw(hl).line((0, horizon, w, horizon), fill=rgb(hot, 255), width=3)
    img.alpha_composite(hl.filter(ImageFilter.GaussianBlur(6)))
    img.alpha_composite(hl)
    # Vignette.
    ys, xs = np.mgrid[0:h, 0:w].astype(np.float32)
    v = np.clip(((xs / w - 0.5) ** 2 + (ys / h - 0.5) ** 2) * 1.6, 0, 1) * 170
    vig = np.zeros((h, w, 4), np.uint8)
    vig[..., 3] = v.astype(np.uint8)
    img.alpha_composite(Image.fromarray(vig, "RGBA"))
    return img.convert("RGB")


# ---- mockups --------------------------------------------------------------

GAMES = [
    ("Starfall Odyssey", "dusk"), ("Hollow Tide", "glacier"), ("Ember Protocol", "desert"),
    ("Lantern Keep", "forest"), ("Velvet Circuit", "noir"), ("Paper Moons", "bauhaus"),
    ("Driftline", "sunburst"), ("Neon Requiem", "neoncity"), ("Glasshouse", "glacier"),
    ("Kintsugi", "bauhaus"), ("Northwind", "forest"), ("Static Bloom", "acid"),
]


def cinema(scheme, accent=None):
    dark = scheme == "dark"
    P = dict(page="#090b11", panel="#10131b", lift="#191d28", text="#f4efe4", muted="#a3a6b3", accent="#f2c464", on="#1a1204", border="#262b39") if dark else \
        dict(page="#f4f1ea", panel="#fbf9f4", lift="#ebe5d8", text="#1d1912", muted="#5e5648", accent="#8a5a00", on="#ffffff", border="#d9d1c0")
    c = Canvas(bg=P["page"])
    # Header.
    c.rect((0, 0, W, 46), fill=P["panel"])
    c.rect((0, 45, W, 46), fill=P["border"])
    c.rect((16, 15, 34, 31), fill=P["accent"], r=5)
    c.play_icon(25.5, 23, 9, P["on"])
    c.text((42, 23), "CineDeck", font("sans-b", 15), P["text"], "lm")
    c.rect((330, 12, 630, 34), fill=P["lift"], r=11)
    c.text((346, 23), "Search 248 games", font("sans", 11), P["muted"], "lm")
    for i, label in enumerate(("Library", "Store", "Activity")):
        c.text((140 + i * 58, 23), label, font("sans-md" if i == 0 else "sans", 11), P["text"] if i == 0 else P["muted"], "lm")
    for i in range(3):
        c.rect((W - 104 + i * 30, 13, W - 84 + i * 30, 33), fill=P["lift"], r=10)
    # Library rail.
    c.rect((0, 46, 232, H), fill=P["panel"])
    c.rect((231, 46, 232, H), fill=P["border"])
    c.text((18, 66), "RECENT", font("sans-b", 9), P["muted"], "lm", tracking=1.5)
    for i, (title, art) in enumerate(GAMES[:9]):
        y = 80 + i * 56
        if i == 0:
            c.rect((8, y - 4, 224, y + 48), fill=mix(P["panel"], P["accent"], 0.13), r=12)
            c.rect((8, y + 6, 11, y + 38), fill=P["accent"], r=2)
        c.image(cover_art(art, 120, 180, seed=i + 3), (18, y, 46, y + 42), r=6)
        c.text((56, y + 14), title, font("sans-md", 11.5), P["text"], "lm")
        c.text((56, y + 30), ["42h played", "Installed", "New", "12h played", "Backlog", "Completed", "3h played", "Installed", "Playing"][i], font("sans", 9.5), P["muted"], "lm")
    # Hero.
    hx0, hy0, hy1 = 232, 46, 318
    hero = cover_art("dusk", 1460, 560, seed=7) if dark else ART["desert"](1460, 560, 9)
    c.image(hero, (hx0, hy0, W, hy1))
    c.grad((hx0, hy0 + 90, W, hy1), [(0, rgb(P["page"], 0)), (1, rgb(P["page"], 255))], 90)
    c.grad((hx0, hy0, W, hy0 + 60), [(0, (0, 0, 0, 120)), (1, (0, 0, 0, 0))], 90)
    # Cover in the hero.
    c.glow((256, 168, 340, 294), (0, 0, 0, 200), r=12, blur=10)
    c.image(cover_art("dusk", 200, 300, seed=7), (256, 168, 340, 294), r=12)
    c.rect((256, 168, 340, 294), outline=(255, 255, 255, 40), r=12, width=1)
    title_col = "#fff6df" if dark else P["text"]
    c.text((358, 230), "STARFALL", font("serif-k", 40), title_col, "ls", tracking=4)
    c.text((360, 252), "O D Y S S E Y", font("sans-b", 11), P["accent"], "ls", tracking=3)
    c.text((360, 276), "2025  ·  Action RPG  ·  Aurora Works  ·  42h played", font("sans", 11), P["muted"] if not dark else "#cfc8b8", "ls")
    c.star(362, 290, 5, P["accent"])
    c.text((372, 290), "4.6", font("sans-b", 10), P["text"], "lm")
    # Actions bottom-right.
    bx = W - 24
    c.glow((bx - 132, 262, bx, 298), P["accent"], r=18, blur=12, strength=0.55)
    c.rect((bx - 132, 262, bx, 298), fill=P["accent"], r=18)
    c.play_icon(bx - 102, 280, 13, P["on"])
    c.text((bx - 86, 280), "PLAY", font("sans-k", 13), P["on"], "lm", tracking=1.5)
    for i in range(2):
        x = bx - 176 - i * 44
        c.rect((x, 262, x + 36, 298), fill=(0, 0, 0, 120) if dark else (255, 255, 255, 190), r=18)
        c.rect((x + 12, 278, x + 24, 282), fill=P["text"], r=2)
    c.rect((bx - 316, 264, bx - 228, 296), fill=(0, 0, 0, 110) if dark else (255, 255, 255, 190), r=16)
    c.rect((bx - 306, 276, bx - 298, 284), fill="#5ad69a" if dark else "#1e7a4c", r=4)
    c.text((bx - 292, 280), "Playing", font("sans-md", 11), P["text"], "lm")
    # Tabs.
    tabs = ["Overview", "Achievements", "Timeline", "Related"]
    x = 256
    for i, t in enumerate(tabs):
        f = font("sans-b" if i == 0 else "sans-md", 12)
        c.text((x, 338), t, f, P["text"] if i == 0 else P["muted"], "lm")
        tw = c.textlen(t, f)
        if i == 0:
            c.rect((x, 350, x + tw, 353), fill=P["accent"], r=2)
        x += tw + 26
    c.rect((256, 354, W - 24, 355), fill=P["border"])
    # Overview + screenshots.
    c.text((256, 378), "About this game", font("sans-b", 13), P["text"], "lm")
    c.lines(256, 394, 400, 5, mix(P["page"], P["muted"], 0.55), gap=12, h=5, seed=3)
    c.text((256, 470), "Screenshots", font("sans-b", 13), P["text"], "lm")
    for i, art in enumerate(("dusk", "glacier", "forest")):
        x = 256 + i * 136
        c.image(cover_art(art, 400, 230, seed=20 + i), (x, 486, x + 128, 560), r=12)
    # Glass details.
    gx0, gx1 = 684, W - 24
    c.glow((gx0, 368, gx1, 518), (0, 0, 0, 120 if dark else 40), r=18, blur=10)
    c.rect((gx0, 368, gx1, 518), fill=mix(P["panel"], P["lift"], 0.6) if dark else P["panel"], r=18, outline=(255, 255, 255, 26) if dark else P["border"])
    c.text((gx0 + 18, 390), "Details", font("sans-b", 12), P["text"], "lm")
    for i, (k, v) in enumerate((("Developer", "Aurora Works"), ("Released", "Mar 14, 2025"), ("Genre", "Action RPG"), ("Platform", "PC · Steam"))):
        y = 414 + i * 22
        c.text((gx0 + 18, y), k, font("sans", 10.5), P["muted"], "lm")
        c.text((gx1 - 18, y), v, font("sans-md", 10.5), P["text"], "rm")
    c.rect((gx0, 528, gx1, 572), fill=mix(P["page"], P["accent"], 0.08), r=14, outline=mix(P["page"], P["accent"], 0.35))
    c.text((gx0 + 16, 550), "HowLongToBeat", font("sans-b", 10.5), P["text"], "lm")
    c.text((gx1 - 16, 550), "38h  ·  64h  ·  92h", font("sans-md", 10.5), P["accent"], "rm")
    return c


def paper(scheme):
    light = scheme == "light"
    P = dict(page="#f3efe6", panel="#ebe5d8", lift="#faf7f0", text="#1c1917", muted="#57504a", accent="#a83c18", rule="#cfc6b4", play="#1c1917", play_text="#faf7f0") if light else \
        dict(page="#141312", panel="#1c1a18", lift="#25221f", text="#efe9df", muted="#aba092", accent="#e5955d", rule="#36322d", play="#efe9df", play_text="#141312")
    c = Canvas(bg=P["page"])
    # Header bar.
    c.rect((0, 0, W, 42), fill=P["panel"])
    c.rect((0, 41, W, 42), fill=P["rule"])
    c.text((20, 22), "Atelier", font("serif-i", 18), P["text"], "lm")
    c.rect((92, 14, 93, 30), fill=P["rule"])
    for i, label in enumerate(("Library", "Collections", "Journal")):
        f = font("sans-b" if i == 0 else "sans", 10.5)
        x = 108 + [0, 84, 196][i]
        c.text((x, 22), label.upper(), font("sans-b", 9.5), P["text"] if i == 0 else P["muted"], "lm", tracking=1.6)
        if i == 0:
            c.rect((x, 34, x + c.textlen(label.upper(), font("sans-b", 9.5), 1.6), 36), fill=P["accent"])
    c.rect((560, 11, 820, 31), fill=P["lift"], outline=P["rule"], width=1)
    c.text((572, 21), "Search the archive…", font("serif-i", 10.5), P["muted"], "lm")
    for i in range(3):
        x = W - 98 + i * 28
        c.rect((x, 12, x + 18, 30), outline=P["rule"], width=1)
    # Focus page (left).
    FX1 = 604
    c.rect((0, 42, FX1, 168), fill=P["lift"])
    c.rect((0, 167, FX1, 168), fill=P["rule"])
    c.text((28, 66), "FEATURE  ·  NO. 07", font("sans-b", 9), P["accent"], "lm", tracking=2.2)
    c.text((26, 108), "The Quiet Archive", font("serif-k", 34), P["text"], "ls")
    c.text((28, 132), "2024  ·  Narrative puzzle  ·  Inkwell Studio  ·  18h", font("serif-i", 11), P["muted"], "lm")
    for i in range(5):
        c.star(32 + i * 14, 152, 5.2, P["accent"] if i < 4 else P["rule"])
    c.text((106, 152), "4.0 / 5", font("sans-b", 9.5), P["muted"], "lm")
    # Play button: solid ink block, sharp.
    c.rect((FX1 - 132, 112, FX1 - 28, 146), fill=P["play"], r=2)
    c.play_icon(FX1 - 108, 129, 11, P["play_text"])
    c.text((FX1 - 94, 129), "PLAY", font("sans-b", 11), P["play_text"], "lm", tracking=2.5)
    c.rect((FX1 - 178, 112, FX1 - 142, 146), outline=P["text"], width=1, r=2)
    c.rect((FX1 - 166, 128, FX1 - 154, 130), fill=P["text"])
    # Reading column.
    c.text((28, 192), "I.", font("serif-b", 13), P["accent"], "lm")
    c.text((46, 192), "Overview", font("serif-b", 14), P["text"], "lm")
    # Drop cap paragraph.
    c.text((28, 238), "T", font("serif-k", 40), P["accent"], "ls")
    c.lines(58, 210, 300, 3, mix(P["page"], P["text"], 0.42), gap=11, h=4, seed=11, last=0.95)
    c.lines(28, 243, 330, 4, mix(P["page"], P["text"], 0.42), gap=11, h=4, seed=12)
    c.rect((28, 296, 360, 297), fill=P["rule"])
    c.text((28, 314), "II.", font("serif-b", 13), P["accent"], "lm")
    c.text((50, 314), "Screenshots", font("serif-b", 14), P["text"], "lm")
    for i, art in enumerate(("bauhaus", "glacier", "desert")):
        x = 28 + i * 112
        c.rect((x, 330, x + 104, 400), fill=P["lift"], outline=P["rule"])
        c.image(cover_art(art, 300, 200, seed=40 + i), (x + 4, 334, x + 100, 396))
    c.rect((28, 418, 360, 419), fill=P["rule"])
    c.text((28, 436), "III.", font("serif-b", 13), P["accent"], "lm")
    c.text((54, 436), "Timeline", font("serif-b", 14), P["text"], "lm")
    for i, (date, ev) in enumerate((("Nov 02", "Finished chapter four"), ("Oct 28", "Unlocked “Marginalia”"), ("Oct 20", "First played"))):
        y = 462 + i * 30
        c.rect((33, y - 3, 39, y + 3), fill=P["accent"] if i == 0 else P["rule"])
        if i < 2:
            c.rect((35.5, y + 4, 36.5, y + 27), fill=P["rule"])
        c.text((50, y), date.upper(), font("sans-b", 8.5), P["muted"], "lm", tracking=1.2)
        c.text((104, y), ev, font("serif", 11), P["text"], "lm")
    # Side column.
    c.rect((384, 184, 385, 580), fill=P["rule"])
    c.rect((400, 184, 580, 418), fill=P["lift"], outline=P["rule"])
    c.image(cover_art("bauhaus", 300, 450, seed=5), (406, 190, 574, 412))
    c.rect((418, 330, 562, 372), fill="#faf7f0", outline="#1c1917")
    c.text((490, 345), "THE QUIET", font("serif-k", 13), "#1c1917", "mm", tracking=1)
    c.text((490, 361), "ARCHIVE", font("serif-k", 13), "#a83c18", "mm", tracking=3)
    for i, (k, v) in enumerate((("Developer", "Inkwell Studio"), ("Genre", "Puzzle · Story"), ("Released", "Sept 2024"))):
        y = 436 + i * 20
        c.text((400, y), k.upper(), font("sans-b", 8), P["muted"], "lm", tracking=1.2)
        c.text((580, y), v, font("serif", 10.5), P["text"], "rm")
    c.rect((400, 500, 580, 501), fill=P["rule"])
    c.text((400, 516), "HOW LONG TO BEAT", font("sans-b", 8), P["muted"], "lm", tracking=1.2)
    for i, (lab, frac) in enumerate((("Main", 0.45), ("Extras", 0.7), ("Complete", 1.0))):
        y = 532 + i * 15
        c.text((400, y), lab, font("serif", 9.5), P["text"], "lm")
        c.rect((452, y - 2, 452 + 128 * frac, y + 2), fill=P["accent"] if i == 0 else mix(P["page"], P["text"], 0.35))
    # Library (right).
    c.rect((FX1, 42, W, H), fill=P["panel"])
    c.rect((FX1, 42, FX1 + 1, H), fill=P["rule"])
    c.text((FX1 + 18, 64), "THE LIBRARY", font("sans-b", 9), P["accent"], "lm", tracking=2.2)
    c.text((W - 18, 64), "248 titles", font("serif-i", 10), P["muted"], "rm")
    c.rect((FX1 + 18, 78, W - 18, 79), fill=P["rule"])
    cw, ch, gap = 100, 158, 12
    for i in range(6):
        col, row = i % 3, i // 3
        x = FX1 + 22 + col * (cw + gap)
        y = 92 + row * (ch + 14 + 92) if False else 92 + row * (ch + 82)
        title, art = GAMES[[5, 0, 3, 9, 1, 2][i]]
        c.rect((x, y, x + cw, y + ch + 46), fill=P["lift"], outline=P["rule"] if i != 0 else P["accent"], width=1 if i else 1.5)
        c.image(cover_art(art, 200, 300, seed=60 + i), (x + 5, y + 5, x + cw - 5, y + ch))
        c.rect((x + 5, y + ch + 6, x + cw - 5, y + ch + 7), fill=P["rule"])
        c.text((x + 6, y + ch + 20), title if len(title) < 15 else title[:13] + "…", font("serif-b", 10), P["text"], "lm")
        c.text((x + 6, y + ch + 35), ["18h", "42h", "6h", "New", "11h", "2h"][i] + " played" if i != 3 else "Not played", font("sans", 8.5), P["muted"], "lm")
    return c


def neon(bg_img):
    P = dict(page="#080514", panel="#120d28", lift="#1e1642", text="#f3efff", muted="#aba3d6", accent="#00e5ff", hot="#ff2e97", on="#1a0010")
    c = Canvas(bg=P["page"])
    c.image(bg_img, (0, 0, W, H))
    c.rect((0, 0, W, H), fill=(8, 5, 20, 120))
    # Top bar.
    c.glow((10, 10, W - 10, 50), P["accent"], r=10, blur=8, strength=0.55, width=2)
    c.rect((10, 10, W - 10, 50), fill=rgb(P["panel"], 235), r=10, outline=rgb(P["accent"], 170), width=1.2)
    for i in range(3):
        c.rect((24, 22 + i * 6, 40 if i != 1 else 34, 24 + i * 6), fill=P["accent"])
    c.text((52, 30), "CYBERGRID", font("mono-b", 13), P["text"], "lm", tracking=2)
    c.text((150, 30), "//", font("mono-b", 13), P["hot"], "lm")
    c.rect((340, 19, 620, 41), fill=rgb("#0d0920", 240), r=8, outline=rgb(P["accent"], 90))
    c.text((354, 30), "> search_library", font("mono", 10.5), P["muted"], "lm")
    for i, lab in enumerate(("ALL", "INSTALLED", "FAVS")):
        x = 650 + i * 62
        if i == 0:
            c.rect((x - 6, 20, x + 30, 40), fill=P["accent"], r=6)
        c.text((x, 30), lab, font("mono-b", 9), "#00161c" if i == 0 else P["muted"], "lm")
    c.rect((W - 60, 20, W - 40, 40), outline=rgb(P["accent"], 180), r=5)
    c.rect((W - 34, 20, W - 14, 40), outline=rgb(P["accent"], 180), r=5)
    # Library frame.
    L = (10, 60, 300, H - 10)
    c.glow(L, P["accent"], r=14, blur=8, strength=0.35, width=2)
    c.rect(L, fill=rgb(P["page"], 225), r=14, outline=rgb(P["accent"], 120), width=1.2)
    c.grad((24, 61, 286, 63), [(0, rgb(P["accent"])), (1, rgb(P["hot"]))], 0)
    c.text((24, 80), "LIBRARY.EXE", font("mono-b", 9.5), P["accent"], "lm", tracking=1)
    c.text((286, 80), "248", font("mono-b", 9.5), P["hot"], "rm")
    cw, chh = 82, 150
    for i in range(6):
        col, row = i % 3, i // 3
        x = 22 + col * (cw + 11)
        y = 94 + row * (chh + 12) + (0 if row < 2 else 0)
        title, art = [("Neon Requiem", "neoncity"), ("Driftline", "sunburst"), ("Static Bloom", "acid"), ("Velvet", "noir"), ("Starfall", "dusk"), ("Hollow Tide", "glacier")][i]
        sel = i == 0
        if sel:
            c.glow((x, y, x + cw, y + chh), P["hot"], r=8, blur=7, strength=0.8)
        c.rect((x, y, x + cw, y + chh), fill=P["panel"], r=8, outline=rgb(P["hot"] if sel else P["accent"], 230 if sel else 110), width=1.4 if sel else 1)
        c.rect((x + 1, y + 1, x + cw - 1, y + 16), fill=P["lift"], r=7)
        c.rect((x + 6, y + 6, x + 11, y + 11), fill=["#3dffb0", "#3dffb0", P["muted"], "#ffd23d", "#3dffb0", P["muted"]][i], r=3)
        c.rect((x + 15, y + 5, x + 40, y + 12), fill=rgb(P["accent"], 60), r=3)
        c.image(cover_art(art, 200, 300, seed=80 + i), (x + 1, y + 16, x + cw - 1, y + chh - 30))
        c.grad((x + 1, y + chh - 30, x + cw - 1, y + chh - 28), [(0, rgb(P["accent"])), (1, rgb(P["hot"]))], 0)
        c.text((x + 6, y + chh - 18), title.upper()[:12], font("mono-b", 7.5), P["text"], "lm")
        c.text((x + 6, y + chh - 8), ["PLAYING", "INSTALLED", "BACKLOG", "COMPLETED", "42H", "NEW"][i], font("mono", 6.5), P["muted"], "lm")
        if sel:
            c.glow((x + cw / 2 - 16, y + 62, x + cw / 2 + 16, y + 94), P["hot"], r=16, blur=6, strength=0.9)
            c.rect((x + cw / 2 - 16, y + 62, x + cw / 2 + 16, y + 94), fill=P["hot"], r=16)
            c.play_icon(x + cw / 2 + 2, y + 78, 13, P["on"])
    # Focus glass.
    F = (310, 60, W - 10, H - 10)
    c.glow(F, P["accent"], r=14, blur=8, strength=0.35, width=2)
    c.rect(F, fill=rgb("#140c32", 200), r=14, outline=rgb(P["accent"], 120), width=1.2)
    # Left flow: hero.
    hx0, hx1 = 326, 700
    c.image(cover_art("neoncity", 900, 500, seed=91), (hx0, 76, hx1, 280), r=12)
    c.grad((hx0, 180, hx1, 280), [(0, rgb(P["page"], 0)), (1, rgb(P["page"], 240))], 90, r=0)
    c.rect((hx0, 76, hx1, 280), outline=rgb(P["accent"], 140), r=12, width=1)
    c.glow((344, 216, 344 + 200, 250), P["accent"], blur=10, strength=0.25)
    c.text((344, 244), "NEON REQUIEM", font("sans-k", 28), "#ffffff", "ls", tracking=1)
    c.text((346, 266), "2026  //  SYNTH-ACTION  //  GRIDWORKS  //  27H", font("mono", 9), P["accent"], "ls")
    c.text((326, 302), "OVERVIEW", font("mono-b", 10), P["accent"], "lm", tracking=1.5)
    c.lines(326, 316, 370, 3, mix(P["panel"], P["text"], 0.38), gap=11, h=4, seed=31)
    c.grad((326, 356, 700, 357), [(0, rgb(P["accent"])), (1, rgb(P["accent"], 0))], 0)
    c.text((326, 372), "ACHIEVEMENTS", font("mono-b", 10), P["accent"], "lm", tracking=1.5)
    c.text((700, 372), "34 / 50", font("mono-b", 10), P["hot"], "rm")
    for i in range(9):
        x = 326 + i * 42
        unlocked = i < 6
        c.rect((x, 386, x + 34, 420), fill=P["lift"] if unlocked else P["panel"], r=8, outline=rgb(P["hot"] if unlocked else P["muted"], 160 if unlocked else 60))
        if unlocked:
            c.star(x + 17, 403, 9, [P["accent"], P["hot"], "#ffd23d"][i % 3])
    c.grad((326, 434, 700, 435), [(0, rgb(P["hot"])), (1, rgb(P["hot"], 0))], 0)
    c.text((326, 450), "SCREENSHOTS", font("mono-b", 10), P["accent"], "lm", tracking=1.5)
    for i, art in enumerate(("neoncity", "sunburst", "acid")):
        x = 326 + i * 126
        c.image(cover_art(art, 360, 220, seed=100 + i), (x, 464, x + 118, 532), r=8)
        c.rect((x, 464, x + 118, 532), outline=rgb(P["accent"], 90), r=8)
    c.text((326, 552), "TIMELINE", font("mono-b", 10), P["accent"], "lm", tracking=1.5)
    c.lines(326, 566, 300, 2, mix(P["panel"], P["text"], 0.3), gap=10, h=4, seed=33)
    # Right command deck.
    D = (714, 76, W - 26, H - 26)
    c.glow(D, P["accent"], r=14, blur=10, strength=0.55, width=2)
    c.rect(D, fill=rgb("#1a1140", 225), r=14, outline=rgb(P["accent"], 200), width=1.4)
    dx0, dx1 = D[0] + 14, D[2] - 14
    c.image(cover_art("neoncity", 300, 450, seed=91), (dx0, 90, dx1, 262), r=10)
    c.rect((dx0, 90, dx1, 262), outline=rgb(P["accent"], 140), r=10)
    c.text(((dx0 + dx1) / 2, 236), "NEON", font("sans-k", 18), "#ffffff", "ms", tracking=3)
    c.text(((dx0 + dx1) / 2, 252), "REQUIEM", font("mono-b", 9), P["hot"], "ms", tracking=3)
    c.glow((dx0, 274, dx1, 310), P["hot"], r=10, blur=10, strength=0.9)
    c.rect((dx0, 274, dx1, 310), fill=P["hot"], r=10)
    c.play_icon(dx0 + 62, 292, 14, P["on"])
    c.text((dx0 + 78, 292), "PLAY", font("mono-b", 14), P["on"], "lm", tracking=3)
    c.rect((dx0, 318, dx0 + 112, 342), fill=P["lift"], r=8, outline=rgb(P["accent"], 120))
    c.rect((dx0 + 10, 327, dx0 + 16, 333), fill="#3dffb0", r=3)
    c.text((dx0 + 22, 330), "PLAYING", font("mono-b", 9), P["text"], "lm")
    for i in range(2):
        x = dx1 - 24 - i * 30
        c.rect((x, 318, x + 24, 342), fill=P["lift"], r=12, outline=rgb(P["accent"], 120))
    c.grad((dx0, 354, dx1, 355), [(0, rgb(P["accent"])), (1, rgb(P["accent"], 0))], 0)
    for i in range(5):
        c.star(dx0 + 8 + i * 17, 370, 6.5, P["accent"] if i < 4 else rgb(P["muted"], 120))
    c.text((dx1, 370), "4.5", font("mono-b", 11), P["text"], "rm")
    for i, (k, v) in enumerate((("PLAYTIME", "27h 14m"), ("LAST RUN", "TODAY"), ("SIZE", "38.2 GB"), ("STORE", "STEAM"), ("HLTB", "19H"))):
        y = 394 + i * 22
        c.text((dx0, y), k, font("mono", 9), P["muted"], "lm")
        c.text((dx1, y), v, font("mono-b", 9.5), P["accent"] if i == 0 else P["text"], "rm")
        if i < 4:
            c.rect((dx0, y + 11, dx1, y + 12), fill=rgb(P["accent"], 40))
    c.grad((dx0, 510, dx1, 511), [(0, rgb(P["hot"])), (1, rgb(P["hot"], 0))], 0)
    c.text((dx0, 528), "COPIES", font("mono-b", 9), P["accent"], "lm", tracking=1)
    c.rect((dx0, 538, dx1, 560), fill=P["panel"], r=6, outline=rgb(P["accent"], 70))
    c.text((dx0 + 8, 549), "steam  ·  native", font("mono", 9), P["text"], "lm")
    return c


def main():
    themes = HERE
    # Wallpapers first: the neon preview uses them.
    bg = synthwave(1280, 720, seed=4, sun=True)
    home = synthwave(1280, 720, seed=9, sun=False, skyline=True)
    for img, name in ((bg, "background.webp"), (home, "home.webp")):
        path = themes / "neon-arcade" / "images" / name
        img.save(path, "WEBP", quality=82, method=6)
        print(f"wrote {path.relative_to(themes.parent.parent)} ({path.stat().st_size // 1024} KB)")
    outputs = [
        (cinema("dark"), themes / "cinema-hero" / "preview.webp"),
        (cinema("light"), themes / "cinema-hero" / "preview-light.webp"),
        (paper("dark"), themes / "paper-editorial" / "preview.webp"),
        (paper("light"), themes / "paper-editorial" / "preview-light.webp"),
        (neon(bg), themes / "neon-arcade" / "preview.webp"),
    ]
    for canvas, path in outputs:
        canvas.save(path)
        print(f"wrote {path.relative_to(themes.parent.parent)} ({path.stat().st_size // 1024} KB)")


if __name__ == "__main__":
    main()
