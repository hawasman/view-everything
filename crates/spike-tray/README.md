# spike-tray

Throwaway spike for #84: close to tray, reopen from the tray menu, start hidden at login, with a
[Rune](https://github.com/anomalyco/rune) window. Cutover (#105) deletes it.

- `App::keep_running`: closing the window keeps the app (and its tray icon) running.
- `rune::Tray` (StatusNotifierItem + `com.canonical.dbusmenu` on Linux): primary click sends
  `Activate { token }` and the spike calls `AppHandle::activate(token)` (focus allowed on
  Wayland); the menu holds "Open View Everything", "Start at login" (a check) and "Quit".
- `rune::login_item::set_enabled_with` writes `$XDG_CONFIG_HOME/autostart/<app-id>.desktop` with
  `Exec=<binary> --hidden`; `--hidden` starts with `App::windowless` (tray icon only).

Rune has no `App::tray`: the tray is a `Tray` value the app keeps alive, with its own thread on
Linux and Windows, so it answers while no window exists.

## Check in the UI sandbox

`sandbox-wrap.sh` (as `VE_BIN`) starts `plasmashell` on the sandbox's own bus and compositor as
the tray host, runs the spike (on Xwayland, as `app.sh` sets up), and when the spike quits runs
the autostart entry's `Exec=` line on Wayland, as a login would.

```sh
cargo build -p spike-tray --release
VE_BIN=$PWD/crates/spike-tray/sandbox-wrap.sh scripts/ui-sandbox.sh start w2-tray
# close button, tray icon click, right click -> menu; app.log prints every tray event
scripts/ui-sandbox.sh stop w2-tray
```

## Platforms (from Rune's code and docs, not run)

- **X11**: the tray is SNI over D-Bus, never the XEmbed system tray. KDE, waybar and most bars
  host SNI on X11 too; a bare XEmbed-only tray (e.g. stalonetray, old xfce4-panel) shows nothing
  unless a bridge such as `snixembed` runs. `Tray::host_shown` / `TrayEvent::HostChanged` say
  whether a host shows it. Without a host GNOME needs the AppIndicator extension. The window
  side (close to tray, reopen) was exercised on Xwayland in the sandbox.
- **Windows**: `Shell_NotifyIcon` on a hidden top-level window on its own thread; re-registers on
  `TaskbarCreated` after an Explorer restart. Login item: `HKCU\...\CurrentVersion\Run` value with
  the quoted exe and `--hidden`; `RequiresApproval` when disabled in Task Manager.
- **macOS** (for completeness): `Tray::new` must run on the main thread; the login item cannot take
  `--hidden` (arguments live in a bundled LaunchAgent plist), so hidden start needs that plist.
