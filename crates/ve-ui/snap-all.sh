#!/usr/bin/env bash
# Draws every page headless, light and dark, at 1440x900: a PNG and an element tree each.
#
#   crates/ve-ui/snap-all.sh [OUT_DIR] [BINARY]
#
# OUT_DIR defaults to target/snaps; BINARY to target/release/view-everything-rune, else the
# debug one. CI runs it on
# Linux, Windows and macOS. One scene per page (`--list-scenes`), plus `syncing`.
set -euo pipefail

out=${1:-target/snaps}
bin=${2:-target/release/view-everything-rune}
[[ -x $bin || -n ${2:-} ]] || bin=target/debug/view-everything-rune
mkdir -p "$out"
for scene in $("$bin" --list-scenes | tr -d '\r'); do
    for theme in light dark; do
        "$bin" --scene "$scene" --theme "$theme" --size 1440x900 --scale 1 --settle \
            --snap "$out/$scene-$theme.png" --tree "$out/$scene-$theme.json"
        test -s "$out/$scene-$theme.png" && test -s "$out/$scene-$theme.json"
    done
done
ls "$out"
