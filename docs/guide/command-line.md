# Command line

`ve` asks the running app, so its answers include changes from the last few seconds. With the app closed it reads the saved Index instead, and says so on stderr. It never writes the Index. Open the app once to build it.

## Where to find it

| Platform | Location |
| --- | --- |
| Linux (AppImage) | `usr/bin` inside the AppImage; get it out with `./view-everything-x86_64.AppImage --appimage-extract` |
| Linux (AUR) | on your `PATH` |
| Windows | next to `view-everything.exe` |
| macOS | `View Everything.app/Contents/MacOS/` |

## Commands

```
ve find   [--csv|--json] [--path DIR] <QUERY>...                     matching paths, one per line
ve top    [--csv|--json] [--path DIR] [--files] [-n N] [QUERY]...    largest folders (or files) by On-disk Size
ve export [--json] [--path DIR] [QUERY]...                           CSV of a Query's results (everything without one)
ve mcp serve | --list-requests | --approve CODE                      MCP server for agents, and their approval
ve proposals [--apply ID | --dismiss ID]                             agents' Proposals, and your answer to one
ve ui COMMAND [ARGS]... | status | commands                          drive the app's open window
```

- `ve du` is the same as `ve top`. Under a Query it ranks by Filtered Size.
- `top` prints `<bytes>\t<path>`.
- `--index FILE` reads that saved Index file instead of asking the app.
- `ve mcp` and `ve proposals` are described in [Agents](agents.md).
- `ve ui` is described [below](#driving-the-window).

The Query is the same [language](query-language.md) as the app's. Quote it for your shell, or put `--` before words that start with `-`.

## Examples

```sh
ve find ext:iso size:>1gb          # large disk images
ve top -n 20 --path ~/Projects     # the 20 largest folders under Projects
ve top --files type:video          # the largest videos
ve export dm:>=2025-01 > recent.csv
```

## Driving the window

`ve ui` runs a command in the running app's open window, as its rail, keys and buttons do, so a script, an agent or a test can drive the window without clicking screen coordinates. The window's own controls and `ve ui` go through one list of commands; `ve ui commands` prints it with the arguments:

| Command | What the window does |
| --- | --- |
| `open PAGE` | opens a page: `overview` (Ctrl+1), `browse` (Ctrl+2), `cleaner`, `duplicates`, `performance`, `network`, `apps`, `work` (Ctrl+3), `settings`; Cmd instead of Ctrl on macOS |
| `query [TEXT]...` | sets the Query, as typing it and pressing Enter does; no text clears it |
| `select entry PATH` | shows the Entry in Browse and in the Inspector |
| `select location NAME` | opens Work with the Location (by name, mount path or identity) in the Inspector |
| `select task ID` | opens Work with the Task in the Inspector |
| `select process PID` | opens Performance with the process in the Inspector |
| `moment live`, `moment SECONDS`, `moment TIME` | moves the Moment: Live, Unix seconds, or an RFC 3339 time such as `2026-11-14T09:30:00+01:00` |
| `status` | prints the window's state as JSON |

```sh
ve ui open browse
ve ui query 'ext:pdf size:>10mb'
ve ui select entry ~/Documents/report.pdf
ve ui status
```

`status` prints the page, the Query, what the Inspector shows (`selection`: `kind`, `id` and `name`, or `null`), how many Entries the Browse list selects, the Moment (`"live"` or Unix seconds), the titles of open dialogs, and the problems the status strip shows:

```json
{
  "page": "browse",
  "query": "ext:pdf size:>10mb",
  "selection": { "kind": "Entry", "id": "/home/me/Documents/report.pdf", "name": "report.pdf" },
  "selected_entries": 0,
  "moment": "live",
  "dialogs": [],
  "errors": []
}
```

The other commands print nothing. A command fails, with exit code 2 and the reason on stderr, when the app is not running, when it runs only in the tray with no window open, or when what it names is not there (a path not in the Index, a Task or process that does not exist). No command changes data: Clean, Trash, Empty Trash, Forget and Sync are not commands.

## Output and exit codes

Last Synced goes to stderr, so pipes stay clean. So does `ve: the app is not running; reading the saved Index file` when `ve` falls back to the file.

| Exit code | Meaning |
| --- | --- |
| 0 | something was printed (`find`, `top`, `export`), or the `ve ui` command ran |
| 1 | no match |
| 2 | a bad argument or Query, an unreadable Index, or a `ve ui` command that failed |

## The app's socket

While it runs, the app listens on `$XDG_RUNTIME_DIR/view-everything/engine.sock` (a per-user folder in the temporary folder where there is no `XDG_RUNTIME_DIR`). The folder is open to your account only, so other users on the machine cannot read your Index through it; the app refuses a folder that is not. `VE_SOCKET` moves the socket, into a folder that is yours alone or does not exist yet. On Windows it is a named pipe, `\\.\pipe\view-everything-<your user's SID>-engine`, that only your account can open and that refuses connections from other machines; `VE_SOCKET` names a different pipe. A request line longer than 1 MiB is refused, and a client gives up on an app that does not answer its handshake within 5 seconds (`ve` then reads the file).

Asking the app, `dupe:` and `is:duplicate` use the Duplicates it has found so far, `is:cleanable` what the Cleaner last found, and `is:offline` the Volumes mounted now. Reading the file, `dupe:`, `is:duplicate` and `is:cleanable` find nothing, and `is:offline` is a bad Query: the file does not know which Volumes are mounted.

Launching the app a second time uses the same socket: the running app shows its window and the new launch exits.

### Protocol

Newline-delimited JSON, one message per line. The client opens with `{"version": 1}`; the app answers `{"version": 1, "engine": "view-everything 0.3.0"}`, or refuses another version with `{"error": "...", "expected": 1}` and closes. Then each request is `{"id": 1, "method": "...", "params": ...}`, and every reply carries its `id`: one `{"id", "result"}`, a stream of `{"id", "item"}` lines ending with `{"id", "end"}`, or `{"id", "error"}`.

| Method | Params | Replies |
| --- | --- | --- |
| `echo` | anything | `result`: the params |
| `show` | none | shows the window; `result`: `null` |
| `launcher` | none | opens the [Launcher](launcher.md), or closes it when open; `result`: `null` |
| `ui` | `command`, `args` (strings, as `ve ui` takes them) | runs the command in the open window; `result`: the window's status, as `ve ui status` prints it; with no window open, an `error` |
| `launch.match` | `text` | the Launcher's matches: at most 50 `item`s (`kind` (`file` or `folder`), `name`, `path`, `offline`, `remote`), best first; blank text matches nothing; `end`: `count` |
| `search` | `query`, `path` (absolute), `select` (`matches`, `largest_folders`, `largest_files`), `limit` | one `item` per Entry (`path`, `name`, `is_dir`, `logical_size`, `on_disk_size`, `modified_ns` (`null` when unknown), `category`, `owner`, `owner_kind`); `end`: `count`, `last_synced` |
| `tasks` | `follow` (bool) | one `item` per running Task (`task`, `kind`, `label`, `done`, `total`, `unit`); following, then one per change, and one with `outcome` when a Task finishes, until none runs; `end`: `{}` |
| `agents.pending` | none | `result`: the agents' approval requests (`code`, `agent`, `module`, `kind` (`agent` to read, `agent_proposals` to propose), `requested_at`, `expires_at`) |
| `agents.approve` | `code` | `result`: `agent`, `module`, `kind`, `granted_at`; an unknown or expired code is an `error` |
| `files` | `agent` (`name`, `key`), `tool`, `arguments` | `result`: `{"answer": ...}` or `{"refusal": ...}`, as the [agent tools](agents.md#tools) answer |
| `propose` | `agent` (`name`, `key`), `tool`, `arguments` | the same, for the [Proposal tools](agents.md#proposals) |
| `proposals.list` | none | `result`: every Proposal kept, newest first (`id`, `agent`, `change`, `reason`, `submitted_at`, `lapses_at`, `status`, `answered_at`, `rows`, `outcome`) |
| `proposals.check` | `id` | `result`: `proposal`, and its rows checked against the Index now: `keep` and `dropped` (`path`, `why`); a Proposal that is not pending is an `error` |
| `proposals.apply` | `id`, `paths` (the rows you confirmed) | checks again, moves the confirmed rows still as proposed to the Trash, and once that Task is done `result`: the applied Proposal with its `outcome` (`trashed`, `dropped`, `failed`, `left_out`) |
| `proposals.dismiss` | `id` | `result`: the dismissed Proposal |

```sh
printf '{"version":1}\n{"id":1,"method":"search","params":{"query":"ext:iso","limit":3}}\n' \
  | socat - UNIX-CONNECT:$XDG_RUNTIME_DIR/view-everything/engine.sock
```
