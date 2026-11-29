#!/usr/bin/env python3
"""Makes console mode's navigation sounds (app/assets/sounds/console/*.wav)
from "UI Utility Pack Vol 1" by JC Sounds (CC BY 4.0,
https://opengameart.org/content/jc-sounds-ui-utility-pack-vol-1; see
THIRD-PARTY-NOTICES.md).

Two styles, each from one set of the pack so its four sounds belong
together:

* classic: set 11, tiny ticks and quick two-note blips (the default).
* retro:   set 1, low notes (220-470 Hz) like an old game console's, that
           rise for yes and fall for back.

Every sound is cut to where it is heard, faded in and out (no click at
either end), low-passed (nothing sharp above ~4 kHz) and set to the same
loudness as the others of its kind (the typical peak at 0.6, none past
0.98); the app scales them by the volume. The files are 44.1 kHz mono
16-bit WAVs with a plain 44-byte header (what `console/sound.rs` reads).

    usage: scripts/console-sounds.py <the pack's "UI Utility Pack Vol 1" folder> [out_dir] [--demo demo_dir]

Needs numpy and ffmpeg.
"""

import os
import struct
import subprocess
import sys

import numpy as np

RATE = 44100

# style -> sound -> file in the pack.
PICK = {
    "classic": {
        "move": "Set 11/UI_Single_Set 11_01.wav",
        "confirm": "Set 11/UI_TwoNote Up_Set 11_01.wav",
        "back": "Set 11/UI_TwoNote Down_Set 11_01.wav",
        "tab": "Set 11/UI_TwoNote Up_Set 11_02.wav",
    },
    "retro": {
        "move": "Set 1/UI_Single_Set 1_01.wav",
        "confirm": "Set 1/UI_Flourish Up_Set 1_01.wav",
        "back": "Set 1/UI_Flourish Down_Set 1_01.wav",
        "tab": "Set 1/UI_TwoNote_Set 1_01.wav",
    },
}

# Where the highs are taken off, per style.
LOW_PASS = {"classic": 4000.0, "retro": 3500.0}

# How loud each sound is next to the others (RMS of its loudest 30 ms, dB):
# moving is heard most, so it is the quietest.
LOUDNESS = {"move": -9.0, "confirm": -4.0, "back": -5.0, "tab": -6.0}


def biquad(x, kind, fc, q=0.707):
    w0 = 2 * np.pi * fc / RATE
    al, c = np.sin(w0) / (2 * q), np.cos(w0)
    b = [(1 - c) / 2, 1 - c, (1 - c) / 2] if kind == "lp" else [(1 + c) / 2, -(1 + c), (1 + c) / 2]
    a = [1 + al, -2 * c, 1 - al]
    y = np.zeros_like(x)
    x1 = x2 = y1 = y2 = 0.0
    for i, v in enumerate(x):
        r = (b[0] * v + b[1] * x1 + b[2] * x2 - a[1] * y1 - a[2] * y2) / a[0]
        x2, x1, y2, y1 = x1, v, y1, r
        y[i] = r
    return y


def load(path):
    raw = subprocess.run(
        ["ffmpeg", "-v", "quiet", "-i", path, "-ac", "1", "-ar", str(RATE), "-f", "f64le", "-"], capture_output=True, check=True
    ).stdout
    return np.frombuffer(raw, dtype=np.float64).copy()


def shape(x, low_pass):
    a = np.abs(x)
    heard = np.nonzero(a > a.max() * 0.005)[0]
    x = x[max(0, heard[0] - int(0.001 * RATE)) : heard[-1] + 1]
    x = biquad(biquad(x, "lp", low_pass), "lp", low_pass)  # 24 dB per octave
    x = biquad(x, "hp", 80.0)
    fi = min(len(x) // 4, int(0.002 * RATE))
    fo = min(len(x) // 3, int(0.025 * RATE))
    x[:fi] *= 0.5 - 0.5 * np.cos(np.pi * np.arange(fi) / fi)
    x[-fo:] *= 0.5 + 0.5 * np.cos(np.pi * np.arange(fo) / fo)
    x[0] = x[-1] = 0.0
    return x


def short_rms(x):
    w = min(len(x), int(0.03 * RATE))
    return np.sqrt(np.convolve(x**2, np.ones(w) / w, mode="valid").max())


def write_wav(path, x):
    s = (np.clip(x, -1, 1) * 32767).round().astype("<i2").tobytes()
    head = b"RIFF" + struct.pack("<I", 36 + len(s)) + b"WAVEfmt "
    head += struct.pack("<IHHIIHH", 16, 1, 1, RATE, RATE * 2, 2, 16) + b"data" + struct.pack("<I", len(s))
    with open(path, "wb") as f:
        f.write(head + s)


def mix(parts):
    end = max(int(o * RATE) + len(s) for o, s in parts)
    out = np.zeros(end)
    for o, s in parts:
        i = int(o * RATE)
        out[i : i + len(s)] += s
    return out


def main():
    args = sys.argv[1:]
    demo = None
    if "--demo" in args:
        i = args.index("--demo")
        demo = args[i + 1]
        del args[i : i + 2]
    if not args:
        sys.exit(__doc__)
    pack = args[0]
    out = args[1] if len(args) > 1 else os.path.join(os.path.dirname(__file__), "..", "app", "assets", "sounds", "console")
    os.makedirs(out, exist_ok=True)
    sets = {}
    for style, files in PICK.items():
        sets[style] = {}
        for name, f in files.items():
            x = shape(load(os.path.join(pack, f)), LOW_PASS[style])
            sets[style][name] = x / short_rms(x) * 10 ** (LOUDNESS[name] / 20)
    # The typical peak at 0.6; a sound whose peak would go past full scale
    # (a sharp start on a quiet body) is brought down to just under it.
    typical = np.median([np.abs(x).max() for s in sets.values() for x in s.values()])
    for style, sounds in sets.items():
        for name in sounds:
            x = sounds[name] / typical * 0.6
            sounds[name] = x * min(1.0, 0.98 / np.abs(x).max())
            write_wav(os.path.join(out, f"{style}-{name}.wav"), sounds[name])
            print(f"{style}-{name}.wav {len(sounds[name]) * 1000 // RATE} ms, peak {np.abs(sounds[name]).max():.2f}")
        if demo:
            # As the app plays them at full volume (`LEVEL` in sound.rs).
            os.makedirs(demo, exist_ok=True)
            n = {k: v * 0.3 for k, v in sounds.items()}
            parts = [(0.3 + 0.15 * i, n["move"]) for i in range(5)]
            parts += [(1.4, n["confirm"]), (2.3, n["back"]), (3.1, n["tab"]), (3.6, n["tab"]), (4.3, n["move"]), (4.45, n["move"]), (4.8, n["confirm"])]
            write_wav(os.path.join(demo, f"demo-{style}.wav"), np.concatenate([mix(parts), np.zeros(RATE // 2)]))


if __name__ == "__main__":
    main()
