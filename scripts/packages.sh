#!/usr/bin/env bash
# Builds the system packages of a release into dist/ with nfpm
# (packaging/nfpm.yaml): heronite_<v>-1_amd64.deb, heronite-<v>-1.x86_64.rpm
# and heronite-<v>-1-x86_64.pkg.tar.zst. They hold the same binaries as the
# AppImage; users install the downloaded file (apt install ./file.deb,
# dnf install ./file.rpm, pacman -U file), and the app updates them later
# through the same package manager.
#   usage: scripts/packages.sh [version]
#   env:   NFPM=path to nfpm (2.48+ for Arch optdepends, default: on PATH)
#          BIN=folder of the binaries (default: target/release)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
VERSION=${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}
NFPM=${NFPM:-nfpm}
BIN=${BIN:-target/release}
[[ $BIN == /* ]] || BIN="$ROOT/$BIN"

[[ -x $BIN/heronite-rs && -x $BIN/heronite-epic-login && -x $BIN/heronite-ext-host ]] ||
  cargo build --release -p heronite -p heronite-epic-login -p heronite-ext-host

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
MARKERS=$WORK/markers
mkdir -p "$MARKERS"
for format in deb rpm arch; do
  printf '%s\n' "$format" > "$MARKERS/package-format-$format"
done
# nfpm does not expand variables in file paths: fill the config in.
sed -e "s|\${VERSION}|$VERSION|g" -e "s|\${BIN}|$BIN|g" -e "s|\${MARKERS}|$MARKERS|g" packaging/nfpm.yaml > "$WORK/nfpm.yaml"

mkdir -p dist
rm -f dist/heronite_*.deb dist/heronite-*.rpm dist/heronite-*.pkg.tar.zst
"$NFPM" package --config "$WORK/nfpm.yaml" --packager deb --target dist/
# tar rounds fractional seconds while nFPM truncates them in .MTREE.
# Use whole seconds for both so pacman -Qkk can verify the installed files.
SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(date +%s)}" \
  "$NFPM" package --config "$WORK/nfpm.yaml" --packager archlinux --target dist/

# nfpm's pure-Go xz/zstd writers produce a noticeably larger .rpm payload than
# native liblzma (`w9.xzdio`). Prefer `rpmbuild` when installed (CI has `rpm`)
# and fall back to nfpm otherwise.
if command -v rpmbuild >/dev/null; then
  RPMTOP=$WORK/rpmbuild
  mkdir -p "$RPMTOP"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}
  cat > "$RPMTOP/SPECS/heronite.spec" <<SPEC
%define _binary_payload w9.xzdio
%define _build_id_links none
%define debug_package %{nil}
%define __os_install_post %{nil}

Name:           heronite
Version:        ${VERSION}
Release:        1
Summary:        Fast native game launcher for Steam, Epic, GOG, emulators and more
License:        GPL-3.0-only
URL:            https://heronite.app
Group:          Amusements/Games
Vendor:         Heronite
Packager:       RafaGoulartB <rafagoulartb@gmail.com>
AutoReqProv:    no
Requires:       glibc >= 2.35
Requires:       systemd-libs
Requires:       libxcb
Requires:       libxkbcommon
Requires:       libxkbcommon-x11
Requires:       vulkan-loader
Requires:       libwayland-client
Requires:       fontconfig
Recommends:     webkit2gtk4.1
Recommends:     mesa-vulkan-drivers
Recommends:     xdg-utils
Recommends:     polkit
Recommends:     bubblewrap

%description
Every game you own in one Collection: Steam, Epic Games, GOG, Amazon Games,
Battle.net, EA app, Ubisoft Connect, Rockstar Games, emulated ROMs, and
native Linux and Windows games, launched natively, with Wine or Proton, or
through an emulator. Records every session, with play time statistics and a
controller-first console mode.

%install
install -Dm0755 "${BIN}/heronite-rs" %{buildroot}/usr/bin/heronite-rs
install -Dm0755 "${BIN}/heronite-epic-login" %{buildroot}/usr/bin/heronite-epic-login
install -Dm0755 "${BIN}/heronite-ext-host" %{buildroot}/usr/bin/heronite-ext-host
install -Dm0644 "${ROOT}/packaging/linux/app.heronite.Heronite.desktop" %{buildroot}/usr/share/applications/app.heronite.Heronite.desktop
install -Dm0644 "${ROOT}/packaging/linux/app.heronite.Heronite.png" %{buildroot}/usr/share/icons/hicolor/256x256/apps/app.heronite.Heronite.png
install -Dm0644 "${ROOT}/packaging/linux/app.heronite.Heronite.metainfo.xml" %{buildroot}/usr/share/metainfo/app.heronite.Heronite.metainfo.xml
install -Dm0644 "${ROOT}/LICENSE" %{buildroot}/usr/share/doc/heronite/LICENSE
install -Dm0644 "${ROOT}/THIRD-PARTY-NOTICES.md" %{buildroot}/usr/share/doc/heronite/THIRD-PARTY-NOTICES.md
cp -r "${ROOT}/licenses" %{buildroot}/usr/share/doc/heronite/licenses
install -Dm0644 "${MARKERS}/package-format-rpm" %{buildroot}/usr/share/heronite/package-format

%files
/usr/bin/heronite-rs
/usr/bin/heronite-epic-login
/usr/bin/heronite-ext-host
/usr/share/applications/app.heronite.Heronite.desktop
/usr/share/icons/hicolor/256x256/apps/app.heronite.Heronite.png
/usr/share/metainfo/app.heronite.Heronite.metainfo.xml
/usr/share/doc/heronite/
/usr/share/heronite/package-format
SPEC
  rpmbuild -bb --quiet --target x86_64 --define "_topdir $RPMTOP" "$RPMTOP/SPECS/heronite.spec"
  cp "$RPMTOP/RPMS/x86_64/heronite-${VERSION}-1.x86_64.rpm" dist/
else
  "$NFPM" package --config "$WORK/nfpm.yaml" --packager rpm --target dist/
fi

# nfpm compresses .pkg.tar.zst at zstd's default level (~3) and .deb's
# data.tar.xz without an x86 BCJ filter. Recompressing both payloads keeps the
# exact package contents and metadata while cutting download size further.
if command -v zstd >/dev/null; then
  for pkg in dist/heronite-*-x86_64.pkg.tar.zst; do
    zstd -dc "$pkg" | zstd -19 -T0 -o "$WORK/pkg.tar.zst"
    mv "$WORK/pkg.tar.zst" "$pkg"
  done
fi
if command -v xz >/dev/null && command -v ar >/dev/null; then
  for deb in dist/heronite_*_amd64.deb; do
    DEB_WORK=$WORK/deb
    rm -rf "$DEB_WORK" && mkdir -p "$DEB_WORK"
    (
      cd "$DEB_WORK"
      ar x "$ROOT/$deb"
      if [[ -f data.tar.xz ]]; then
        xz -dc data.tar.xz | xz --x86 --lzma2=preset=9e -T0 > data.tar.xz.new
        mv data.tar.xz.new data.tar.xz
        rm -f "$WORK/repacked.deb"
        ar rc "$WORK/repacked.deb" debian-binary control.tar.* data.tar.xz
        mv "$WORK/repacked.deb" "$ROOT/$deb"
      fi
    )
  done
fi

ls -l dist/heronite_*.deb dist/heronite-*.rpm dist/heronite-*.pkg.tar.zst
