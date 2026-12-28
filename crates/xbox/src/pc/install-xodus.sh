#!/usr/bin/env bash
# Build upstream Xodus for this user. --wine installs its optional Wine
# build in the Wine Manager. Neither command starts a Microsoft session.
set -euo pipefail
umask 077

client=75c6fe755b245cfdb31086697c0d188e855c969a
wine=eab69739f15180b96797645ccade44c1c4414980
tools="${HERONITE_DATA_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/heronite}/tools"
[[ $(uname -sm) == "Linux x86_64" && $EUID -ne 0 && $tools == /* ]] || {
    echo "Run as a regular user on x86-64 Linux with an absolute data directory." >&2
    exit 1
}
case "${1:-}" in
    "") repo=xodus; revision=$client; dest="$tools/xodus" ;;
    --wine) repo=wine; revision=$wine; dest="$tools/wine/Xodus-Wine-${wine:0:7}" ;;
    *) echo "Usage: install-xodus.sh [--wine]" >&2; exit 2 ;;
esac
if [[ -e $dest || -L $dest ]]; then
    echo "Already present: $dest" >&2
    exit 1
fi

mkdir -p "${dest%/*}"
stage=$(mktemp -d "$tools/.xodus.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
# Keep the whole build in its own process group. If the app exits, only
# this shell receives the parent-death signal. Forward it to every worker.
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
set -m
(
    set +m
    export GIT_TERMINAL_PROMPT=0
    git init -q "$stage/src"
    cd "$stage/src"
    git fetch --depth 1 "https://github.com/xodus-gaming/$repo.git" "$revision"
    git checkout --quiet --detach FETCH_HEAD
    [[ $(git rev-parse HEAD) == "$revision" ]]

    if [[ $repo == xodus ]]; then
        cargo build --locked --release --target-dir "$stage/target" -p xodus-cli -p xodus-service
        mkdir "$stage/ready"
        install -m 700 "$stage/target/release/"{xodus-cli,xodus-service} "$stage/ready/"
    else
        git submodule update --init --depth 1 -- dlls/xgameruntime
        ./autogen.sh
        mkdir "$stage/build"
        cd "$stage/build"
        # This revision uses FFmpeg's removed AVBSFInternal API. Keep GStreamer.
        ../src/configure --prefix="$dest" --enable-archs=i386,x86_64 --disable-tests --with-mingw=clang --without-ffmpeg
        make -j"${JOBS:-2}"
        make install DESTDIR="$stage/root"
        mv "$stage/root$dest" "$stage/ready"
        [[ -x $stage/ready/bin/wine && -x $stage/ready/bin/wineserver ]]
    fi
) &
build=$!
trap 'kill -TERM -- "-$build" 2>/dev/null || :; wait "$build" || :; exit 130' HUP INT TERM
wait "$build"
trap 'exit 130' HUP INT TERM
printf '%s\n' "$revision" > "$stage/ready/REVISION"
mv -T -- "$stage/ready" "$dest"
printf 'Installed %s\n' "$dest"
