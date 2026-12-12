# Agent instructions

## Testing the UI

Never drive the user's real desktop: no `xdotool`, `ydotool`, `wtype` or screenshots against the live session (`DISPLAY=:0`, the user's `WAYLAND_DISPLAY`). The user is working on that machine, and real input locks them out until you finish.

Use `scripts/ui-sandbox.sh` instead. It runs the app (`view-everything`, the window on Rune: `crates/ve-ui`, ADR-0018) on a hidden KWin desktop with its own input, display, D-Bus session, data folders and engine socket.

Work in this order, and go down the list only for what the step above cannot do:

1. **`ve ui`**, through the script's `ui` (it talks to the sandbox's socket, never to the user's running app): open pages, set the Query, select, move the Moment and Span, read `status`.
2. **Headless snapshots and element trees** (`--snap`, `--tree`): how a page looks and what it holds, light and dark, with no display at all.
3. **Coordinates** (`click`, `key`, `type`, `xdo`): only for what neither has a command for (buttons, menus, dialogs, typing into fields).

```bash
cargo build -p ve-ui -p ve-cli --release         # the script runs the binaries; it does not build
scripts/ui-sandbox.sh start NAME                 # NAME: unique per agent, e.g. your task name
scripts/ui-sandbox.sh ui    NAME open browse     # overview browse cleaner duplicates performance network apps work settings
scripts/ui-sandbox.sh ui    NAME query 'ext:pdf size:>1mb'
scripts/ui-sandbox.sh ui    NAME select entry /path/in/the/index
scripts/ui-sandbox.sh ui    NAME moment live
scripts/ui-sandbox.sh ui    NAME status          # page, Query, selection, Moment, open dialogs, errors as JSON
scripts/ui-sandbox.sh ui    NAME commands        # every command with its arguments

target/release/view-everything --snap /tmp/NAME/browse.png --tree /tmp/NAME/browse.json --scene browse --theme dark --size 1440x900 --scale 1
target/release/view-everything --list-scenes     # one scene per page, with fixed numbers
crates/ve-ui/snap-all.sh /tmp/NAME/snaps         # every page, light and dark (CI runs this on Linux, Windows and macOS)

scripts/ui-sandbox.sh shot  NAME /tmp/NAME/1.png
scripts/ui-sandbox.sh click NAME X Y             # X,Y are pixels of the screenshot
scripts/ui-sandbox.sh key   NAME ctrl+f
scripts/ui-sandbox.sh type  NAME "query"
scripts/ui-sandbox.sh xdo   NAME <xdotool args>  # anything else xdotool does
scripts/ui-sandbox.sh stop  NAME                 # always stop when done
```

