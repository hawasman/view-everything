---
status: accepted
---

# Rune for the GUI

Supersedes ADR-0004. The GUI moves from GPUI with gpui-kit to [Rune](https://github.com/anomalyco/rune). The new window is built beside `ve-app` in `crates/ve-ui` (binary `view-everything-rune`) and replaces it at Cutover (#105). Cutover is done (0.3.0-rc.3): `crates/ve-ui` builds `view-everything`, and `ve-app` and the spikes are deleted. ve-core, ve-scan, ve-engine and ve-ui-model are unaffected.

## Why

- **Agents can see and drive the window.** Rune renders any view headless to a PNG and dumps its element tree (layout, drawn rects, styles, accessibility tree) from one command (`--snap`, `--tree`). On GPUI both needed patched `gpui-pre`/`gpui-pre-wgpu` or accessibility roles and labels across the whole app.
- **One toolkit for the desktop plumbing.** Rune has its own tray, login item and global shortcuts (the GlobalShortcuts portal on Wayland, a key grab on X11), where ve-app carries `ashpd`, `global-hotkey` and its own tray code.
- **GPUI's churn.** gpui-kit pins pre-1.0 `gpui-pre` snapshots exactly (ADR-0004), so every upgrade moved in lockstep with gpui-kit releases.
- **UI plugins** follow the toolkit: `rune-luau` on Rune. Data plugins (PRD §5.7, WASM in the engine) do not depend on it.

The owner set the rule before the spikes ran ([#86](https://github.com/hawasman/view-everything/issues/86#issuecomment-7618287162)): Rune, unless a spike misses its limit. Idle RSS is recorded and does not gate. There is no automatic fallback to gpui-kit.

## Spike results

Every limit is met, measured on release builds in the UI sandbox. The spike crates are throwaway; Cutover deletes them.

| Spike | Limit | Result |
|---|---|---|
| [#81](https://github.com/hawasman/view-everything/issues/81#issuecomment-7619311612) Rune window | live counts in the sandbox; a headless PNG and element tree from one command | met: counts follow the Sync (255,037 → 2,430,718 Entries); `spike-rune --snap out.png --tree tree.json` |
| [#82](https://github.com/hawasman/view-everything/issues/82#issuecomment-7622018583), [#137](https://github.com/hawasman/view-everything/issues/137#issuecomment-7623979816) Treemap at 5M Entries | hover ≤ 16 ms, zoom ≤ 150 ms, resize recorded | #82 missed zoom (p95 265 ms) because of `ve-ui-model`'s colouring, not Rune; after #137, zoom p95 19.5 ms input-to-frame, hover frame p95 6.7 ms. Hover is judged by frame time: its input-to-frame (p95 22.1 ms) adds the wait for the next refresh, which frame pacing sets, not the app |
| [#83](https://github.com/hawasman/view-everything/issues/83#issuecomment-7623046354), [#138](https://github.com/hawasman/view-everything/issues/138#issuecomment-7623988295) 10M-row list | scroll, sort and select with no frame over 8 ms | #83 had Page Down frames over 8 ms; after #138's per-frame cell budget, worst frame 7.15 ms over three runs, none over 8 ms |
| [#84](https://github.com/hawasman/view-everything/issues/84#issuecomment-7621637174) tray and start at login | close to tray, reopen, start hidden at login on KDE | met on X11 and native Wayland |
| [#85](https://github.com/hawasman/view-everything/issues/85#issuecomment-7622355486) Launcher and global hotkey | opens over other windows from the hotkey (portal on Wayland, and X11); Esc closes it | met on all three paths |

Idle RSS with an empty Index, recorded and not gating ([#86](https://github.com/hawasman/view-everything/issues/86#issuecomment-7624586042), method in `docs/measuring-memory.md`): medians of three runs, gpui-kit (ve-app) 31.7 MiB anonymous and 119.8 MiB `VmRSS`; Rune (spike-rune) 38.7 MiB and 99.2 MiB. The windows differ: ve-app draws its whole Shell, spike-rune one card.

## The pin and the patches

- **Rev:** every `rune` dependency and every `[patch.crates-io]` entry use `https://github.com/anomalyco/rune` at `f178aaec3722c77d6d75fb6ad02a2e789c9ab7ff`.
- **`[patch.crates-io]`** in the root `Cargo.toml` copies that rev's own entries, because Cargo does not inherit a git dependency's patches: `wgpu-hal`, `naga`, `winit`, `sctk-adwaita`, `parley_engine`. `cargo check` must print no `Patch ... was not used` warning.
- **Fork patches:** none. No spike needed a change inside Rune; the workarounds below live in our code.

## Consequences

- **The patch is workspace-wide** ([#135 decision](https://github.com/hawasman/view-everything/issues/135#issuecomment-7620857992)). Until Cutover, ve-app's gpui-kit stack also resolves `wgpu-hal` and `naga` through Rune's forks. Accepted: a separate workspace for the Rune crates would only move the problem to `ve-ui` and double the builds. ve-app's code stays unchanged; `main` is not affected until the `rune` epic lands.
- **The fork rule.** When Rune is in the way: (1) work around it in our code if that is local and under about a day, with a comment naming the Rune limitation; (2) otherwise patch the fork [`HassanHamid201/rune`](https://github.com/HassanHamid201/rune) on a branch from the pinned rev, point every Rune entry at the fork's one rev, and file the patch upstream; (3) never move the rev for upstream fixes in the middle of a Run. Rebasing the fork is a ticket of its own, between Runs. The rev and the `[patch.crates-io]` entries change together.
- **Platforms:** Linux is proven in the sandbox. Windows and macOS are compiled and headless-snapshot-tested in CI.
- Release builds are larger and slower: spike-rune with the engine is 66 MB (57 MB stripped) and its release build took about 9 minutes on 8 jobs.

## What Track C must copy

From the spike verdicts; each ticket names the one it builds on.

- **Treemap (#91, from #82 and #137):**
  - Draw every tile in one `canvas_with_live(&rev, ..)` as `Shape::rect`s; bump the `LiveRev` only when the tiles change.
  - The hover outline is a separate absolutely placed element, so hovering never rebuilds the shapes.
  - `on_pointer_move_local` gives canvas-local points for `HitGrid::hit`; call `tx.live_only()` when the hit is unchanged.
  - `on_layout_tx` reports the canvas size; `on_press` and `on_secondary_press` zoom.
  - Rebuild `VE_FRAME_TRACE` on `App::on_frame_encoded` (`update_ms`, `encode_ms`).
  - Layout at the Index level comes off the UI thread through the `Layouter`, above all for resize.
- **Tables (#88, #90, from #83 and #138):**
  - Key `virtual_rows` by position with a fixed `virtual_rows_version`; rows find their Entry through `order[i]`.
  - Wrap each row in a `memo` on (id, selected, cursor), and its text in a `memo` of its own on the Entry id. Memo ids end in a separator (`m{pos}.`).
  - `virtual_overscan(0.0, 0.0)`; more overscan makes Page Down slower.
  - Cap the text cells shaped per frame (about 32): rows past the budget build a placeholder of the row's height, are evicted with `Tx::invalidate_memos_by_prefix` in the next `poll`, and the `Waker` asks for another frame. In a headless `Runtime`, set `rt.poll`.
  - Sort off the UI thread, at nice 19 on a quarter of the cores; hand the result over through `poll` and the `Waker`, and drop the old order on another thread.
  - Store selection as a bitset over Entry ids.
  - Rune limitation: `Tx::scroll_to` glides in `f32`, which is wrong past 2^24 px; use `scroll_to_y_f64` or `scroll_into_view` by row key.
- **Tray and login (#87, from #84):**
  - `App::new(spec).keep_running()` (plus `.windowless()` for `--hidden`); build `rune::Tray` before `app.run()` and keep it alive; its callback drives the `AppHandle`.
  - `TrayEvent::Activate { token: Some(t) } => handle.activate(t)`, so the window takes focus on Wayland.
  - `login_item::set_enabled_with(..., .arg("--hidden"))`, off the UI thread. Split our flags from Rune's with `App::args(...)`.
  - Skip the tray and login item when `rune::is_headless()`.
- **Launcher (#102, #104, from #85):**
  - Call `rune::set_app_id(ve_ui_model::APP_ID)`, or the portal declines the shortcut.
  - Register the shortcut off the UI thread after the windows run, with `register_shortcut_named("launcher", ..)`; a startup registration waits for the portal's consent dialog before any window shows.
  - Create the Launcher hidden at launch (`visible(false)` plus `keep_running`), not `windowless`.
  - X11 focus: Rune's key grab passes no event time, so read the X server time and call `AppHandle::activate("…_TIME<t>")` (workaround, about 30 lines).
  - Ignore a focus loss that comes before the first focus gain.
  - Re-binding at runtime reopens the portal session, so Shortcut capture re-asks for the whole set.
