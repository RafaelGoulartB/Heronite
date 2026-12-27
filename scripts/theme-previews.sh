#!/usr/bin/env bash
# Captures a desktop theme's previews from the real app. Heronite opens on a
# hidden Hyprland workspace (it never takes the focus) with a throwaway copy
# of your library, draws the theme folder (--theme-dev) with the selection on
# one of your games at 1920x1200, and the capture is scaled to the 960x600
# WebP a list requires: preview.webp, and preview-light.webp when the theme
# has a light scheme.
#
# The copy shows a neutral page: the default appearance, no timeline or
# achievements (no session times or unlock dates), only Steam and Epic games
# (no emulated games' box art), and the theme's own [start] view and list. Your
# data and settings are not touched; the copy leaves out the stores' and
# accounts' sign-ins, sync and the keyboard shortcuts.
#
#   usage: scripts/theme-previews.sh <theme folder> <game key> [binary]
#     game key   the game shown, as the library names it (sideload_steam_1627720,
#                legendary_<id>...): an installed game you played lately
#     binary     default target/quick/heronite-rs (cargo build --profile quick -p heronite)
#
# Needs Hyprland, grim, rsync and python3 (3.11+) with Pillow. Workspace 17
# gets a `render_unfocused` rule so the hidden window keeps drawing; it lasts
# until Hyprland reloads its configuration.
set -euo pipefail
[ $# -ge 2 ] || { sed -n '14,18p' "$0" >&2; exit 2; }
ROOT=$(cd "$(dirname "$0")/.." && pwd)
THEME=$(cd "$1" && pwd); KEY=$2
BIN=${3:-$ROOT/target/quick/heronite-rs}
[ -x "$BIN" ] || { echo "$BIN not found: cargo build --profile quick -p heronite" >&2; exit 1; }
[ -f "$THEME/theme.toml" ] || { echo "$THEME has no theme.toml" >&2; exit 1; }

DATA_SRC=${XDG_DATA_HOME:-$HOME/.local/share}/heronite
CONFIG_SRC=${XDG_CONFIG_HOME:-$HOME/.config}/heronite
WORK=$(mktemp -d /tmp/heronite-previews-XXXX)
DATA=$WORK/data
CONFIG=$WORK/data.heronite/config
APP_PID=""
cleanup() {
  if [ -n "$APP_PID" ] && kill -0 "$APP_PID" 2>/dev/null; then kill "$APP_PID" 2>/dev/null || true; sleep 1; fi
  rm -rf "$WORK"
}
trap cleanup EXIT

# What the theme says: its schemes and the view and list it opens with.
read -r HAS_LIGHT ROWS VIEW < <(python3 -I - "$THEME/theme.toml" <<'PY'
import sys, tomllib
m = tomllib.load(open(sys.argv[1], "rb"))
start = m.get("start", {})
print(int("light" in m.get("schemes", [])), int(start.get("list") == "rows"), "grid" if start.get("view") == "grid" else "focus")
PY
)

# A copy of the library without sign-ins, accounts, sync, tools and logs.
rsync -a --exclude tools --exclude logs --exclude extensions --exclude sandbox --exclude save-restore-undo \
  --exclude legendaryConfig --exclude gogdlConfig --exclude nile_store --exclude nile_config \
  --exclude gog_store --exclude zoom_store --exclude local_library/achievement-accounts.json \
  --exclude local_library/sync-ledger.json --exclude local_library/sync-before "$DATA_SRC/" "$DATA/"
# A key the library does not have would show another game, unnoticed.
grep -rqsF "\"${KEY#*_}\"" "$DATA/local_library" "$DATA/store" "$DATA/store_cache" ||
  echo "warning: no game $KEY in your library; another one will show" >&2
mkdir -p "$CONFIG"
[ -f "$CONFIG_SRC/onboarding.json" ] && cp "$CONFIG_SRC/onboarding.json" "$CONFIG/"
printf '{"enabled": false, "keyboardShortcut": false}\n' > "$CONFIG/overlay.json"
printf '{"keyboardShortcut": ""}\n' > "$CONFIG/quick-launch.json"
printf '{"enabled": false, "keyboardShortcut": ""}\n' > "$CONFIG/replay.json"

settings() { # <scheme>: the default look in that scheme, on the theme's first view
  python3 -I - "$CONFIG" "$1" "$ROWS" "$KEY" "$VIEW" <<'PY'
import json, os, sys
c, scheme, rows, key = sys.argv[1], sys.argv[2], sys.argv[3] == "1", sys.argv[4]
appearance = {"theme": scheme, "autoView": False, "hiddenSections": ["timeline", "achievements"]}
facets = {k: [] for k in ("store", "series", "developer", "publisher", "genre", "theme", "feature", "gameMode", "tag", "platform")}
facets["store"] = ["Steam", "Epic Games"]
# Installed games, the last played first, so an installed game you played
# lately opens near the top, selected (as the one remembered) and playable.
ui = {"gridView": sys.argv[5] == "grid", "focusList": rows, "facetFilters": facets, "focusedGame": key,
      "installFilter": "installed", "groupBy": "none", "sort": "lastPlayed", "sortDescending": False}
json.dump(appearance, open(os.path.join(c, "appearance.json"), "w"), indent=1)
json.dump(ui, open(os.path.join(c, "ui-state.json"), "w"), indent=1)
PY
}

hyprctl eval 'hl.window_rule({ match = { workspace = "17" }, render_unfocused = true })' >/dev/null

# The app is started through a small script, so no path is quoted inside
# Hyprland's command and its process id is known.
cat > "$WORK/run.sh" <<EOF
#!/usr/bin/env bash
echo \$\$ > "$WORK/pid"
export HERONITE_DATA_DIR="$DATA" HERONITE_NO_SINGLE_INSTANCE=1 HERONITE_NO_TRAY=1 HERONITE_NO_GAMEPAD=1 \\
  HERONITE_NO_UPDATE_CHECK=1 HERONITE_NO_ONBOARDING=1 HERONITE_DISABLE_IDLE_JOBS=1 HERONITE_WINE_OFFLINE=1 \\
  HERONITE_DEBUG_FAKE_LAUNCH=1 HERONITE_LEGENDARY_BIN=/bin/false HERONITE_GOGDL_BIN=/bin/false \\
  HERONITE_NILE_BIN=/bin/false HERONITE_DEBUG_DESKTOP="$VIEW"
exec "$BIN" --theme-dev "$THEME" > "$WORK/app.log" 2>&1
EOF
chmod +x "$WORK/run.sh"

capture() { # <scheme> <out.webp>
  settings "$1"
  rm -f "$WORK/pid"
  hyprctl eval "hl.exec_cmd(\"$WORK/run.sh\", { workspace = \"17 silent\" })" >/dev/null
  for _ in $(seq 1 100); do [ -s "$WORK/pid" ] && break; sleep 0.1; done
  APP_PID=$(cat "$WORK/pid" 2>/dev/null || true)
  [ -n "$APP_PID" ] || { echo "the app did not start" >&2; exit 1; }
  local addr="" id=""
  for _ in $(seq 1 150); do
    read -r addr id < <(hyprctl clients -j | python3 -I -c "
import json, sys
for c in json.load(sys.stdin):
    if c['pid'] == $APP_PID: print(c['address'], c['stableId'])") || true
    [ -n "$id" ] && break
    sleep 0.1
  done
  [ -n "$id" ] || { echo "the window did not appear" >&2; cat "$WORK/app.log" >&2; exit 1; }
  hyprctl dispatch "hl.dsp.window.float({ action = \"on\", window = \"address:$addr\" })" >/dev/null
  hyprctl dispatch "hl.dsp.window.resize({ x = 1920, y = 1200, window = \"address:$addr\" })" >/dev/null
  sleep 10
  grim -T "$id" "$WORK/shot.png"
  kill "$APP_PID"
  for _ in $(seq 1 50); do kill -0 "$APP_PID" 2>/dev/null || break; sleep 0.2; done
  kill -9 "$APP_PID" 2>/dev/null || true
  APP_PID=""
  python3 -I - "$WORK/shot.png" "$2" <<'PY'
import os, sys
from PIL import Image
im = Image.open(sys.argv[1]).convert("RGB").resize((960, 600), Image.LANCZOS)
for q in (90, 85, 80, 75):
    im.save(sys.argv[2], "WEBP", quality=q, method=6)
    if os.path.getsize(sys.argv[2]) <= 500 * 1024:
        break
print(f"wrote {sys.argv[2]} ({os.path.getsize(sys.argv[2]) // 1024} KB)")
PY
}

capture dark "$THEME/preview.webp"
if [ "$HAS_LIGHT" = 1 ]; then
  capture light "$THEME/preview-light.webp"
fi
