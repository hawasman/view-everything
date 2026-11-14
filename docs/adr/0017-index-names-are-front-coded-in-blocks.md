# Index names are front-coded in blocks, not memory-mapped

Proposed. It is accepted once the numbers under *To measure before accepting* are taken; until then every figure marked [estimate] below is derived from the measurements on #31, not measured.

Names are the largest part of the Index. On the synthetic Index of #68 (5,021,103 Entries, every name distinct) `names.bytes` took 15.6 bytes per Entry and `names.starts` 4, together 94 MiB of the 217 MiB the loaded Index held. On the real Index of #31 (5.6M Entries) names took 23.5 bytes per Entry before interning; interned (ADR-0013) they are 71 MiB of text for 1.8M distinct names plus 7 MiB of `starts`, about 14.6 bytes per Entry. #31 named two ways to shrink them: memory-map `index.bin`, so that clean pages can be dropped, or compress the name bytes.

The names are front-coded:

- **Blocks of 16.** The distinct names keep their numbers. Each block of 16 starts with a name stored whole; every other name is stored as the length of the prefix it shares with the name before it, plus the rest. The shared prefix is cut back to a character boundary, so the stored text is whole strings and stays a `String`.
- **Three columns replace two.** `text` holds what is stored of each name. `lengths` holds, per name, the shared length (not for a block's first name) and the rest's length, each as LEB128, so usually two bytes. `blocks` holds where each block starts in both, 8 bytes per 16 names. `starts` (4 bytes per name) is gone.
- **Order.** A save numbers names in order of first use and Entries depth-first (ADR-0013), so a folder's new names are consecutive and sibling names (`IMG_0001.jpg`, `IMG_0002.jpg`) share prefixes. A name added after a load is front-coded against the last name, so the store never needs rebuilding in memory.
- **Reading one name** decodes at most 16 names from its block into a `String`; `Index::name` returns a `Cow<str>`, borrowed for a block's first name.
- **Reading many** goes through a `NameReader`, which keeps the last 64 decoded blocks. The Query matcher, Category sums, the Launcher, the Cleaner, CSV export, Owner detection and Snapshots read names this way, or append them in place with `Index::push_name`; none of them allocates per name.

## Trade-offs

| | Front-coding (chosen) | Memory-mapping `index.bin` |
|---|---|---|
| Name memory, synthetic 5M | 94 MiB → about 40 MiB of heap: about 8 bytes per name (5–6 of text, 2 of lengths, 0.5 of blocks) [estimate] | Heap −94 MiB, but file-backed RSS +94 MiB as soon as a Query has read every name: RSS the same [estimate] |
| Name memory, real 5.6M | 78 MiB → 40–57 MiB, saving 4–7 bytes per Entry; the spread is how many prefixes siblings share, which depends on the filesystem's listing order [estimate] | As above: the pages count until the kernel drops them under memory pressure |
| Load time (0.24 s for 5.6M, ADR-0013) | About a third fewer name bytes to read and check as UTF-8: −10 to −30 ms [estimate] | The names are not read at load: −50 to −100 ms; the first Query reads them instead [estimate] |
| Query speed | A name already in a cached block costs a slot check and a slice, a few ns as today. A miss decodes a block of 16 names, 100–200 ns. In id order a new block starts every 16 names: +30 to +60 ms of CPU per Query on the synthetic Index, spread over the rayon threads. On a real Index two-thirds of Entries carry a name first used elsewhere; if every one of them missed, +0.4 to +0.7 s of CPU, +50 to +90 ms on 8 threads. The 64 cached blocks keep the common names' blocks, so the real cost should be well below that [estimate] | As today while the pages are resident. After the kernel dropped them, the next Query reads up to 94 MB back: 50–100 ms on an SSD, seconds on a disk [estimate] |
| Save | The lengths of the saved order are coded first (2 bytes per distinct name held: 10 MB synthetic, 4 MB real), then the text is decoded again while it is written: two decoding passes, +50 to +150 ms per save at 5M [estimate] | Unchanged |
| Inserting | A name found by hash is decoded to compare it (at most 16 names). The lookup keeps each name's 32-bit hash beside its number so that growing it decodes nothing: 8 bytes a slot instead of 4, so the lookup a Sync builds is twice as large until `Index::idle` (about 23 → 46 MiB on the synthetic Index) [estimate] | Names added after the load need a heap side store and a lookup over both |
| Windows, macOS, Linux | The same code everywhere, no `unsafe`, no new dependency | Windows cannot replace a file while a view of it is mapped, so the atomic rename over `index.bin` would fail: saves would need numbered files and a remap. On Linux and macOS a file truncated under a mapping kills the process with SIGBUS (someone copying a file over `index.bin` while the app runs). Each OS reports the pages differently: RssFile on Linux, outside the memory footprint on macOS, in the working set but not private bytes on Windows. It needs `memmap2`, a new direct dependency (ADR-0011), and `unsafe` |
| Migration | Format 9; see below | A new file layout too: names at a known offset, outside bincode's stream |

Memory-mapping does not lower what the app holds once it is used: every Query reads every name (ADR-0013 said the same of mapping the whole Index). It moves the names from anonymous to file-backed memory, which only helps a machine short of memory, and then at the price of a slow next Query. Front-coding lowers the bytes for good and costs CPU on reads, which the block cache bounds.

## Migration

- **Format 9.** A format 7 or 8 file (v0.3.0-rc.1 writes 8) is converted on load, once: its other columns move over as they are, and its names are front-coded in number order, so every Entry keeps its name number. The conversion holds the old and the new names at once: about 78 + 45 MiB on the real Index, once [estimate].
- **Formats 5 and 6** are converted row by row as before; their names are front-coded as they are interned.
- **Older formats** still ask for a rebuild.
- **The first save** writes format 9. v0.3.0-rc.1 cannot read it ("saved by a newer version") and rebuilds by a scan.

## Consequences

- `Index::name` and `Index::display_name` return `Cow<str>`. A loop over many Entries uses `Index::name_in` with a `NameReader`, or `Index::push_name`, so it allocates nothing per name.
- A `NameReader` belongs to one Index; it starts afresh when the Index's generation changes.
- `NAME_BLOCK` (16) and `READER_SLOTS` (64) are the two knobs: smaller blocks decode less per miss and store more whole names; more slots miss less and cost about 500 bytes each per reader.

## To measure before accepting

Each before/after pair is the Wave base (8735873) against this change, release builds, as `docs/measuring-memory.md` describes, posted on #31:

1. **Name memory** with `mem_report` on the 5M synthetic Index (`gen_index 5000000 … synthetic`) and on a real Index with repeated names: the `names` allocations in the column list (`starts` and `bytes` before; `blocks`, `lengths` and `text` after) and the `Index::load` row's heap and RSS.
2. **Load time**: the `Index::load` row's time for a format 9 file and for the format 8 file of the same Index, and the one-time conversion (the new build loading the format 8 file: time and peak).
3. **Query speed**: the `View, ext:mp4` and `View, name Query file-4999` rows' times on both Indexes; on the real Index also a one-letter `launch.match` and a Cleaner search; and the `VE_BENCH=1` scroll timings. The decision stands only if none of these is slower than before by more than run-to-run noise; otherwise raise `READER_SLOTS` or lower `NAME_BLOCK` and measure again.
4. **Save**: the time and peak of `Index::save` at 5M.
5. **The first insert after a load**: the `Sync of the folder` row (`mem_report <index> <folder>`), for the lookup's build time and size.
