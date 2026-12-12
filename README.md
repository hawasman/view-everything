# View Everything

[![CI](https://github.com/hawasman/view-everything/actions/workflows/ci.yml/badge.svg)](https://github.com/hawasman/view-everything/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/hawasman/view-everything)](https://github.com/hawasman/view-everything/releases/latest)
[![License: MIT or Apache-2.0](https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-blue)](#license)

**Find any file by name instantly, and see what is using your disk space.** A free, open-source desktop app for Linux, Windows and macOS.

[Install](#install) · [Features](#features) · [First run](#first-run) · [Query language](docs/guide/query-language.md) · [Command line](docs/guide/command-line.md) · [Docs](docs/README.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/explorer-dark.png">
  <img alt="Browse: a folder tree beside a Treemap of the same folders, with the Inspector at the right" src="docs/images/explorer-light.png">
</picture>

It keeps one Index of every file on your Volumes, saved between runs, so searching and sizing never wait on a scan. It sends nothing anywhere: no telemetry and no account.

## Features

### Find
- **One Index** of every local Volume. Removable disks stay searchable as Offline Volumes after you unplug them. Mounted network shares are opt-in.
- **Remotes:** index SSH/SFTP, S3, FTP, WebDAV and Azure Blob storage, read-only. [More](docs/guide/remotes.md)
- **Query:** results as you type, with modifiers such as `ext:`, `size:>1gb`, `dm:yesterday`, `regex:`, `dupe:` and `owner:`. [More](docs/guide/query-language.md)
- **Saved Queries** for the searches you repeat.
- **Command line:** `ve find`, `ve top` and `ve export` read the same Index. [More](docs/guide/command-line.md)
- **Agents:** `ve mcp serve` lets your own agent (any MCP client) read the Index, Performance, Network and Apps, once you approve it for each. [More](docs/guide/agents.md)

### See
- **Overview:** three answers, most severe first: what is filling the disk (the fullest Location, what can be cleaned up, the largest Owner), what is slowing the machine (CPU and memory over the last hour, the busiest process) and what is talking (the busiest interface, the hour's connections, the process holding the most open); each opens its page. Then what is indexed, the Trash, when the Index was last synced, a used bar per Location, the Categories, and the largest and most recently modified files.
- **Browse:** a tree and a flat list beside a Treemap, all driven by one Query box that works from every page. Double-click any folder to zoom into it. Select several rows for the right-click menu: Open, Show in file manager, Open terminal here, Copy path, Trash, Sync this folder and Export selection to CSV.
- **Treemap and Inspector:** folders labelled with their name and size down to an adjustable Depth, coloured by Category or by Owner kind; hover shows every enclosing folder. The **Inspector** at the right shows the selected Entry's size, share and contents, with its actions; it shows a Location or a Task the same way.
- **Owners:** the program, game, package or project a folder belongs to, found for Steam games, installed programs, system folders and code projects. [More](docs/guide/owners.md)
- **Apps:** installed packages, Flatpaks, Steam games and `/opt` programs on Linux, each with its size on disk from its Owner roots, and what starts at login. [More](docs/guide/apps.md)
- **Snapshots and Compare with:** a daily Snapshot of folder sizes, and a Change column showing what grew. [More](docs/guide/snapshots-and-export.md)
- **Export** to CSV or the Treemap to PNG. [More](docs/guide/snapshots-and-export.md#export)
- **Performance:** CPU per core (performance and efficiency cores told apart), memory composition, per-disk throughput and every process by CPU, memory and I/O, now or at any second of the last hour on the Timeline dock (Linux). [More](docs/guide/performance.md)
- **Network:** receive and send throughput per interface and what each moved in the last hour, and every open TCP/UDP connection with the process holding it, on the same Timeline; an interface that goes away keeps its history (Linux). [More](docs/guide/network.md)

### Clean
- **Cleaner:** temporary files, caches and build artefacts (`target/`, `node_modules`, `.next` …), each with its size and a safe default tick. Every item is checked again on disk before it is removed. Add your own Cleanup Rules in TOML. [More](docs/guide/cleanup-rules.md)
- **Duplicates:** files with identical content, confirmed by hash, largest waste first. Keep one, trash the others. [More](docs/guide/duplicates.md)
- **Trash** and Empty Trash, with confirmation.

### Stay current
- **Sync now** for everything, one Location or one folder; Catch-up at launch and a periodic Sync.
- **Live updates:** changes show within seconds on macOS, and on Linux with an opt-in helper. [More](docs/guide/live-updates-and-background.md)
- **Tasks:** every background job (Sync, Duplicate search, Clean, Compare …) shows its progress in the sidebar and can be cancelled.
- **Tray and start at login,** both off by default. [More](docs/guide/live-updates-and-background.md#background-tray-and-start-at-login)
- **Signed self-updates.** [More](docs/guide/updates-and-verification.md)

<table>
  <tr>
    <td width="50%"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/dashboard-dark.png"><img alt="The Overview" src="docs/images/dashboard-light.png"></picture><br><sub>Overview</sub></td>
    <td width="50%"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/cleaner-dark.png"><img alt="Cleaner with a Cleanup Plan" src="docs/images/cleaner-light.png"></picture><br><sub>Cleaner</sub></td>
  </tr>
  <tr>
    <td width="50%"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/duplicates-dark.png"><img alt="Duplicates: folders first, then files, by wasted space" src="docs/images/duplicates-light.png"></picture><br><sub>Duplicates</sub></td>
    <td width="50%"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/tasks-dark.png"><img alt="Work: Tasks, Locations and Proposals" src="docs/images/tasks-light.png"></picture><br><sub>Work</sub></td>
  </tr>
</table>

## Platform support

| | Linux | Windows | macOS |
| --- | :---: | :---: | :---: |
| Index, Query, Treemap, Cleaner, Duplicates | ✓ | ✓ | ✓ |
| Remotes | ✓ | ✓ | ✓ |
| [Live updates](docs/guide/live-updates-and-background.md#live-updates-by-platform) | opt-in, needs root | — (periodic Sync) | ✓ |
| [Fast whole-disk read](docs/guide/live-updates-and-background.md#windows-administrator-rights) | — | NTFS, as administrator | — |
| [Clean as admin](docs/guide/cleanup-rules.md#admin-only) | ✓ (`pkexec`) | shows the command | shows the command |
| [Tray and start at login](docs/guide/live-updates-and-background.md#background-tray-and-start-at-login) | ✓ (needs a tray host) | ✓ | ✓ |
| [Self-update](docs/guide/updates-and-verification.md#self-update) | AppImage | ✓ | ✓ |

## Install

Download the latest build from the [Releases](https://github.com/hawasman/view-everything/releases/latest) page:

| Platform | File |
| --- | --- |
| Windows | `view-everything-windows-x86_64.msi`, or the portable `.zip` |
| Linux | `view-everything-x86_64.AppImage` (`chmod +x`, then run it), or the AUR package |
| macOS (Apple Silicon and Intel) | `view-everything-macos-universal.dmg` |

- **macOS:** the app is not notarized. The first time, right-click it in Applications and choose **Open**.
- **Verify a download:** every file has a minisign signature. [How](docs/guide/updates-and-verification.md#verify-a-download)

## First run

1. **Open the app.** It builds the Index; the rail's Tasks block shows the progress. [More](docs/guide/live-updates-and-background.md)
2. **Search.** Type in the Query box at the top, for example `size:>1gb` or `ext:iso`. [More](docs/guide/query-language.md)
3. **Look at the Treemap.** Double-click a folder to zoom into it; click a tile to see it in the Inspector.
4. **Open the Cleaner** to see what can be reclaimed. Nothing is removed until you press Clean. [More](docs/guide/cleanup-rules.md)

## Build from source

Needs a stable Rust toolchain. On Linux, Rune (the window's toolkit) also needs these development packages (Debian/Ubuntu names):

```sh
sudo apt-get install pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libxcb1-dev libvulkan-dev libegl1-mesa-dev libfontconfig1-dev libfreetype6-dev
```

```sh
cargo build --release
./target/release/view-everything
```

The workspace has `ve-core` (Index, Query, Filter), `ve-scan` (scanning Volumes and Remotes, watching mounts), `ve-engine` (the engine the app hosts: Index, Tasks, Locations, Live updates, Sync scheduling, Snapshots), `ve-ui-model` (what the window does that needs no UI toolkit: Overview answers, Settings, the Treemap layout, the updater), `ve-ui` (the window, on Rune), `ve-cli` (`ve`), `ve-fanotify` (the Linux Live updates helper) and `ve-nettrace` (the Linux Traffic helper). Packaging scripts are in [packaging](packaging): the AppImage and `.dmg` builds, the WiX source for the MSI, and an AUR `PKGBUILD`.

To contribute, enable the pre-commit hook once per clone. It runs the same checks as CI (rustfmt, clippy with warnings denied, and the tests):

```sh
git config core.hooksPath .githooks
```

The terms used in the app and the code are defined in [CONTEXT.md](CONTEXT.md), and design decisions are in [docs/adr](docs/adr). Maintainers: see [Releasing](docs/releasing.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option. The Inter and IBM Plex Mono fonts the window draws with (built in by Rune) are under the SIL Open Font License (see [packaging/licenses](packaging/licenses)).
