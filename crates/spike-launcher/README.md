# spike-launcher

Throwaway spike for #85: the Launcher as a [Rune](https://github.com/anomalyco/rune) window, a
borderless always-on-top window that the global shortcut opens over other windows, taking focus;
Esc closes it. Cutover (#105) deletes it; `ve-app` does not depend on it.

Two windows: "View Everything (Launcher spike)", an ordinary window that says what came of
asking for the shortcut and counts the Launcher's opens, and the Launcher, hidden until the
shortcut is pressed. Esc or Enter closes it, and so does losing focus.

The shortcut is ve-ui-model's default (`Ctrl+Alt+Space`), read by `ve_ui_model::hotkey::Keys` as ve-app
reads it, or `VE_LAUNCHER_SHORTCUT`. Rune binds it (`AppHandle::register_shortcut_named`): the
GlobalShortcuts portal on Wayland, and for an X11 window in a Wayland session; a passive key grab
on an X11 session; `RegisterHotKey` on Windows; Carbon on macOS. Each open, focus change and close
is printed to stderr.

## Run

```sh
cargo build -p spike-launcher --release
VE_BIN=$PWD/target/release/spike-launcher VE_LAUNCHER_SHORTCUT=Ctrl+Alt+K \
    scripts/ui-sandbox.sh start w2-launcher-a 1440x900
scripts/ui-sandbox.sh click w2-launcher-a 831 709   # OK in the portal's consent dialog
scripts/ui-sandbox.sh key   w2-launcher-a ctrl+alt+k
scripts/ui-sandbox.sh type  w2-launcher-a report
scripts/ui-sandbox.sh key   w2-launcher-a Escape
scripts/ui-sandbox.sh stop  w2-launcher-a
```

KDE binds `Alt+Space` to KRunner, so the sandbox runs use `Ctrl+Alt+K`. `XDG_SESSION_TYPE=x11`
in the environment makes Rune grab the key on X11 instead of asking the portal.

## What Rune needed around it

- **Register off the UI thread.** A startup `App::global_shortcut_named` waits for the portal's
  consent dialog before any window shows. The spike registers from a thread once the windows run.
- **`rune::set_app_id(APP_ID)`.** The portal grants a shortcut only to an app whose desktop file
  it finds; without the id it declines.
- **X11 activation needs a timestamp.** Rune's X11 key grab passes no event time, and
  `AppHandle::open` asks for focus at `CurrentTime`, which KWin's focus-stealing prevention
  refuses while another X11 window has newer input. The spike reads the X server's time and calls
  `AppHandle::activate` with a `DESKTOP_STARTUP_ID`-style token carrying it.
- **Create the window hidden at launch, not `windowless`.** On X11 the activation of a window that
  the same open creates is ignored, so a windowless Launcher shows without focus the first time.
- **Ignore the focus loss before the first focus gain.** A freshly mapped X11 window reports a
  focus loss first; closing on it would close the Launcher at once.

## Verdict (#85): PASS

Measured with a release build in the UI sandbox (KWin 6, Wayland, with Xwayland), with KWrite
open and focused as the other window, two open/type/Esc rounds per path:

| Path | Shortcut bound | Opens over the other window | Takes focus (typing lands in it) | Esc closes it |
|---|---|---|---|---|
| Native Wayland window, GlobalShortcuts portal | yes, after the consent dialog | yes, both rounds | yes, both rounds | yes, both rounds |
| X11 window in the Wayland session, GlobalShortcuts portal (Rune's default there) | yes, after the consent dialog | yes, both rounds | yes, both rounds | yes, both rounds |
| X11 window, key grab (`XDG_SESSION_TYPE=x11`), X11 KWrite focused | yes, 50 ms, no dialog | yes | yes | yes |

Caveats for Track C:

- Under Xwayland, with the key grab, every second press is lost: the key release goes to the
  Launcher that took focus, so Rune's X11 autorepeat filter still holds the key down and drops
  the next press. On a plain X server (Xvfb) all 4 of 4 presses fired. A desktop session that
  is really X11 is not available here; Rune uses the portal in a Wayland session anyway.
- The X11 key grab fires only while an X11 window has the keyboard (Xwayland sees no keys
  otherwise), as ve-app's `launcher/hotkey.rs` notes. Use the portal in a Wayland session, as
  Rune does.
- On Wayland the window is on top because the compositor raises the window it activates; Rune
  has no keep-above for a Wayland toplevel, and the window's placement is the compositor's.
- `Alt+Space` (the Settings default) is KRunner's on KDE; the portal dialog flags the conflict.
