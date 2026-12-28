#!/usr/bin/env python3
"""Seed a fresh worktree's debug build from a trusted local Cargo target (Linux)."""

import argparse
import fcntl
import subprocess
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def seed(source: Path, target: Path) -> None:
    # Cargo stores each package's fingerprints and outputs together in the
    # per-package layout. Skip local crates, incremental state and app binaries
    # from the other checkout. Cargo still validates the dependency fingerprints.
    packages = tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]
    registry = {p["name"] for p in packages if p.get("source", "").startswith("registry+")}
    registry -= {p["name"] for p in packages if not p.get("source", "").startswith("registry+")}
    src = source.resolve() / "debug"
    dst = target / "debug"
    if dst.exists() or dst.is_symlink():
        raise SystemExit(f"{dst} already exists. Run this before the first build.")
    if not (src / "build").is_dir() or not (src / ".cargo-build-lock").is_file() or not (src / ".cargo-lock").is_file():
        raise SystemExit(f"No supported Cargo build in {src}")

    with (src / ".cargo-lock").open() as clean_lock, (src / ".cargo-build-lock").open() as build_lock:
        try:
            for lock in (clean_lock, build_lock):
                fcntl.flock(lock, fcntl.LOCK_SH | fcntl.LOCK_NB)
        except BlockingIOError:
            raise SystemExit(f"{src} is busy. Choose an idle target or build normally.") from None

        deps = [
            p for p in (src / "build").iterdir()
            if p.name in registry and not p.is_symlink() and any(p.glob("*/fingerprint"))
        ]
        if not deps:
            raise SystemExit(f"No per-package Cargo cache in {src}. Build normally.")
        target.mkdir(parents=True, exist_ok=True)
        # Publish only a complete copy. A concurrent Cargo build creates its
        # lock files first, so rename cannot replace an active target.
        with tempfile.TemporaryDirectory(dir=target) as tmp:
            build = Path(tmp) / "debug" / "build"
            build.mkdir(parents=True)
            copy = subprocess.run(["cp", "-a", "--reflink=always", "--", *deps, build], stderr=subprocess.PIPE)
            if copy.returncode:
                reason = copy.stderr.decode(errors="replace").partition("\n")[0]
                raise SystemExit(f"Could not clone dependencies. Build normally. {reason}")
            build.parent.rename(dst)
    print(f"Seeded {len(deps)} dependencies in {dst}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="trusted worktree's target directory")
    parser.add_argument("--target-dir", type=Path, default=ROOT / "target")
    args = parser.parse_args()
    try:
        seed(args.source, args.target_dir)
    except OSError as e:
        parser.error(str(e))
