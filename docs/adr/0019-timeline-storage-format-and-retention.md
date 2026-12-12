# The Timeline on disk is append-only gzipped JSON logs beside the Index

Performance and Network share one Timeline. It used to live only in memory, so a restart lost the hour. It now also goes to `timeline/` beside the Index, written by the recorder in the tray process while that process runs, whether the window is open or not. The time the process is not running is a gap. No background service records it (ADR-0003, ADR-0012). This closes the PRD §9 open decision.

## Format and retention

- **Seconds:** each second's Sample is one JSON line in `seconds-<first second>.jsonl.gz`. A log holds one hour of one run. A process table, connection list or traffic table shared with the line before it is written as `"Same"`, so a table read every two seconds is stored once. The lines of a minute are gzipped together and appended as one gzip member when the minute ends, when the hour changes, and on quit (`Engine::shutdown` or dropping `Perf`). Logs from hours wholly older than the last hour are deleted.
- **Minutes:** when a minute ends, its seconds are rolled up into a `Minute`: mean and peak CPU, mean memory, disk and interface bytes, the 10 busiest Processes, and the 20 Program and Destination pairs that moved the most bytes with what the others moved summed as other (#128; a rollup written before that keeps traffic per Process, which reads as no traffic). Each rollup is appended as its own gzip member to `minutes-<first minute>.jsonl.gz`. A log holds one day of one run. Logs from days older than 30 days are deleted.
- **Cap:** after each rollup, if the folder is over 200 MB, whole logs are deleted oldest first. The logs being written are never deleted.
- **Crashes:** a run never appends to a log an earlier run left. A gzip member a crash cut short therefore ends only its own log, and reading stops there. A crash loses at most the minute of seconds not yet written; the rollup of the last minute written is made on the next launch.
- **Launch:** the engine opens the folder at once and reads the newest hour of seconds on a thread of its own. Samples recorded while it reads stay where they are; the loaded ones go before them.

## Measured trade-offs

Measured on a real machine (a desktop with 40+ network interfaces and about 400 processes), using 129 Samples recorded through `LinuxBackend` on `/` in a release build. The alternatives were fed the same records, after the `"Same"` elision (30.7 KB of JSON per second on average; 65 KB without the elision).

| Format | Bytes per second on disk | An hour of seconds | Write cost per second | Reading an hour back |
|---|---|---|---|---|
| **Append-only gzipped JSON lines (chosen)** | 3.8 KB | 13.6 MB | 0.5 ms (serialise + gzip) | about 0.4 s (15 ms per 129 s) |
| SQLite, one JSON row per second, WAL | 31.9 KB | 115 MB | 0.1 ms insert + commit, plus serialisation | about 0.13 s (4.7 ms per 129 rows) |
| SQLite with zlib-compressed rows | 5.0 KB | 18 MB | 0.35 ms, plus serialisation | about the same plus inflating |
| Gzipped columns rewritten like Snapshots (ADR-0010) | 3.7 KB | 13.3 MB | rewriting the hour once a minute: about 1.06 s of gzip a minute | about 0.4 s |

Per-minute rollups are 1.6 KB of JSON and about 0.5 KB as a gzip member. That is about 21 MB for 30 days, so the default retention takes about 35 MB, well under the cap. Reading the counters each second (the process table, connections and traffic) takes 30 to 40 ms. Writing the second to disk adds 0.5 ms.

- **SQLite** is the fastest to write and to query by range. It needs `rusqlite` and a bundled C library, a dependency the audit (ADR-0011) would have to take on for one store. Uncompressed, an hour of seconds and 30 days of minutes would take about 140 MB, close to the cap. Compressing each row closes most of the size gap, but each row is then a blob that SQL cannot look into.
- **Gzipped columns** compress as well as the logs, but a column file cannot be appended to. Either the hour is rewritten every minute (about a second of CPU a minute, on a tray app that should be idle), or it is written only on quit and a crash loses the hour.
- **Append-only logs** need no new crate: `flate2` and `serde_json` are already in the build. They write once per minute, and a crash loses at most that minute. Retention and the cap are file deletions decided by listing the folder, as for Snapshots. Nothing is ever rewritten. The cost is reading a range: a whole log is read and filtered. That is cheap at one log an hour and one a day.

## Consequences

- The Sample types (`Sample`, `Processes`, `Connections`, `Traffic` and what they hold) derive `serde`; a field added to them must stay readable from older logs, or older lines are skipped as unreadable (a gap, never an error).
- `Perf::at`, `summary`, `peaks`, `gaps` and the agents' Performance and Network tools read the in-memory hour, which is restored from disk at launch. Their behaviour is unchanged. `Perf::minutes` reads the rollups for the 30 days.
- Names (`Arc<str>`) shared between Samples in memory are separate copies after a reload, until the next table is read.
