#!/usr/bin/env python3
"""Prune superseded GitHub Actions caches to keep the repository safely under the 10 GB quota.

Rules:
- Retired cache slots (no longer produced by any workflow) are deleted.
- Caches scoped to `refs/pull/<N>/merge` for closed/merged PRs are deleted.
- Within each recognized cache slot on `refs/heads/main` (and on open PRs), only
  the single newest entry (by `created_at`, tie-broken by `id`) is kept; older
  generations from previous `Cargo.lock`, `Cargo.toml`, or `flake.lock` hashes
  are deleted immediately.
- Unrecognized cache keys on `refs/heads/main` are never deleted.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from typing import Any

# Swatinem/rust-cache@v2 keys look like:
#   v0-rust-<job_or_shared>-<OS>-<ARCH>-<env8>-<lock8>
# For release-cache, `<shared>` is `release-<profile8>`, so normalize the
# profile hash away to group all release profile generations into one slot per
# OS/arch.
_RUST_RELEASE_RE = re.compile(
    r"^v0-rust-release-[0-9a-f]+-(?P<os>[^-]+)-(?P<arch>[^-]+)-[0-9a-f]+-[0-9a-f]+$",
    re.IGNORECASE,
)
_RUST_JOB_RE = re.compile(
    r"^v0-rust-(?P<job>.+?)-(?P<os>Linux|Windows_NT|Darwin)-(?P<arch>x64|arm64)-[0-9a-f]+-[0-9a-f]+$",
    re.IGNORECASE,
)
_NIX_DEPS_RE = re.compile(r"^nix-[0-9a-z]+-heronite-dependencies-\d+$")
_NIX_INSTALLER_RE = re.compile(r"^determinatesystem-nix-installer-(?P<target>.+)-[0-9a-f]{16,}$")
_FLATPAK_RE = re.compile(r"^flatpak-[0-9a-f]+$")
_PR_REF_RE = re.compile(r"^refs/pull/(?P<num>\d+)/merge$")

# Cache slots that workflows no longer produce (e.g. Windows ARM64 packaging now
# shares the `release` cache instead of saving its own `package` cache).
_RETIRED_SLOTS = frozenset({"rust:package:windows_nt:arm64"})


@dataclass(frozen=True)
class CacheEntry:
    id: int
    key: str
    ref: str
    size_in_bytes: int
    created_at: str
    last_accessed_at: str


def classify_cache_key(key: str) -> str | None:
    """Map a cache key to a stable logical slot name, or None if unrecognized."""
    m = _RUST_RELEASE_RE.match(key)
    if m:
        return f"rust:release:{m.group('os').lower()}:{m.group('arch').lower()}"
    m = _RUST_JOB_RE.match(key)
    if m:
        return f"rust:{m.group('job').lower()}:{m.group('os').lower()}:{m.group('arch').lower()}"
    if _NIX_DEPS_RE.match(key):
        return "nix:heronite-dependencies"
    m = _NIX_INSTALLER_RE.match(key)
    if m:
        return f"nix:installer:{m.group('target').lower()}"
    if _FLATPAK_RE.match(key):
        return "flatpak"
    return None


def select_caches_to_delete(
    caches: list[CacheEntry],
    open_prs: set[int],
) -> list[tuple[CacheEntry, str]]:
    """Return `(cache, reason)` pairs that should be deleted."""
    to_delete: list[tuple[CacheEntry, str]] = []
    grouped: dict[tuple[str, str], list[CacheEntry]] = {}

    for cache in caches:
        if cache.ref.startswith("refs/tags/"):
            to_delete.append((cache, f"tag-scoped cache {cache.ref}"))
            continue
        pr_match = _PR_REF_RE.match(cache.ref)
        if pr_match:
            pr_num = int(pr_match.group("num"))
            if pr_num not in open_prs:
                to_delete.append((cache, f"closed PR #{pr_num}"))
                continue

        slot = classify_cache_key(cache.key)
        if slot is None:
            continue
        if slot in _RETIRED_SLOTS:
            to_delete.append((cache, f"retired slot {slot}"))
            continue
        grouped.setdefault((cache.ref, slot), []).append(cache)

    for (ref, slot), entries in sorted(grouped.items()):
        if len(entries) <= 1:
            continue
        ordered = sorted(entries, key=lambda c: (c.created_at, c.id), reverse=True)
        newest = ordered[0]
        for older in ordered[1:]:
            to_delete.append((older, f"superseded in {slot} on {ref} by {newest.key}"))

    return to_delete


def _api_request(url: str, token: str, method: str = "GET") -> tuple[Any, dict[str, str]]:
    req = urllib.request.Request(
        url,
        method=method,
        headers={
            "Authorization": f"Bearer {token}",
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": "heronite-ci-prune-caches",
        },
    )
    with urllib.request.urlopen(req, timeout=30) as resp:
        headers = {k.lower(): v for k, v in resp.headers.items()}
        body = resp.read()
        return (json.loads(body) if body else None), headers


def _next_link(link_header: str | None) -> str | None:
    if not link_header:
        return None
    for part in link_header.split(","):
        if 'rel="next"' in part:
            m = re.search(r"<([^>]+)>", part)
            if m:
                return m.group(1)
    return None


def _list_caches(api_base: str, repo: str, token: str) -> list[CacheEntry]:
    url: str | None = f"{api_base}/repos/{repo}/actions/caches?per_page=100"
    out: list[CacheEntry] = []
    while url:
        data, headers = _api_request(url, token)
        for item in data.get("actions_caches", []):
            out.append(
                CacheEntry(
                    id=int(item["id"]),
                    key=str(item["key"]),
                    ref=str(item["ref"]),
                    size_in_bytes=int(item.get("size_in_bytes", 0)),
                    created_at=str(item.get("created_at", "")),
                    last_accessed_at=str(item.get("last_accessed_at", "")),
                )
            )
        url = _next_link(headers.get("link"))
    return out


def _list_open_prs(api_base: str, repo: str, token: str) -> set[int]:
    url: str | None = f"{api_base}/repos/{repo}/pulls?state=open&per_page=100"
    open_prs: set[int] = set()
    while url:
        data, headers = _api_request(url, token)
        for pr in data:
            open_prs.add(int(pr["number"]))
        url = _next_link(headers.get("link"))
    return open_prs


def _fmt_mb(num_bytes: int) -> str:
    return f"{num_bytes / (1024 * 1024):.1f} MB"


def _run_self_test() -> None:
    assert classify_cache_key("v0-rust-linux-tests-Linux-x64-f2441bb1-e27d9ee4") == "rust:linux-tests:linux:x64"
    assert classify_cache_key("v0-rust-windows-clippy-Windows_NT-x64-12edf579-e27d9ee4") == "rust:windows-clippy:windows_nt:x64"
    assert classify_cache_key("v0-rust-release-216ad2ed-Windows_NT-x64-abcd1234-e27d9ee4") == "rust:release:windows_nt:x64"
    assert classify_cache_key("v0-rust-release-96dcf977-Windows_NT-ARM64-abcd1234-2af9f36d") == "rust:release:windows_nt:arm64"
    assert classify_cache_key("v0-rust-package-Windows_NT-arm64-29ea3762-e27d9ee4") == "rust:package:windows_nt:arm64"
    assert classify_cache_key("nix-nf10mnczjmqblbw90p6lrpl0h1qa5bzk-heronite-dependencies-0") == "nix:heronite-dependencies"
    assert (
        classify_cache_key("determinatesystem-nix-installer-x86_64-linux-a4a9cae4330243fd4b1a01bb844ef633")
        == "nix:installer:x86_64-linux"
    )
    assert classify_cache_key("flatpak-2fef25a51febbb730e56f09b8266d6d40a0a5723a127b215330581c92d0601e6") == "flatpak"
    assert classify_cache_key("custom-future-cache-key") is None

    sample = [
        # Two generations of release-x64 (different profile hash AND lock hash): keep newer (#2)
        CacheEntry(1, "v0-rust-release-216ad2ed-Windows_NT-x64-11111111-aaaaaaaa", "refs/heads/main", 900, "2026-12-27T10:00:00Z", "2026-12-27T10:00:00Z"),
        CacheEntry(2, "v0-rust-release-96dcf977-Windows_NT-x64-11111111-bbbbbbbb", "refs/heads/main", 950, "2026-12-27T12:00:00Z", "2026-12-27T12:00:00Z"),
        # Single release-arm64: must be kept
        CacheEntry(3, "v0-rust-release-96dcf977-Windows_NT-arm64-22222222-bbbbbbbb", "refs/heads/main", 950, "2026-12-27T12:00:00Z", "2026-12-27T12:00:00Z"),
        # Retired arm64 package cache: must be deleted
        CacheEntry(4, "v0-rust-package-Windows_NT-arm64-29ea3762-e27d9ee4", "refs/heads/main", 1000, "2026-12-27T12:00:00Z", "2026-12-27T12:00:00Z"),
        # Two Nix generations: keep newer (#6)
        CacheEntry(5, "nix-oldhash0000000000000000000000000-heronite-dependencies-0", "refs/heads/main", 880, "2026-12-26T10:00:00Z", "2026-12-26T10:00:00Z"),
        CacheEntry(6, "nix-newhash0000000000000000000000000-heronite-dependencies-0", "refs/heads/main", 840, "2026-12-27T11:00:00Z", "2026-12-27T11:00:00Z"),
        # Closed PR cache: must be deleted
        CacheEntry(7, "flatpak-1234abcd", "refs/pull/792/merge", 280, "2026-12-27T11:00:00Z", "2026-12-27T11:00:00Z"),
        # Open PR with two flatpak caches: keep newer (#9), delete older (#8)
        CacheEntry(8, "flatpak-1111aaaa", "refs/pull/800/merge", 280, "2026-12-27T10:00:00Z", "2026-12-27T10:00:00Z"),
        CacheEntry(9, "flatpak-2222bbbb", "refs/pull/800/merge", 280, "2026-12-27T11:00:00Z", "2026-12-27T11:00:00Z"),
        # Unknown key on main: must be kept
        CacheEntry(10, "custom-future-cache-key", "refs/heads/main", 50, "2026-12-27T09:00:00Z", "2026-12-27T09:00:00Z"),
        # Tag-scoped cache: cannot be read by later releases or PRs, must be deleted
        CacheEntry(11, "flatpak-deadbeef", "refs/tags/v2.5.0", 280, "2026-12-27T08:00:00Z", "2026-12-27T08:00:00Z"),
    ]
    deleted = select_caches_to_delete(sample, open_prs={800})
    deleted_ids = {c.id for c, _ in deleted}
    assert deleted_ids == {1, 4, 5, 7, 8, 11}, f"unexpected deletions: {deleted}"
    print("self-test passed")


def main() -> int:
    parser = argparse.ArgumentParser(description="Prune superseded GitHub Actions caches.")
    parser.add_argument("--dry-run", action="store_true", help="Print planned deletions without deleting.")
    parser.add_argument("--self-test", action="store_true", help="Run built-in unit tests and exit.")
    args = parser.parse_args()

    if args.self_test:
        _run_self_test()
        return 0

    token = os.environ.get("GITHUB_TOKEN")
    repo = os.environ.get("GITHUB_REPOSITORY")
    api_base = os.environ.get("GITHUB_API_URL", "https://api.github.com").rstrip("/")
    if not token or not repo:
        print("error: GITHUB_TOKEN and GITHUB_REPOSITORY must be set", file=sys.stderr)
        return 1

    caches = _list_caches(api_base, repo, token)
    open_prs = _list_open_prs(api_base, repo, token)
    total_before = sum(c.size_in_bytes for c in caches)
    to_delete = select_caches_to_delete(caches, open_prs)
    reclaimed = sum(c.size_in_bytes for c, _ in to_delete)

    print(
        f"Found {len(caches)} cache(s) totalling {_fmt_mb(total_before)}; "
        f"open PRs: {len(open_prs)}; pruning {len(to_delete)} cache(s) ({_fmt_mb(reclaimed)})."
    )

    errors = 0
    for cache, reason in to_delete:
        action = "DRY-RUN delete" if args.dry_run else "Deleting"
        print(f"  {action} id={cache.id} ({_fmt_mb(cache.size_in_bytes)}, {cache.ref}): {cache.key} [{reason}]")
        if args.dry_run:
            continue
        try:
            _api_request(f"{api_base}/repos/{repo}/actions/caches/{cache.id}", token, method="DELETE")
        except urllib.error.HTTPError as exc:
            # 404 is harmless if GitHub evicted the entry concurrently.
            if exc.code == 404:
                print(f"    already gone (404): id={cache.id}")
            else:
                print(f"    failed ({exc.code}): id={cache.id}: {exc}", file=sys.stderr)
                errors += 1

    remaining = total_before - reclaimed
    print(f"Estimated remaining cache usage: {_fmt_mb(remaining)} / 10240.0 MB.")
    return 1 if errors else 0


if __name__ == "__main__":
    raise SystemExit(main())
