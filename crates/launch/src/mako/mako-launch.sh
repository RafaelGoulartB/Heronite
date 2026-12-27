#!/usr/bin/env bash
# Written by Heronite (it is put back when changed).
#
# MAKO reads its variables (MAKO_ENV=1) once, when the game starts, but keeps
# rereading a settings file (MAKO_CONFIG). This starts a game with the same
# settings in a file, so the in-game overlay can change them while it runs.
#
#   mako-launch COMMAND [ARG ...]      start the game (Steam's launch options)
#   mako-launch --heronite-config FILE write FILE and stop (games Heronite starts)
here="$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)" || exit 127

# The variables as MAKO reads them, in its settings file. Fails, leaving the
# game to MAKO's variables, when a value has no plain form there.
write_config() {
    local file="$1" name value key dll="" fp16=true body=""
    for name in "${!MAKO_@}"; do
        value="${!name}"
        key="${name#MAKO_}"
        key="${key,,}"
        case "$name" in
            MAKO_FG_MODE | MAKO_FRAME_GENERATION_MODEL | MAKO_LSFG_MODEL | MAKO_SCALING_METHOD | MAKO_HDR_QUALITY | \
                MAKO_ADAPTIVE_FRACTIONAL_REAL_FRAME_PRIORITY | MAKO_GAMESCOPE_VRR_MODE | MAKO_PACING | MAKO_OVERLAY_STYLE | \
                MAKO_OVERLAY_BAR_POSITION | MAKO_OVERLAY_POSITION | MAKO_OVERLAY_SIZE | MAKO_FG_CAMERA_INPUT | \
                MAKO_FG_MOVEMENT_INPUT | MAKO_FG_MOTION_BOOST | MAKO_GPU | MAKO_DLL_PATH)
                [[ "$value" == *[[:cntrl:]\']* ]] && return 1
                if [[ "$name" == MAKO_DLL_PATH ]]; then
                    dll="$value"
                    continue
                fi
                [[ "$name" == MAKO_FG_MODE ]] && key=mako_fg_mode
                value="'$value'"
                ;;
            MAKO_MULTIPLIER | MAKO_TARGET_FPS | MAKO_ADAPTIVE_MAX_MULTIPLIER | MAKO_FLOW_SCALE | MAKO_BASE_FPS_CAP | \
                MAKO_PARTITIONED_REAL_FPS | MAKO_GPU_HEADROOM_PERCENT | MAKO_FRAME_GENERATION_REFRESH_THRESHOLD | \
                MAKO_SCALING_FACTOR | MAKO_SCALING_SHARPNESS | MAKO_OVERLAY_OPACITY | MAKO_DYNAMIC_CADENCE_PROBE_INTERVAL_SECONDS)
                [[ "$value" =~ ^(0|[1-9][0-9]*)(\.[0-9]+)?$ ]] || return 1
                ;;
            # Off only with 0.
            MAKO_FRAME_GENERATION_PROVISIONED | MAKO_FRAME_GENERATION_ENABLED | MAKO_SCALING_ENABLED | \
                MAKO_SWAPCHAIN_IMAGE_COUNT_COMPATIBILITY | MAKO_EXTRA_SWAPCHAIN_IMAGE | MAKO_MAILBOX_PRESENTATION_COMPATIBILITY | \
                MAKO_SCALING_SUPERSAMPLING | MAKO_SCALING_ANTI_ALIASING | MAKO_ADAPTIVE_AUTO_BASE_FPS_CAP | \
                MAKO_ADAPTIVE_TARGET_REFRESH_RATE | MAKO_ADAPTIVE_STABLE_CADENCE | MAKO_DYNAMIC_CADENCE_RECOVERY)
                [[ "$value" == 0 ]] && value=false || value=true
                ;;
            # On only with 1.
            MAKO_ADAPTIVE | MAKO_ULTRA_PERFORMANCE | MAKO_PERFORMANCE_MODE | MAKO_OVERLAY)
                [[ "$value" == 1 ]] && value=true || value=false
                ;;
            MAKO_NO_FP16)
                [[ "$value" == 1 ]] && fp16=false
                continue
                ;;
            *) continue ;;
        esac
        body+="$key = $value"$'\n'
    done
    mkdir -p -- "${file%/*}" || return 1
    {
        printf 'version = 2\n\n[global]\nallow_fp16 = %s\n' "$fp16"
        [[ -n "$dll" ]] && printf "dll = '%s'\n" "$dll"
        printf "\n[[profile]]\nname = 'Heronite'\n%s" "$body"
    } >"$file.new-$$" && mv -f -- "$file.new-$$" "$file" && return 0
    rm -f -- "$file.new-$$"
    return 1
}

if [[ "${1:-}" == --heronite-config ]]; then
    write_config "$2"
    exit
fi

if [[ -n "${MAKO_ENV+x}" ]]; then
    game="${SteamGameId:-${SteamAppId:-game}}"
    file="$here/live/steam-${game//[^A-Za-z0-9_-]/_}.toml"
    if write_config "$file" 2>/dev/null; then
        export MAKO_CONFIG="$file" MAKO_PROFILE=Heronite
        unset MAKO_ENV
    fi
fi
exec "$here/current/bin/mako-launch" "$@"
