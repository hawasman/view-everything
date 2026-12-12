# ve-ui

The View Everything window on [Rune](https://github.com/anomalyco/rune) (ADR-0018), binary
`view-everything`. It reuses `ve-engine` and `ve-ui-model`; it holds no logic that needs no
toolkit (that goes to `ve-ui-model`).

## Run

```sh
cargo run -p ve-ui                                  # the window, with the real Index
cargo run -p ve-ui -- --snap out.png --tree out.json --scene browse --theme dark --size 1440x900 --scale 1
crates/ve-ui/snap-all.sh /tmp/snaps                 # every page, light and dark (CI runs this)
cargo run -p ve-ui -- --scene table                 # the shared table over 200,000 rows
cargo run -p ve-ui -- --window launcher --scene launcher --snap launcher.png --size 640x440 --scale 1
cargo run -p ve-ui -- --launcher                    # opens the running app's Launcher (or starts the app and opens its own)
```

A headless run (`--snap`, `--tree`, `--list-scenes`) starts no Engine, socket or tray: the scene
(`src/scenes.rs`) fills the window's state with a fixed Engine reading. Rune's other flags are in
its `crates/rune/README.md`, "Agent tooling".

`VE_FRAME_TRACE=<ms>` prints `frame-trace: Shell/<page> took N ms` to stderr for every drawn
frame whose work on the UI thread takes at least that long (`src/trace.rs`).

In the UI sandbox (see `AGENTS.md`), this binary runs by default and `ui NAME ...` drives it.

With `--features bench`, `VE_BENCH_MOUNT`, `VE_VOLUMES` and `VE_FAKE_SHARE` choose the Volumes
(`host::volumes`); `examples/` writes and measures synthetic Indexes (`docs/measuring-memory.md`).

## How it is built

- `main.rs`: arguments (`--hidden`, `--launcher`, `--no-elevate`; Rune takes the rest), Windows'
  elevation, the Engine, socket, tray and the Launcher's window and global shortcut for a real
  run, then `App::run`.
- `host.rs`: the single-instance engine socket (`ve ui`, a second launch's `show`, `launcher`),
  the Engine, the hold on Live updates at a login start, and the sampler that reads the Engine
  off the UI thread and hands the window a `Reading`.
- `launcher.rs`, `launcher/`: the Launcher (#102), a second, borderless window with its own
  state: `launch.match` off the UI thread, each row's icon (`icons.rs`: a program's own from the
  icon theme, else a glyph), and the global shortcut (`shortcut.rs`, from spike #85). Its
  headless scenes are `launcher` and `launcher-empty` (`--window launcher`).
- `tray.rs`: the tray icon (the app icon, drawn with resvg); its menu opens the window or the
  Launcher, syncs, starts held Live updates, lists the running Tasks, or quits.
- `commands.rs`: the one command list (`ve_engine::ui`). The rail, the window's keys
  (`keys.rs`) and `ve ui` all change the window through `commands::run`; `ve ui status` reads
  `commands::status`. Nothing there changes data.
- `shell/`: title bar (the Query box; the window's own frame and controls), rail, Inspector,
  Timeline dock, status strip.
- `pages/`: one module per page, and the registry.
- `theme.rs`, `widgets.rs`: the tokens and the shared parts every page draws with.
- `table.rs`, `table/`: the one table every list uses (below).
- `hooks.rs`: the window's `AppSpec::setup` and `AppSpec::poll`, one dispatcher each.
- `controls/`: the window's own controls, from the theme's tokens only: switch, segmented
  control, select and its menu, dialog, labelled text field. Whether a menu or dialog is open is
  the page's state; the page draws it at its root (inside a scroll area it would be clipped). A
  dialog is modal: it takes focus, the window behind is inert, Esc or a press outside closes it.
- `remote_form/`: the Remote dialog's fields, one form per Remote kind (SSH, S3, FTP, WebDAV,
  Azure), over `ve_ui_model::remote_form`'s models.

### The table (`table.rs`)

Every list (Browse, Cleaner, Duplicates, Performance, Apps, Work, Network) draws with `table::Table`:
a sticky header whose columns sort (an arrow on the sorted one), a size bar inside a size cell,
the row count and the cursor's row, Back to top, hover, the cursor and selection. Only the rows in
view are built; there is no pager.

- **Rows:** implement `table::Rows` for the page's data: `len`, `cell(id, col)` (text),
  `bar(id)` (0 to 1, for a column with `bar`), `sorted(col, descending)` (every id in order; runs
  on a thread of its own), `inspect(id)` (what the Inspector shows) and, for rows that change in
  place, `same(id)` (what the row stands for across readings: a Process by PID and start time;
  the id by default) and `wraps(id)` (a row drawn as one line of text across the whole row,
  wrapped to its full text and as tall as it needs: a Cleaner step). Ids are `0..len` and stable: a sort reorders positions, never ids.
- **Columns:** a `&'static [table::Column]`: `title`, `width` (`None` takes the space left),
  `end` (numbers at the cell's end) and `bar` (needs a `width`).
- **State:** `Table::new(key, columns, rows)` in the page's state (`key` prefixes every key the
  table draws: `KEY/r{pos}` rows, `KEY/sort/{col}` headers, `KEY/scroll`, `KEY/top`), and one
  line in `table::TABLES` so `poll` reaches it. `sort_by(sort)` gives it a first sort. Rows
  changed (a new Query): build a new `Table`. Rows read again (a live list, a new Moment):
  `set_rows(rows)` keeps the sort (run again off the UI thread), the selection and the cursor of
  rows that are `same`, puts new rows last until the sort lands, and has drawn rows show the new
  text. `budget(cells)` raises the text cells a frame shapes, for a table whose every row changes
  each reading (Processes: one viewport a frame, no placeholder frames), from the table's second
  frame on: its first frame also builds the page around it, so it shapes the default (#146).
- **Drawing:** `table::view(s, get, get_mut, p)` with `get`/`get_mut` reaching the table in
  `State`; it fills the height it is given (give its parent `grow(1.0).min_h(0.0)`).
- **Mouse and keys:** click selects alone, Ctrl+click toggles, Shift+click selects the range;
  Up, Down, Page Up, Page Down, Home, End move the cursor and select its row (Shift extends, Ctrl
  moves the cursor only, then Ctrl+Space toggles); Ctrl+A selects every row. The cursor's row is
  in the Inspector; when the Inspector clears (Esc, which the window takes first), the selection
  does too, and Esc on the table clears rows that left the Inspector empty. A header clicked while
  a sort runs sorts once that one is shown. The table takes
  focus on a click and draws no focus ring: the rows show the cursor and selection (#112).
- **Reading the selection:** `selection()` (count, cursor), `selected_ids()`, `cursor_id()`,
  `sort()`.
- **Setting it:** `select_ids(ids, cursor)` selects rows a page names (keeping a selection
  across new rows, Show in Browse) and returns the cursor's row key to scroll into view;
  `table::inspect_cursor(s, get_mut)` then puts the cursor's row in the Inspector as a click
  would. `mark_sorted(sort)` draws the header's arrow for rows built already in that order.
- **Hooks** (all optional; `Table::with_hooks(table::Hooks { .. })`): `secondary(s, id, at, tx)`
  for a right-click (the row is selected first unless it was; `at` is in window points, for a
  context menu), `activate(s, id, tx)` for a double-click or Enter on the cursor's row, and
  `toggle(s, id)` for a tree: with `Rows::lead(id)` returning `Some(Lead { depth, open })` the
  Name cell is indented (a full step for the first three levels, a quarter step past them) and a folder gets a chevron (keyed `KEY/toggle/{id}`) that runs it, as
  Right (closed) and Left (open) do on the cursor's row. A page that builds a new `Table` for the
  same key drops its rows' memos (`tx.invalidate_memos_by_prefix("KEY/m")`): they are keyed by
  position.
- **What keeps frames under 8 ms** (#83, #138; 200,000 rows, `--scene table`): rows keyed by
  position with a fixed `virtual_rows_version` (a sort rekeys nothing), a `memo` per row on
  (id, generation, selected, cursor, theme) and one per row's text on (id, generation), `virtual_overscan(0.0, 0.0)`, at most
  15 text cells shaped a frame (rows past that are placeholders that `poll` fills on the next
  frames), sorts off the UI thread, and a scroll that never runs the view (the visible range is
  bookkeeping only). Selection is a bit per id, so it survives a sort.

### Entry actions (`actions.rs`, `actions/`)

What the window does to Entries, for every list that shows them (Browse, Duplicates, the
Inspector). Entries are `ve_core::EntryId`s, or a path where only that is known; whatever needs
the Index runs off the UI thread.

- `actions::open_menu(s, ids, last, at)`: the context menu of `ids` (the list's selection; `last`
  the row right-clicked) at `at` (a `table::Hooks::secondary` point): Open, Show in file manager,
  Open terminal here, Copy path(s), Copy name and size, Show in Browse, Zoom in, Zoom out, Sync
  this folder, Export to CSV, Move to Trash…. Disabled rows say why (a Remote syncs whole only,
  a read-only or Offline Volume, more than `MAX_OPEN` to open).
- `actions::ask_trash(s, ids)`: the Trash confirmation dialog (a folder takes what is under it),
  then the Engine's Trash Task; `actions::sync_folder(s, id)`, `actions::zoom(s, folder)`,
  `actions::export_csv(s, ids)` (`None`: the flat list) and `actions::show_in_browse(s, path)`.
- Drawing: the page that uses them draws `actions::view(s, cx, p)` at its root (the open menu or
  dialog) and `actions::note(s, p)` where it shows what an action said (copied, moved to the
  Trash, could not open). `ve ui status` lists the open menu or dialog; the window's Esc leaves
  them their own.
- Off the UI thread: `actions::later(name, work, apply)` runs `work` on a thread of its own and
  `apply` with its answer at the start of the next frame (`hooks::poll`).
- Export to CSV writes to the Downloads folder (else home) under a free name: this build has no
  Save dialog (Rune's needs its `native-file-dialog` feature).

## Adding a page

1. Write `src/pages/<name>.rs` exporting `pub const PAGE: PageDef` (copy a placeholder page): the
   `ve_engine::ui::Page` it is, its title, rail label and group, whether the Query filters it,
   when the rail shows it, and its `view`. `lane` (or `None`) draws the page's lane on the
   Timeline dock, under the dock's row while the page shows: its Module over time, taking its own
   pointer and keys (Performance's scrubs the Moment; Network's sets the Span). `facts` (or
   `None`) gives the Inspector (label, value) rows under the id for what the page put there, and
   `inspector_body` (or `None`) draws more under them (Network: a Program's graph and Destinations).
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
- A table in `table::TABLES` (`src/table.rs`).
- A call in `hooks::setup` or `hooks::poll` (`src/hooks.rs`) for a part that needs the waker or
  a turn at the start of every frame; nothing else takes `AppSpec::setup` or `AppSpec::poll`.
- A `Page` variant, its name and rail order in `crates/ve-engine/src/ui.rs` (only for a page that
  is new to the window).

Anything else in the shell (`shell/`, `theme.rs`, `widgets.rs`, `commands.rs`, `keys.rs`) is
the shell's: ask before changing it.

## Theme rules

- **Light and dark.** Every colour comes from `theme::Palette` (`Palette::of(dark)`, chosen by
  Settings' theme or the system's). Never a colour literal in a page; check a page in both
  (`--theme light|dark`).
- **The look** (ADR-0015, `achromatic-ledger`): no colour on chrome; one `primary` button per
  screen; grey secondaries; `accent` (teal) is the one data hue (bars, progress, a running dot);
  `warning` only on what needs a look; no gradients, no shadows at rest.
- **Category colours:** what is split by Category (the Overview's Location bars and Categories,
  the Treemap, Browse) takes `Palette::category(Category)`, one hue per Category in
  `Category::ALL` order; on a Location's bar `unindexed` is Unindexed Space and `free` is Free
  (also the track any bar fills). They are data hues, never chrome.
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
