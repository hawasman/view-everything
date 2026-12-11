#!/usr/bin/env bash
# Frame times of the real window (#83): runs spike-list in a UI sandbox with Rune's frame log,
# drives it (wheel, Page Down and Down held, jumps, selection, both sorts while scrolling) and
# prints a frame-time table per step. Needs a build with the `profile` feature:
#
#   cargo build -p spike-list --release --features profile
#   crates/spike-list/live.sh [NAME] [BINARY]
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
NAME=${1:-spike-list-live}
BIN=$(realpath "${2:-$ROOT/target/release/spike-list}")
OUT=${TMPDIR:-/tmp}/$NAME
S=$ROOT/scripts/ui-sandbox.sh
mkdir -p "$OUT"
LOG=$OUT/frames.jsonl
MARKS=$OUT/marks
rm -f "$LOG" "$MARKS"
cat >"$OUT/run.sh" <<EOF
#!/bin/sh
export RUNE_FRAME_LOG=$LOG
exec $BIN "\$@"
EOF
chmod +x "$OUT/run.sh"

"$S" stop "$NAME" >/dev/null 2>&1 || true
# 10M rows hold about 1 GB; the sandbox's default cap is 2 GB.
VE_BIN=$OUT/run.sh VE_SANDBOX_MEMORY_HIGH=6G VE_SANDBOX_MEMORY_MAX=8G "$S" start "$NAME" 1600x1000 >/dev/null
trap '"$S" stop "$NAME" >/dev/null 2>&1' EXIT
until [[ -s $LOG ]]; do sleep 0.5; done
sleep 2

mark() { echo "$1 $(wc -l <"$LOG")" >>"$MARKS"; }
x() { "$S" xdo "$NAME" "$@"; }
mark start
# Window at 1440x900 inside a 1600x1000 desktop: the list's middle, then the column headers.
x mousemove 800 500; sleep 0.3
x click --repeat 600 --delay 8 5; sleep 1; mark "wheel down, 600 notches 8 ms apart"
x click --repeat 600 --delay 8 4; sleep 1; mark "wheel up, 600 notches 8 ms apart"
"$S" click "$NAME" 300 200; sleep 0.5; mark "click a row"
x key --repeat 150 --delay 40 Next; sleep 1; mark "Page Down held (25/s)"
x key --repeat 150 --delay 40 Down; sleep 1; mark "Down held (25/s)"
x key End; sleep 0.5; x key Home; sleep 0.5; mark "End, Home"
x key shift+End; sleep 0.5; mark "Shift+End (select 10M)"
x key ctrl+a; sleep 0.5; mark "Ctrl+A"
x key Escape; sleep 0.5; mark "Esc"
x key Home; sleep 0.3; "$S" click "$NAME" 1490 113; x mousemove 800 500
x click --repeat 400 --delay 10 5; sleep 1; mark "sort by Size, wheel meanwhile"
x key Home; sleep 0.3; "$S" click "$NAME" 110 113; x mousemove 800 500
x click --repeat 600 --delay 10 5; sleep 1; mark "sort by Name, wheel meanwhile"
"$S" shot "$NAME" "$OUT/end.png" >/dev/null

python3 - "$LOG" "$MARKS" <<'EOF'
import json, sys
frames = [json.loads(l) for l in open(sys.argv[1])]
marks = [l.rstrip("\n").rsplit(" ", 1) for l in open(sys.argv[2])]
ms = lambda f, k: (f.get(k) or 0) / 1e6
# A frame's work on the UI thread: input and wakes handled, build, upload, encode, submit.
# Waiting for a drawable (vsync) and for present is left out.
def work(f):
    return sum(ms(f, k) for k in ("input", "wake", "prebuild", "build", "upload", "encode", "submit"))
print("| step | frames | p50 | p95 | p99 | max | over 8 ms |")
print("|---|---:|---:|---:|---:|---:|---:|")
prev = int(marks[0][1])
for name, n in marks[1:]:
    seg = sorted(work(f) for f in frames[prev:int(n)])
    prev = int(n)
    if not seg:
        continue
    q = lambda p: seg[round((len(seg) - 1) * p)]
    print(f"| {name} | {len(seg)} | {q(.5):.2f} | {q(.95):.2f} | {q(.99):.2f} | {seg[-1]:.2f} | {sum(w > 8 for w in seg)} |")
EOF
echo "screenshot: $OUT/end.png"
