#!/usr/bin/env bash
# Draws every page headless, light and dark, at 1440x900: a PNG and an element tree each.
#
#   crates/ve-ui/snap-all.sh [OUT_DIR] [BINARY]
#
# OUT_DIR defaults to target/snaps; BINARY to target/release/view-everything-rune, else the
# debug one. CI runs it on Linux, Windows and macOS. One scene per page (`--list-scenes`), plus
# `syncing`, and the Launcher window's scenes (`--window launcher --list-scenes`).
#
# Each command gets SNAP_TIMEOUT seconds (default 120): one that takes longer is killed and the
# run fails naming its window, scene and theme, instead of hanging the job.
set -euo pipefail

out=${1:-target/snaps}
bin=${2:-target/release/view-everything-rune}
[[ -x $bin || -n ${2:-} ]] || bin=target/debug/view-everything-rune
limit=${SNAP_TIMEOUT:-120}
mkdir -p "$out"

# Runs "$@" with a deadline. macOS ships no `timeout`, so a watchdog kills it instead.
deadline() {
    local what=$1
    shift
    local flag
    flag=$(mktemp)
    rm -f "$flag"
    "$@" &
    local pid=$!
    # Its own output goes nowhere, or a `$(...)` around this would wait for its sleep.
    (
        sleep "$limit" &
        sleeper=$!
        trap 'kill "$sleeper"; exit' TERM
        wait "$sleeper"
        touch "$flag"
        kill -TERM "$pid" && sleep 5 && kill -KILL "$pid"
    ) >/dev/null 2>&1 &
    local watchdog=$!
    local status=0
    wait "$pid" || status=$?
    kill "$watchdog" 2>/dev/null || true
    wait "$watchdog" 2>/dev/null || true
    if [[ -e $flag ]]; then
        rm -f "$flag"
        echo "::error::snap-all: $what did not finish within ${limit}s" >&2
        exit 1
    fi
    if ((status != 0)); then
        echo "::error::snap-all: $what failed (exit $status)" >&2
        exit "$status"
    fi
}

snap() {
    local window=$1 scene=$2 theme=$3 name=$4
    local args=()
    [[ $window == main ]] || args=(--window "$window")
    local started=$SECONDS
    deadline "window $window, scene $scene, $theme" \
        "$bin" ${args[@]+"${args[@]}"} --scene "$scene" --theme "$theme" --size 1440x900 --scale 1 --settle \
        --snap "$out/$name-$theme.png" --tree "$out/$name-$theme.json"
    test -s "$out/$name-$theme.png" && test -s "$out/$name-$theme.json"
    echo "snap-all: $window/$scene $theme in $((SECONDS - started))s"
}

scenes=$(deadline "--list-scenes" "$bin" --list-scenes | tr -d '\r')
for scene in $scenes; do
    for theme in light dark; do
        snap main "$scene" "$theme" "$scene"
    done
done
for scene in $(deadline "--window launcher --list-scenes" "$bin" --window launcher --list-scenes | tr -d '\r'); do
    for theme in light dark; do
        snap launcher "$scene" "$theme" "$scene"
    done
done
ls "$out"
