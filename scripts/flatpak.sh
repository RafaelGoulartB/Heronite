#!/usr/bin/env bash
# Builds the Flatpak (packaging/flatpak/app.heronite.Heronite.yml) into
# dist/Heronite-x86_64.flatpak, a single-file bundle users install with
# `flatpak install --user ./Heronite-x86_64.flatpak` (the GNOME runtime
# comes from Flathub). The build is offline: packaging/flatpak/
# cargo-sources.json, made here from Cargo.lock by flatpak-cargo-generator
# (pinned below), lists every crate for flatpak-builder to download first.
#   usage: scripts/flatpak.sh [--install]
#          --install also installs the build for this user
#   needs: flatpak, flatpak-builder (else the org.flatpak.Builder Flatpak),
#          python3; the SDK and its extensions are installed from Flathub
#          for this user when missing
#   env:   FLATPAK_BUILDER=command of flatpak-builder (default: on PATH,
#          else flatpak run org.flatpak.Builder)
#          FLATPAK_STATE=flatpak-builder's cache folder (default:
#          target/flatpak/state; CI keeps it between runs)
#          HERONITE_FLATPAK_FAST=1 builds unoptimized, without LTO, with
#          256 codegen units and unstripped (pull-request CI); off by default,
#          so releases and local builds use the manifest as it is
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
ID=app.heronite.Heronite
MANIFEST=packaging/flatpak/$ID.yml
NAME=Heronite-x86_64.flatpak
INSTALL=false
[[ ${1:-} == --install ]] && INSTALL=true

# flatpak-builder-tools' cargo/flatpak-cargo-generator.py at this commit.
GENERATOR_COMMIT=41c20aa10819cdb2a4f3ca171758a96d1955c018
GENERATOR_SHA256=0a2db6be87d75910facef28ab46d4d6460802e8419ab850d0caa6a364d26b380

if [[ -n ${FLATPAK_BUILDER:-} ]]; then
  read -ra BUILDER <<<"$FLATPAK_BUILDER"
elif command -v flatpak-builder >/dev/null; then
  BUILDER=(flatpak-builder)
else
  BUILDER=(flatpak run org.flatpak.Builder)
  # The Flatpak of flatpak-builder installs the SDK and builds through the
  # host's flatpak over the session bus: without a session (CI), a bus of
  # its own for the whole build.
  if [[ -z ${DBUS_SESSION_BUS_ADDRESS:-} && -z ${HERONITE_FLATPAK_BUS:-} ]]; then
    HERONITE_FLATPAK_BUS=1 exec dbus-run-session -- "$0" "$@"
  fi
fi

OUT=target/flatpak
STATE=${FLATPAK_STATE:-$OUT/state}
mkdir -p "$OUT"
WORK=$(mktemp -d)
# Beside the manifest, so its relative paths (`path: ../..`,
# cargo-sources.json) resolve the same.
FAST_MANIFEST=packaging/flatpak/.ci-fast.yml
trap 'rm -rf "$WORK" "$FAST_MANIFEST"' EXIT

# The crates of Cargo.lock as flatpak-builder sources. The generator runs in
# a virtual environment of its own, with the libraries it needs.
curl -fsSL -o "$WORK/flatpak-cargo-generator.py" \
  "https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/$GENERATOR_COMMIT/cargo/flatpak-cargo-generator.py"
echo "$GENERATOR_SHA256  $WORK/flatpak-cargo-generator.py" | sha256sum -c --quiet -
python3 -m venv "$WORK/venv"
"$WORK/venv/bin/pip" install --quiet --disable-pip-version-check 'aiohttp>=3.9.5,<4' 'PyYAML>=6.0.2,<7' 'tomlkit>=0.13.3,<1'
"$WORK/venv/bin/python" -I "$WORK/flatpak-cargo-generator.py" Cargo.lock -o packaging/flatpak/cargo-sources.json

# HERONITE_FLATPAK_FAST=1: a copy of the manifest whose heronite module
# overrides the release profile, for a quicker CI build. The real manifest
# is never changed.
BUILD_MANIFEST=$MANIFEST
if [[ ${HERONITE_FLATPAK_FAST:-0} == 1 ]]; then
  "$WORK/venv/bin/python" -I - "$MANIFEST" "$FAST_MANIFEST" <<'PY'
import re
import sys

import tomlkit
import yaml

src, dst = sys.argv[1], sys.argv[2]
text = open(src, encoding="utf-8").read()
pattern = re.compile(r"^( +)CARGO_NET_OFFLINE: 'true'\n", re.M)
found = len(pattern.findall(text))
if found != 1:
    sys.exit(f"{src}: expected one CARGO_NET_OFFLINE: 'true' line, found {found}")
overrides = {
    "CARGO_PROFILE_RELEASE_OPT_LEVEL": "0",
    "CARGO_PROFILE_RELEASE_LTO": "false",
    "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "256",
    "CARGO_PROFILE_RELEASE_STRIP": "false",
}
text = pattern.sub(
    lambda m: m.group(0) + "".join(f"{m.group(1)}{k}: '{v}'\n" for k, v in overrides.items()),
    text,
)
build = "cargo --offline build --release "
if text.count(build) != 1:
    sys.exit(f"{src}: expected one `{build}` command")
# Per-package overrides in Cargo.toml are not changed by CARGO_PROFILE_RELEASE_*
# env vars, so reset every `[profile.release.package.*]` override explicitly.
cargo_toml = tomlkit.parse(open("Cargo.toml", encoding="utf-8").read())
pkg_overrides = sorted(cargo_toml.get("profile", {}).get("release", {}).get("package", {}).keys())
cfg_flags = [
    "--config profile.release.package.heronite.codegen-units=256",
    "--config profile.release.package.heronite.strip=false",
]
cfg_flags.extend(f"--config profile.release.package.{pkg}.opt-level=0" for pkg in pkg_overrides)
text = text.replace(build, build + " ".join(cfg_flags) + " ")
modules = {m["name"]: m for m in yaml.safe_load(text)["modules"] if isinstance(m, dict)}
env = modules["heronite"]["build-options"]["env"]
if env.get("CARGO_NET_OFFLINE") != "true" or any(env.get(k) != v for k, v in overrides.items()):
    sys.exit(f"{dst}: the overrides did not land in the heronite module's env")
with open(dst, "w", encoding="utf-8") as f:
    f.write(text)
PY
  BUILD_MANIFEST=$FAST_MANIFEST
  echo "HERONITE_FLATPAK_FAST=1: building $BUILD_MANIFEST (opt-level 0, no LTO, 256 codegen units)"
fi

# The repository is the build's output; the bundle is made from it. Like
# Flathub's own build (`flathub-build`), the AppStream data's screenshots and
# icon are copied into the repository with their links changed to Flathub's
# server (what the linter's check of the repository asks for). Flathub also
# builds with --sandbox, which does not take this manifest's `dir` source.
"${BUILDER[@]}" --user --install-deps-from=flathub --force-clean --disable-rofiles-fuse \
  --mirror-screenshots-url=https://dl.flathub.org/media --compose-url-policy=full \
  --state-dir="$STATE" --repo="$OUT/repo" "$OUT/build" "$BUILD_MANIFEST"

mkdir -p dist
rm -f "dist/$NAME"
flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo "$OUT/repo" "dist/$NAME" "$ID"
if $INSTALL; then
  flatpak install --user --noninteractive --reinstall "dist/$NAME"
fi
echo "dist/$NAME"