- Pick a NAME no other agent is likely to use; `scripts/ui-sandbox.sh list` shows running sandboxes. Never stop one you did not start.
- Check a `ui` command with `ui NAME status` where the status says enough (page, Query, what the Inspector shows, open dialogs, errors); take a screenshot to judge how the window looks. `ui` commands never change data: there is no Clean, Trash, Forget or Sync among them (`fixture-traffic` writes fake Traffic, and only an app the sandbox started, which sets `VE_FIXTURES`, answers it).
- Headless runs (`--snap`, `--tree`) start no Engine, socket or tray: each page has a scene with fixed numbers. The sandbox runs the real Engine. The Launcher's scenes are under `--window launcher --list-scenes`.
- Before clicking, find the element in the `--tree` of the same page at `--size 1440x900 --scale 1`: its `bounds` (x, y, width, height) are window coordinates, so add the window's position on the sandbox desktop (from a screenshot) to get click coordinates.
- Screenshots cover the whole sandbox desktop at 1:1, so screenshot pixels are click coordinates. `start NAME 1920x1200` changes the size; the window opens at 1440x900.
- Each sandbox starts with an empty Index and syncs it on launch. Wait for the sync, or re-screenshot, before judging numbers.
- After each click or key, take a screenshot and check the result before the next step. If a click changed nothing, re-check the coordinates before retrying.
- Rebuild, then `stop` and `start` again, to test a code change; a running sandbox keeps the old binary.
- Logs: `$XDG_RUNTIME_DIR/ve-ui-sandbox/NAME/app.log` (app) and `kwin.log`.
- The sandbox runs one app per socket: a second launch only asks the running one to show its window.
- Network's marks come from the per-minute rollups on disk, which a fresh sandbox has none of. `scripts/ui-sandbox.sh ui NAME fixture-traffic $XDG_RUNTIME_DIR/ve-ui-sandbox/NAME/xdg/data/view-everything/timeline` has the running app write a day of fixture Traffic into its Timeline and fold its marks again (a spike three hours ago by `/usr/bin/steam`, a new Program `/usr/bin/rsync`, a new Destination of firefox); with no app on the socket it writes the files into the folder instead. Run it through the script after `start` (never bare `ve ui`, which asks your real app), then `ui NAME open network` and `ui NAME span <FROM> <TO>` (or `span clear`).
- `VE_BIN` may point at a wrapper script, which is how to put a tool around the app. Frame times and GPU/CPU load: `scripts/ui-sandbox.sh perf NAME` starts a sandbox under MangoHud (overlay top-right, frame-time CSV logs in `$XDG_RUNTIME_DIR/ve-ui-sandbox/NAME/mangohud/`). Heap: a wrapper that sets `LD_PRELOAD=/usr/lib/libjemalloc.so.2 MALLOC_CONF=prof:true,prof_active:true,lg_prof_sample:18,lg_prof_interval:29,prof_prefix:/tmp/jeprof/ve`, then `jeprof --text target/release/view-everything /tmp/jeprof/ve.*.heap`.
- The Launcher shortcut needs the desktop's approval, as a user gives it: a brand-new sandbox shows KDE's "Global Shortcuts Requested" dialog over the window a few seconds after `start` (screenshot to see it). Click its OK (bottom right of the dialog) to approve `Ctrl+Alt+Space`; Cancel declines it. Until it is approved, Settings → Launcher says "Waiting for your desktop to approve Ctrl+Alt+Space" and the Launcher's hint line says the same; once approved, Settings says "Ctrl+Alt+Space opens the Launcher from any app" and `key NAME ctrl+alt+space` opens the Launcher over another app. After a Cancel, Settings says it was declined and offers Ask again, which gives the keys to the Launcher in KDE's shortcut daemon (no second dialog). With `VE_SANDBOX_VOLUME` the app runs in a nested user namespace as your own uid, so it reaches the sandbox's D-Bus (portal, tray); before #164 it could not, and the dialog never came. A walk that skips the dialog tests a shortcut that does nothing (#164).
- Slow frames: `VE_FRAME_TRACE=8` (threshold in ms) prints `frame-trace: Shell/<page> took N ms` to `app.log` for every frame whose work on the UI thread (update plus encode) took longer; a wrapper script as `VE_BIN` sets it.
- Frame times on a large Index: run the sandbox with `VE_SANDBOX_MEMORY_HIGH=4G` (and `VE_SANDBOX_MEMORY_MAX` above it). The default cap (1536M) protects the desktop while several sandboxes run, but a Sync of a full home folder (5.6M Entries: about 1 GB resident plus the page cache its reads charge to the scope) passes it, and from then on every allocation, the UI thread's too, stalls in reclaim: frames of 80 to 140 ms that are wait, not work (#146). Check `memory.events` (`high`) in the scope's cgroup when frames are slow and CPU is low.

## Domain language

`CONTEXT.md` defines the project's terms (Index, Entry, Location, Module, ...). Use them in code, UI text and messages; architectural decisions are in `docs/adr/`.

## Agent skills

### Issue tracker

Issues live in GitHub Issues for `hawasman/view-everything`, via the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

The five default triage labels, unchanged. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: the glossary is `CONTEXT.md` at the root, decisions in `docs/adr/`. See `docs/agents/domain.md`.
