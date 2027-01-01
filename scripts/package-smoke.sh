#!/usr/bin/env bash
# Installs the packages in dist/ on clean containers of the oldest and newest
# supported systems and checks that every library resolves, the app starts
# (`--help`), the extension host starts (and ends at the end of its input)
# and the update marker is in place. The AppImage gets the same
# check on systems with only the libraries it may expect (glibc, libxcb), like
# the AppImageHub test. The containers run side by side, and what each one said
# is printed when it ends. Needs docker.
#   usage: scripts/package-smoke.sh [deb|rpm|arch|appimage ...]   (default: all)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST=$ROOT/dist
# Containers at the same time.
JOBS=4
formats=("$@")
[[ ${#formats[@]} -gt 0 ]] || formats=(deb rpm arch appimage)
for format in "${formats[@]}"; do
  [[ $format =~ ^(deb|rpm|arch|appimage)$ ]] || { echo "unknown format: $format" >&2; exit 2; }
done

LOGS=$(mktemp -d)
trap 'rm -rf "$LOGS"' EXIT

# Inside the container: no missing library, the app runs, the marker says $1.
# The Epic login helper only needs its libraries where the package manager
# installs recommended packages (apt, dnf).
CHECK='
set -e
for bin in heronite-rs heronite-ext-host; do
  libs=$(ldd /usr/bin/$bin)
  missing=$(echo "$libs" | grep "not found" || true)
  [ -z "$missing" ] || { echo "$bin: $missing"; exit 1; }
done
if [ "$2" = with-recommends ]; then
  libs=$(ldd /usr/bin/heronite-epic-login)
  missing=$(echo "$libs" | grep "not found" || true)
  [ -z "$missing" ] || { echo "heronite-epic-login: $missing"; exit 1; }
fi
icon=$(sed -n "s/^Icon=//p" /usr/share/applications/app.heronite.Heronite.desktop)
test -s "/usr/share/icons/hicolor/256x256/apps/$icon.png"
if [ "$1" = arch ]; then
  pacman -Qkk heronite
  (cd /licenses && find . -type f -exec sha256sum {} +) |
    (cd /usr/share/doc/heronite/licenses && sha256sum --check --quiet)
  test -s /usr/share/icons/hicolor/index.theme
  test -s /usr/share/icons/hicolor/256x256/apps/app.heronite.Heronite.png
  info=$(bsdtar -xOf /dist/heronite-*-x86_64.pkg.tar.zst .PKGINFO)
  for dep in libgcc hicolor-icon-theme; do
    echo "$info" | grep -Fxq "depend = $dep" || { echo "Missing dependency: $dep"; exit 1; }
  done
  if echo "$info" | grep -Fx "depend = gcc-libs"; then exit 1; fi
  for dep in webkit2gtk-4.1 vulkan-driver xdg-utils polkit bubblewrap; do
    echo "$info" | grep -Fq "optdepend = $dep:" || { echo "Missing optional dependency: $dep"; exit 1; }
  done
fi
help=$(heronite-rs --help)
echo "$help" | head -1
heronite-ext-host </dev/null
[ "$(cat /usr/share/heronite/package-format)" = "$1" ]
echo "ok: $1 on $(. /etc/os-release; echo "$PRETTY_NAME")"
'

# Inside the container: the AppImage finds every library and runs.
APPIMAGE_CHECK='
set -e
cd /tmp && /dist/Heronite-x86_64.AppImage --appimage-extract >/dev/null
icon=$(sed -n "s/^Icon=//p" squashfs-root/app.heronite.Heronite.desktop)
test -s "squashfs-root/$icon.png"
for bin in heronite-rs heronite-ext-host; do
  libs=$(ldd squashfs-root/usr/bin/$bin)
  missing=$(echo "$libs" | grep "not found" || true)
  [ -z "$missing" ] || { echo "AppImage $bin: $missing"; exit 1; }
done
help=$(squashfs-root/AppRun --help)
echo "$help" | head -1
squashfs-root/usr/bin/heronite-ext-host </dev/null
echo "ok: AppImage on $(. /etc/os-release; echo "$PRETTY_NAME")"
'

# One check in the background, with its output in a file until it ends, so
# that two of them never mix. Only a check that passes leaves a .passed file:
# one that dies in any other way counts as failed too.
started=()
start() {
  local title=$1 log=$LOGS/${#started[@]}
  shift
  started+=("$title")
  while (($(jobs -rp | wc -l) >= JOBS)); do wait -n || true; done
  {
    code=0
    { echo "== $title"; "$@" || code=$?; } >"$log" 2>&1
    flock "$LOGS" cat "$log"
    [[ $code -eq 0 ]] && touch "$log.passed"
  } &
}

run() {
  local image=$1 format=$2 recommends=$3 install=$4
  shift 4
  start "$image ($format)" \
    docker run --rm -v "$DIST:/dist:ro" "$@" "$image" sh -c "$install && sh -c '$CHECK' check $format $recommends"
}

for format in "${formats[@]}"; do
  case $format in
    deb)
      for image in ubuntu:22.04 debian:12 ubuntu:24.04; do
        run "$image" deb with-recommends \
          'export DEBIAN_FRONTEND=noninteractive; apt-get update -qq && apt-get install -y -qq /dist/heronite_*_amd64.deb >/dev/null'
      done
      ;;
    rpm)
      run fedora:41 rpm with-recommends 'dnf install -y -q /dist/heronite-*.x86_64.rpm >/dev/null'
      ;;
    arch)
      # The Arch image skips documentation. Include our licenses in the integrity check.
      run archlinux:latest arch no-recommends '
        pacman -Syu --noconfirm --needed >/dev/null &&
        printf "\n[options]\nNoExtract = !usr/share/doc/heronite/*\n" >> /etc/pacman.conf &&
        pacman -U --noconfirm /dist/heronite-*-x86_64.pkg.tar.zst >/dev/null' \
        -v "$ROOT/licenses:/licenses:ro"
      ;;
    appimage)
      for spec in 'ubuntu:22.04|apt-get update -qq && apt-get install -y -qq libxcb1 >/dev/null' \
                  'fedora:41|dnf install -y -q libxcb >/dev/null' \
                  'archlinux:latest|pacman -Sy --noconfirm --needed libxcb >/dev/null'; do
        start "${spec%%|*} (appimage)" \
          docker run --rm -e DEBIAN_FRONTEND=noninteractive -v "$DIST:/dist:ro" "${spec%%|*}" \
            sh -c "${spec#*|} && sh -c '$APPIMAGE_CHECK'"
      done
      ;;
  esac
done

wait
failed=0
for i in "${!started[@]}"; do
  [[ -e $LOGS/$i.passed ]] || { echo "package-smoke.sh: failed: ${started[i]}" >&2; failed=1; }
done
exit $failed
