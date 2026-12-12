# Dependencies are audited with cargo-audit; five kinds of "unmaintained" stay

`cargo audit` (RustSec) must report no vulnerabilities and no yanked crate. The zip crate was the first fixed this way: 2.6.1 carried RUSTSEC-2026-0367/0368/0369 and GHSA-m665-v7pm-7grj, and is now 9.1.3. The self-updater never calls `ZipArchive::extract`: it reads the one entry named exactly `view-everything.exe` into memory and refuses it if it is a symlink, so a downloaded zip cannot write anywhere. Tests cover `..` names, absolute names and a symlink entry. At the move to Rune (0.3.0-rc.3), serde_json 1.0.154 (RUSTSEC-2026-0649/0650/0659) and url 2.5.8 (RUSTSEC-2026-0592) went to 1.0.157 and 2.5.9, and the yanked async-executor, pin-project-lite and serde 1.0.229 to their next releases.

## The Rune dependency set

The window is `ve-ui` on Rune (ADR-0018), a git dependency on `anomalyco/rune` at one pinned rev, `f178aaec3722c77d6d75fb6ad02a2e789c9ab7ff`. Cargo does not inherit a git dependency's `[patch.crates-io]`, so the root `Cargo.toml` copies Rune's: its own forks of **wgpu-hal**, **naga**, **winit**, **sctk-adwaita** and **parley_engine**, each from the same URL and rev as the `rune` dependency. `cargo audit` checks these by their crates.io names and versions; they carry Rune's changes on top, not ours. Rune's own crates (`rune`, `rune-accesskit-*` and the rest) are not on crates.io, so RustSec has nothing to say about them; they move only when the rev does.

No patch of our own was made during the migration: every Rune entry is the upstream rev above, and the fork `HassanHamid201/rune` holds no commit the app uses. A patch, when one is needed, goes to a branch of that fork from the pinned rev, every Rune entry (the dependency and the five `[patch]` entries) moves to the fork's one rev together, and this ADR names the patch and the upstream issue it was filed as. Moving the rev, to upstream or the fork, is its own change, with `cargo audit` re-run on it.

The gpui-kit window (`ve-app`, with `gpui-pre` 0.3.10 and `gpui-kit` 0.8.1) and its spikes are deleted; the warnings only GPUI brought (instant, paste, rustybuzz, rustls-pemfile) went with it.

## Unmaintained warnings that stay

Six "unmaintained" warnings remain. None is a vulnerability, and each has a reason to stay:

- **bincode 1.3.3** (RUSTSEC-2025-0141), used directly by ve-core and ve-scan for the Index and the duplicates cache. It is finished software, and its latest release, 3.0.0, is a `compile_error!` tombstone. Replacing it changes the on-disk Index format that ADR-0001 shares between sessions, for no security gain. Revisit if a maintained serde binary format is wanted for another reason.
- **chrono 0.4.45** (RUSTSEC-2026-0543), used directly by every crate but the helpers for dates, and by `trash` and `suppaftp`. No fixed release exists and the dependents pin it; replacing it is a change across every crate for no security gain.
- **ttf-parser 0.25.1** (RUSTSEC-2026-0192), through `ab_glyph`, which Rune's `sctk-adwaita` fork uses to draw the title of a client-side decorated window on Wayland. It goes when Rune's fork moves off it.
- **zbus_names, zvariant, zvariant_derive** (RUSTSEC-2026-0370/0371/0372), through `zbus`: the desktop portals (`ashpd`: the Launcher's global shortcut and its settings) and Rune's accessibility bridge on Linux (`rune-accesskit-unix`, AT-SPI). They go when zbus moves off them.

Re-run `cargo audit` when moving the Rune rev or bumping a direct dependency, and before each release.
