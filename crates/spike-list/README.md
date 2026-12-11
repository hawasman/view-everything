# spike-list

Throwaway spike for #83: a [Rune](https://github.com/anomalyco/rune) virtual list
(`El::virtual_rows`) over 10M rows that scrolls, sorts (Name, Size; click a column header, click
again to flip) and selects with the mouse and the keyboard. Cutover (#105) deletes it.

The rows are synthetic Entries (a name and a size each, generated in about 0.5 s): no engine, no
Index. `VE_SPIKE_ROWS=N` changes the row count.

## Keys and mouse

| Input | Does |
|---|---|
| click | selects the row alone |
| Ctrl+click, Ctrl+Space | toggles the row |
| Shift+click, Shift+arrows/Page/Home/End | selects from the anchor to there (with Ctrl too, only adds) |
| Up, Down, Page Up, Page Down, Home, End | moves the cursor row, selects it alone and keeps it in view |
| Ctrl+ those keys | moves the cursor row only (then Ctrl+Space picks rows apart) |
| Ctrl+A, Esc | selects every row, clears |

## Measure

Headless (no window, no GPU; `Runtime::frame` timed, frames paced 1/120 s apart):

```sh
cargo build -p spike-list --release
target/release/spike-list --bench
```

The real window, in a UI sandbox with Rune's frame log (see `AGENTS.md`):

```sh
cargo build -p spike-list --release --features profile
crates/spike-list/live.sh
```

`live.sh` drives the window with xdotool (wheel, Page Down and Down held at 25/s, End/Home,
Shift+End, Ctrl+A, Esc, both sorts while the wheel runs) and prints a frame-time table per step.
A frame's time is its work on the UI thread (input, build, upload, encode, submit), without the
wait for a drawable (vsync) or for present.

## How it is built

- Row keys are positions (`r{i}`) with a fixed `virtual_rows_version`, so Rune keys the 10M rows
  once at start (about 0.9 s) and never again: a sort changes no key, and the rows in view
  rebuild with what now sits at their positions.
- Each row is a `memo` on (id, selected, cursor), so a selection change rebuilds only the rows it
  changes.
- `virtual_overscan(0.0, 0.0)`: no rows mounted beyond the viewport. With Rune's default (two
  viewports either side) a jump or a sort builds five viewports of rows in one frame.
- Sort runs on a thread of its own, in a rayon pool of a quarter of the cores at nice 19, then
  hands the new order (and its inverse) to the window through `poll`. The old order is freed on
  another thread.
- Selection is a bit per row id (survives a sort) plus anchor and cursor positions. A Shift range
  changes only the rows between the old and new end; a change of more rows sets the bits on
  every core, or rebuilds the selection when that costs less.
