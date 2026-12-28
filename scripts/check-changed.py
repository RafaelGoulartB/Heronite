#!/usr/bin/env python3
"""Run local Rust checks for the current branch, including pending edits."""

import argparse
import json
import os
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def changed_files(base: str) -> list[str]:
    def git(*args: str) -> bytes:
        return subprocess.check_output(["git", *args], cwd=ROOT)

    # Include both sides of renames, even across crates. A diff against the
    # merge base covers committed, staged and unstaged edits in one pass.
    start = git("merge-base", "--", base, "HEAD").strip().decode("ascii")
    tracked = git("diff", "--no-renames", "--name-only", "-z", start, "--")
    new = git("ls-files", "-z", "--others", "--exclude-standard")
    return sorted({os.fsdecode(p) for p in (tracked + new).split(b"\0") if p})


def commands(check: str, files: list[str]) -> list[list[str]]:
    if check == "fmt":
        if any(Path(f).name in ("rustfmt.toml", ".rustfmt.toml", "Cargo.toml") for f in files):
            return [["cargo", "fmt", "--all", "--", "--check"]]
        rust = [f for f in files if f.endswith(".rs") and (ROOT / f).is_file() and not (ROOT / f).is_symlink()]
        edition = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["edition"]
        # Don't traverse all of app/src when only a module declaration changed.
        return [
            ["rustfmt", "--edition", edition, "--check", "--config", "skip_children=true", "--", *rust[i:i + 50]]
            for i in range(0, len(rust), 50)
        ]

    plan = json.loads(subprocess.check_output(
        [sys.executable, "scripts/ci-affected.py", "--github-output", "", "--files", *("./" + f for f in files)],
        cwd=ROOT,
    ))
    if not plan["run_rust"]:
        return []
    args = plan[f"{check}_args"].split()
    if check == "test":
        return [["cargo", "test", *args, "--lib", "--bins", "--tests", "--no-fail-fast"]]
    return [["cargo", "clippy", *args, "--all-targets", "--", "-D", "warnings"]]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("check", choices=["fmt", "test", "clippy"])
    parser.add_argument("--base", default="origin/main", help="compare from the merge base with this ref")
    args = parser.parse_args()
    try:
        files = changed_files(args.base)
        steps = commands(args.check, files)
        if not steps:
            print(f"No relevant changes for {args.check}.")
        for step in steps:
            print("+", *step, flush=True)
            subprocess.run(step, cwd=ROOT, check=True)
    except subprocess.CalledProcessError as error:
        return error.returncode
    return 0


if __name__ == "__main__":
    sys.exit(main())
