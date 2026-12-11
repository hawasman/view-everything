# spike-rune

Throwaway spike for #81: a [Rune](https://github.com/anomalyco/rune) window showing live Index
counts (Entries, Entries read by the running Sync, Volumes, and the Sync's phase) from the engine.
Wave 2's spikes (#82–#85) build on it; Cutover (#105) deletes it. `ve-app` does not depend on it.

The window starts the engine in-process with the Index in memory only (never saved, so a real
Index is untouched) and Syncs the fixed, local Volumes. A sampler thread reads the counts four
times a second, off the UI thread, and wakes the window when they change.

## Run

```sh
cargo run -p spike-rune
```

In the UI sandbox (see `AGENTS.md`):

```sh
cargo build -p spike-rune --release
VE_BIN=$PWD/target/release/spike-rune scripts/ui-sandbox.sh start spike-NAME
scripts/ui-sandbox.sh shot spike-NAME /tmp/spike-NAME/1.png
scripts/ui-sandbox.sh stop spike-NAME
```

## Headless: PNG and element tree

One command renders the view to a PNG and dumps the element tree (layout and drawn rects, styles,
accessibility tree), with no display server and no engine; the scene supplies fixed counts:

```sh
cargo run -p spike-rune -- --snap out.png --tree tree.json --scene syncing --settle
```

Scenes: `syncing`, `idle` (`--list-scenes`). The crate enables Rune's `tooling` feature, so a
release build takes the same flags. Rune's other flags (`--size 620x520`, `--scale 2`,
`--script`, `--video`) are in Rune's `crates/rune/README.md`, "Agent tooling".

## Rune pin

Rune is pinned to one `dev` rev in this crate's `Cargo.toml`, and the root `Cargo.toml` copies
every `[patch.crates-io]` entry of that rev's root `Cargo.toml` at the same URL and rev. Change
them together, only between Runs; check `cargo check -p spike-rune` prints no
`Patch ... was not used` warning.
