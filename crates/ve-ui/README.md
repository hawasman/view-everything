# ve-ui

The View Everything window on [Rune](https://github.com/anomalyco/rune) (ADR-0018), binary
`view-everything-rune`. It is built beside `ve-app` (which keeps shipping) and replaces it at
Cutover (#105). It reuses `ve-engine` and `ve-ui-model`; it holds no logic that needs no toolkit
(that goes to `ve-ui-model`).

## Run

```sh
cargo run -p ve-ui                                  # the window, with the real Index
cargo run -p ve-ui -- --snap out.png --tree out.json --scene browse --theme dark --size 1440x900 --scale 1
crates/ve-ui/snap-all.sh /tmp/snaps                 # every page, light and dark (CI runs this)
cargo run -p ve-ui -- --window launcher --scene launcher --snap launcher.png --size 640x440 --scale 1
cargo run -p ve-ui -- --launcher                    # opens the running app's Launcher (or starts the app and opens its own)
```

A headless run (`--snap`, `--tree`, `--list-scenes`) starts no Engine, socket or tray: the scene
(`src/scenes.rs`) fills the window's state with a fixed Engine reading. Rune's other flags are in
its `crates/rune/README.md`, "Agent tooling".

`VE_FRAME_TRACE=<ms>` prints `frame-trace: Shell/<page> took N ms` to stderr for every drawn
frame whose work on the UI thread takes at least that long (`src/trace.rs`).

In the UI sandbox (see `AGENTS.md`), `VE_BIN=rune` runs this binary and `ui NAME ...` drives it.

## How it is built

- `main.rs`: arguments (`--hidden`, `--launcher`; Rune takes the rest), the Engine, socket, tray
  and the Launcher's window and global shortcut for a real run, then `App::run`.
- `host.rs`: the single-instance engine socket (`ve ui`, a second launch's `show`, `launcher`),
  the Engine, and the sampler that reads the Engine off the UI thread and hands the window a
  `Reading`.
- `launcher.rs`, `launcher/`: the Launcher (#102), a second, borderless window with its own
  state: `launch.match` off the UI thread, each row's icon (`icons.rs`: a program's own from the
  icon theme, else a glyph), and the global shortcut (`shortcut.rs`, from spike #85). Its
  headless scenes are `launcher` and `launcher-empty` (`--window launcher`).
- `tray.rs`: the tray icon; its menu opens the window or the Launcher, or quits.
- `commands.rs`: the one command list (`ve_engine::ui`). The rail, the window's keys
  (`keys.rs`) and `ve ui` all change the window through `commands::run`; `ve ui status` reads
  `commands::status`. Nothing there changes data.
- `shell/`: title bar (the Query box; the window's own frame and controls), rail, Inspector,
  Timeline dock, status strip.
- `pages/`: one module per page, and the registry.
- `theme.rs`, `widgets.rs`: the tokens and the shared parts every page draws with.

## Adding a page

1. Write `src/pages/<name>.rs` exporting `pub const PAGE: PageDef` (copy a placeholder page): the
   `ve_engine::ui::Page` it is, its title, rail label and group, whether the Query filters it,
   when the rail shows it, and its `view`.
2. Replace the placeholder's `view` with the page's own. A page draws only its area, title row
   first (`widgets::page_title`); the shell draws everything around it.
3. Keep the page's state in its own struct, one field of `State` (`state.rs`), and its tests in
   its module. Read the Engine through `State::reading` or off the UI thread (the Index's read
   lock can wait for a Sync: never take it in `view`).
4. A page that `ve ui` can open needs its scene in `src/scenes.rs` (named as `Page::name`), so
   `snap-all.sh` and CI draw it.

### Shared registration lists (one-line inserts, in their existing order, are pre-approved)

- `mod <name>;` and the `PAGES` entry in `src/pages/mod.rs`.
- A field in `State` (`src/state.rs`) and its `Default`.
- A scene in `SCENES` (`src/scenes.rs`).
- A `Page` variant, its name and rail order in `crates/ve-engine/src/ui.rs` (only for a page that
  is new to the window, which also needs ve-app's match arms until Cutover).

Anything else in the shell (`shell/`, `theme.rs`, `widgets.rs`, `commands.rs`, `keys.rs`) is
the shell's: ask before changing it.

## Theme rules

- **Light and dark.** Every colour comes from `theme::Palette` (`Palette::of(dark)`, chosen by
  Settings' theme or the system's). Never a colour literal in a page; check a page in both
  (`--theme light|dark`).
- **The look** (ADR-0015, `achromatic-ledger`): no colour on chrome; one `primary` button per
  screen; grey secondaries; `accent` (teal) is the one data hue (bars, progress, a running dot);
  `warning` only on what needs a look; no gradients, no shadows at rest.
- **Type:** five sizes only: `TITLE` 24, `SECTION` 16, `KPI` 30, `BODY` 14, `SMALL` 12
  (`BODY_STRONG` is `BODY` at weight 500).
- **Spacing:** one gap between siblings, `GAP` 12; `INNER` 8 inside one control or item,
  `TIGHT` 4 between the lines of one block; page gutter `PAD` 24; `CARD_PAD` 20 inside cards; controls
  `CONTROL_H` 36 (`CONTROL_H_SMALL` 28); rail rows `NAV_ROW` 32; table rows `ROW_H` 44.
- **Edges:** 1px `border`; corners `RADIUS_CARD` 8, `RADIUS_CONTROL` 6, `RADIUS_CHIP` 4.
- **Buttons** come from `widgets::button`: a disabled button of any kind has the muted fill and
  grey label (#114).
- **Words:** CONTEXT.md's terms in every label (Entry, Location, Query, Moment, Task, ...).

## Rune

The `rune` dependency in this crate's `Cargo.toml` and the root `Cargo.toml`'s `[patch.crates-io]`
entries share one URL and rev (ADR-0018); they change together, only between Runs. Where Rune is in the way,
work around it here with a comment naming the limitation, or ask before patching the fork.
