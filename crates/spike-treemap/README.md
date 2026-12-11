# spike-treemap

Throwaway spike for #82: the real Treemap layout and hit-testing (`ve_ui_model::treemap`) drawn
on [Rune](https://github.com/anomalyco/rune) for a synthetic 5M-Entry Index, with every frame's
time logged. Cutover (#105) deletes it. Builds on `spike-rune` (#81).

- **The Index:** built in memory on start (about a second): one Location, `/synthetic`, holding
  16 Areas × 40 Projects × 40 Packages and files spread evenly over the Packages, sizes from
  1 KiB to 4 GiB (times a Project weight of 1 to 32) with a few large files dominating,
  extensions over every Category. The `gen_index` Index (50k equal folders) lays out as a single
  tile, so it is not used here. `VE_SPIKE_ENTRIES` changes the size.
- **Drawing:** one `canvas_with_live` holds every tile as one rectangle; its `LiveRev` is bumped
  only when the tiles change, so a hover rebuilds no shape. The hovered tile's outline is a
  separate absolutely positioned element.
- **Input:** hover names the Entry above the Treemap; a click zooms into the outermost folder
  under the pointer; a right-click zooms out. Layout (and the hover's hit test) runs on the UI
  thread in the handler; a zoom is judged on `latency_ms`, which covers it whichever part of the
  frame Rune counts it in.
- **Frame log:** every drawn frame prints
  `frame-trace: kind=<hover|zoom|resize|other> latency_ms=.. update_ms=.. encode_ms=..` to
  stderr (`App::on_frame_encoded`). Frame time is `update_ms + encode_ms`, as `VE_FRAME_TRACE`
  times a render; `latency_ms` runs from the input event to the end of encoding, which adds the
  wait for the next refresh. Each layout prints `layout: N tiles at WxH in T ms`.
- **Layout alone:** `VE_SPIKE_LAYOUT_BENCH=1 spike-treemap` times `layout` with no window at
  each zoom level, Index down to a Package.

## Run

```sh
cargo build -p spike-treemap --release
VE_BIN=$PWD/target/release/spike-treemap scripts/ui-sandbox.sh start NAME
scripts/ui-sandbox.sh xdo NAME mousemove 600 400
grep frame-trace $XDG_RUNTIME_DIR/ve-ui-sandbox/NAME/app.log
scripts/ui-sandbox.sh stop NAME
```

Headless, a 100,000-Entry scene: `cargo run -p spike-treemap -- --snap out.png --scene small --settle`.

Results and the verdict are on #82.
