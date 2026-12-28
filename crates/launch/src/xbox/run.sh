#!/bin/sh
# Xodus accepts one Wine executable, no flags. On the second invocation it
# supplies the game's entry point as a single argument, already selected.
set -eu
if [ "$#" -eq 1 ]; then
    export PATH="$HERONITE_GAME_PATH"
    if [ "$HERONITE_GAME_RUNTIME" = proton ]; then
        # Select Proton's non-Steam entry point. Let it configure its own
        # prefix, graphics libraries and overrides, including on upgrades.
        export UMU_ID=umu-0 UMU_USE_STEAM=0
        exec python3 -I - "$HERONITE_GAME_WINE" run "$1" <<'PY'
import os, runpy, subprocess, sys

# Xodus hands Wine open files. Python normally closes them even when
# marked inheritable. Keep them for the final Wine call only.
sys.argv = sys.argv[1:]
sys.path.insert(0, os.path.dirname(sys.argv[0]))
entry = sys.argv[2]
call = subprocess.call
def launch(args, *rest, **options):
    # Steam Runtime may put its launcher in front of Wine.
    if any(a.endswith("/wine") and b == entry for a, b in zip(args, args[1:])):
        options["close_fds"] = False
    return call(args, *rest, **options)
subprocess.call = launch
runpy.run_path(sys.argv[0], run_name="__main__")
PY
    fi
    exec "$HERONITE_GAME_WINE" "$1"
fi

# Give this launch its own socket. Never remove or reuse another session's
# socket, including one left behind by a crash. Keep desktop IPC available.
[ "$#" -ge 6 ] && [ -d "${XDG_RUNTIME_DIR:?}" ] || exit 1
session=$(mktemp -d "$XDG_RUNTIME_DIR/heronite-xbox.XXXXXXXX")
child= service=
cleanup() {
    if [ -n "$child" ]; then
        kill "$child" 2>/dev/null || :
        wait "$child" 2>/dev/null || :
    fi
    if [ -n "$service" ]; then
        kill "$service" 2>/dev/null || :
        wait "$service" 2>/dev/null || :
    fi
    rm -f -- "$session/xodus.sock" "$session"/wayland-* "$session"/gamescope-* "$session"/pipewire-* "$session/bus"
    rmdir -- "$session" 2>/dev/null || :
}
trap cleanup EXIT
trap 'exit 143' HUP INT TERM
if [ -z "${PULSE_SERVER:-}" ] && [ -S "$XDG_RUNTIME_DIR/pulse/native" ]; then
    export PULSE_SERVER="unix:$XDG_RUNTIME_DIR/pulse/native"
fi
for item in "$XDG_RUNTIME_DIR"/wayland-* "$XDG_RUNTIME_DIR"/gamescope-* "$XDG_RUNTIME_DIR"/pipewire-* "$XDG_RUNTIME_DIR/bus"; do
    if [ -S "$item" ] || [ -d "$item" ]; then ln -s -- "$item" "$session/"; fi
done
export XDG_RUNTIME_DIR="$session" XODUS_LOG=off
PATH=/dev/null "$1/xodus-service" &
service=$!
# Wait for the socket, not an arbitrary startup delay.
tries=0
until [ -S "$session/xodus.sock" ]; do
    kill -0 "$service" 2>/dev/null && [ "$tries" -lt 600 ] || exit 1
    tries=$((tries + 1))
    sleep 0.05
done
export HERONITE_GAME_PATH="$PATH" HERONITE_GAME_RUNTIME="$3" HERONITE_GAME_WINE="$4"
cli=$1/xodus-cli game=$2 market=$5 server=$6
shift 6
PATH=/dev/null "$cli" run "$game" "$0" --market "$market" "$@" &
child=$!
status=0
wait "$child" || status=$?
child=
# A launcher can exit before the game it started. Keep the service and
# desktop sockets alive until the selected prefix is idle.
if [ "$HERONITE_GAME_RUNTIME" = proton ]; then export WINEPREFIX="$STEAM_COMPAT_DATA_PATH/pfx"; fi
"$server" -w &
child=$!
wait "$child" || :
child=
exit "$status"
