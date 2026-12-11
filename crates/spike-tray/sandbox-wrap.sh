#!/bin/sh
# VE_BIN wrapper for scripts/ui-sandbox.sh: runs a KDE tray host (plasmashell) on the sandbox's
# own session bus and compositor, then the spike. When the spike quits, it "logs in again": it
# runs the Exec line of the spike's XDG autostart entry, if one was written, as Plasma's autostart
# would, on Wayland this time (the first run is on Xwayland, as app.sh sets it up).
#   VE_BIN=$PWD/crates/spike-tray/sandbox-wrap.sh scripts/ui-sandbox.sh start NAME
here=$(cd "$(dirname "$0")/../.." && pwd)
bin=$here/target/release/spike-tray
# The sandbox's own compositor, named in its folder (two up from its XDG_STATE_HOME).
wayland=${SPIKE_WAYLAND:-$(cat "$XDG_STATE_HOME/../../socket")}
WAYLAND_DISPLAY=$wayland QT_QPA_PLATFORM=wayland plasmashell --no-respawn >"$XDG_STATE_HOME/plasmashell.log" 2>&1 &
sleep 4
echo "wrap: first run (X11)" >&2
"$bin"
entry=$XDG_CONFIG_HOME/autostart/io.github.hawasman.view-everything-spike-tray.desktop
if [ -f "$entry" ]; then
    exec_line=$(sed -n 's/^Exec=//p' "$entry")
    echo "wrap: login: $exec_line (Wayland)" >&2
    export WAYLAND_DISPLAY=$wayland
    eval "$exec_line"
fi
echo "wrap: done" >&2
sleep 100000
