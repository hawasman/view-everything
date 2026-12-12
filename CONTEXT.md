# view-everything

One place to see and manage everything about your device: its files, apps, network and performance, and a global search. Files is the first Module: finding files by name and finding what is consuming disk space, built on one shared record of every file on the user's disks and remote storage, with a WizTree-grade GUI that is easier to read and use than existing tools.

## Language

**Module**:
A top-level area of the app with its own pages, such as Files. Later Modules cover apps, network, performance and global search.
_Avoid_: tool, feature, plugin, section

### The Index

**Index**:
The app's persistent record of every Entry in every Location. Both Search and the Size Map read the same Index.
_Avoid_: database, cache, catalog

**Entry**:
One file or folder in the Index, with its name, parent folder, Logical Size, On-disk Size and modification time and, where the platform or Remote reports it, creation time.
_Avoid_: node, item, record, file (when folders are included)

**Location**:
Anything whose Entries are in the Index: a Volume or a Remote.
_Avoid_: source, root, storage

**Volume**:
One mounted filesystem, local or a mounted network share. A Volume is the unit you choose to index; indexing never crosses into another Volume. A Volume is recognised by the filesystem itself, so it stays the same Volume when mounted at a different path.
_Avoid_: drive, disk, partition, mount (use Volume even on Linux and macOS)

**Indexed Volume**:
A Volume the user has included in the Index. Local fixed Volumes are included by default; removable Volumes and mounted network shares only on request. Pseudo-filesystems are never included.
_Avoid_: scanned drive, root

**Offline Volume**:
An Indexed Volume that is not currently mounted. Its Entries stay in the Index and can be searched and sized, but not changed.
_Avoid_: missing drive, disconnected, unplugged

**Remote**:
Storage reached over a network protocol (S3, FTP, WebDAV, Azure Blob, SFTP or SSH) without mounting it. Remotes are read-only: the app never changes or removes their Entries, and they have no Trash. A Remote may carry a name the user gave it, shown in place of its address.
_Avoid_: cloud, network drive, server, share

**Last Synced**:
When a Location was last brought fully up to date. The app's overall Last Synced is that of its least recently synced Location.
_Avoid_: last updated, last scan, last refresh

**Catch-up**:
Bringing a Location up to date with changes made while the app was not running, done at launch for Locations whose Last Synced is stale. On macOS a Volume with a saved event id is caught up by replaying the changes since it instead of a re-walk.
_Avoid_: rescan, resync, refresh

**Sync**:
One full re-walk that brings a Location, or one folder in it, up to date. A Sync of a whole Location resets its Last Synced. The user starts one with Sync now; Catch-up and the periodic Sync run on their own.
_Avoid_: rescan, reindex, refresh, resync

**Task**:
One piece of work the app does in the background: a Sync, a Catch-up, a Duplicate search, a Cleaner search, a Clean, a Trash, an Empty Trash or a Compare. Each records who started it. A Task the app started on its own runs at the operating system's background priority and is Paused while the machine is busy; a Task the user started runs at full speed and never is.
_Avoid_: job, operation, process, activity

**Paused**:
The state of a Task the app started on its own while the machine is busy: after about 30 s of heavy CPU or memory load (read from the Performance samples; GPU load does not count) it stops reading the disk and keeps its progress, and it resumes after about 2 quiet minutes. The app says "Paused: the machine is busy" with **Run anyway**, which resumes it at once and for good. A Task the user started is never Paused.
_Avoid_: throttled, suspended, waiting

**Live updates**:
Following changes to a local Volume while the app runs, from FSEvents on macOS or the opt-in `fanotify` helper on Linux, instead of waiting for a re-walk. On macOS the same source also provides Catch-up, by replaying the changes since the last saved event id.
_Avoid_: watching, monitoring, real-time sync

**Snapshot**:
The Folder Size of every folder in the Index at one moment, kept so two moments can be compared.
_Avoid_: scan history, backup, version

**Timeline**:
Measurements recorded over time (performance, network), browsable by moment; a moment with no sample is a gap.
_Avoid_: history, recording, log

**Compare with**:
Browse's reading of the Moment: the Snapshot nearest the Moment's day (none while Live). Clicking a Snapshot tick on the Timeline dock moves the Moment to that day. The tree then gains a **Change** column: each folder's On-disk Size now minus its Size in the Snapshot, `new` for a folder the Snapshot lacked, and a muted `(removed)` row under the parent of a folder it had that is gone. Back to Live ends it.

### Size

**Logical Size**:
An Entry's content length in bytes, as reported by the filesystem.
_Avoid_: file size, apparent size

**On-disk Size**:
The storage actually allocated to an Entry; this is the default sort order. A hard-linked file counts once per Index, no matter how many links point to it. Where a Remote cannot report allocation, it equals Logical Size.
_Avoid_: allocated size, size on disk, real size

**Unindexed Space**:
Space a Volume reports as used that no Entry accounts for: unreadable folders, filesystem metadata, snapshots.
_Avoid_: missing space, other, overhead

**Folder Size**:
The total of a folder's descendant Entries, in either size measure, with each hard-linked file counted once.
_Avoid_: directory size, total

**Filtered Size**:
The total of a folder's descendant files that count under the current Query: files that match it, and files inside a matching folder unless a stand-alone negated term excludes them. Each hard-linked file is counted once. With an empty Query it equals Folder Size.
_Avoid_: matched size, partial size

**Category**:
A coarse file kind (Video, Image, Audio, Archive, Code, Document, Executable, Other) derived from an Entry's extension; it sets treemap colour and the `type:` filter.
_Avoid_: file type, kind, group

**Duplicate**:
A file on a Volume whose content is identical to another file's, confirmed by hash. Hard links to one file are not Duplicates.
_Avoid_: copy, twin, same file

**Duplicate Exclusions**:
A Query naming Entries that the search for Duplicates treats as absent, because they are copies by design: dependency, build-output, version-control and package-cache folders.
_Avoid_: ignore list, duplicate filter

**Owner**:
The program, game, package or project that a folder belongs to, such as a Steam game, the operating system or a code project. An Owner is found at one folder, its Owner root, and every Entry below it has that Owner unless a nearer Owner root sits in between; an Entry has at most one Owner.
_Avoid_: app, vendor, source

**Owner kind**:
Which sort of thing an Owner is: System (the operating system and what its package manager installed), Program (an application the user installed), Game (installed by a game launcher) or Project (a code project, recognised by its marker files). Entries under no Owner root have no Owner.
_Avoid_: owner type, owner category

**Owner root**:
The folder where an Owner was found: the game's install folder, the application's folder or the folder holding a project's marker files.
_Avoid_: owner folder, install dir

### Views

**Overview**:
The home view: three answers first, most severe first (what is filling the disk, what is slowing the machine, what is talking on the network), then what is indexed, what is in the Trash and when the Index was last synced, the Locations, the Categories, the largest and the most recently modified files.
_Avoid_: dashboard, home, summary

**Browse**:
The Files page for digging into Entries: the tree and flat lists, the Treemap and the Category breakdown, all following the Query. "Explorer" names the same page in older text.
_Avoid_: browser, main view, file view

**Rail**:
The column of Modules and their pages at the left of the window, with the Work block (Tasks, Locations) and Settings at its foot.
_Avoid_: sidebar, menu

**Inspector**:
The pane at the right that shows whatever is selected (an Entry, a Location, a Task, a group of Duplicates, an installed program) with its facts and the actions it allows. It follows the selection; Esc clears it.
_Avoid_: details pane, properties, selection panel

**Apps**:
The page listing the installed programs (system packages, Flatpaks, Steam games, programs under `/opt`) with each one's On-disk Size: the Folder Size of its Owner roots, or "—" when none of them is indexed; and, on its Startup tab, the startup items. Shown in the rail once any program or startup item is known.
_Avoid_: programs page, software list

**Startup item**:
Something that starts when the user logs in: an XDG autostart entry or a systemd user unit enabled in the default target, with what it runs and the file that defines it. A user's entry hides the system one of the same name.
_Avoid_: login item, autorun, startup app

**Timeline dock**:
The strip at the foot of the window that holds the Moment and lets the user scrub each Module's Timeline or Snapshots.

**Moment**:
The one point in time the whole window shows: Live, or a chosen time. Each Module reads it its own way — Files shows the nearest Snapshot, Performance and Network the sample taken then.
_Avoid_: date, time cursor, position

**Span**:
A stretch of time chosen by dragging across the Timeline dock or Network's graph, or by clicking a spike mark (the Span becomes that spike). Network totals Traffic per Program and Destination over it; without a Span, Network reads the Moment. Back to Live clears it; other Modules ignore it.
_Avoid_: range, window, interval, selection (for this)

**Process**:
A program running on the machine, as Performance lists it: known by its PID and its start time together, so a PID the system reuses names another Process. Not a Task, which is the app's own background work.
_Avoid_: task, job (for these)

**Program**:
What a Process runs, known by its executable and shown under the executable's Owner where it has one, so every Process of one program counts as one Program. Network reports traffic per Program.
_Avoid_: app (in Network), application, executable (in the UI)

**Connection**:
An open TCP or UDP socket, as Network lists it: protocol, local and remote address, state, and the Process holding it, or "unknown" when that Process cannot be read. Not a Location, Remote or Volume, which are where files are.
_Avoid_: socket (in the UI), link, session

**Traffic**:
The bytes a Program receives and sends, per Destination, per second at a Moment or in total over a Span, as Network lists it. Without the administrator Permission it covers TCP only and only the user's own Processes; with it, every protocol and every user.
_Avoid_: bandwidth, usage, per-app traffic (for this)

**Destination**:
The remote end a Program's Connections reach: its address and, where known, the name the Program asked DNS for, else the address's reverse-DNS name.
_Avoid_: host, server, endpoint, remote (a Remote is storage)

**Launcher**:
The window the global hotkey (or the tray menu) opens anywhere on the desktop, with or without the main window: a single line that finds Entries and installed programs by name, keyboard only. Not the Query box, which is the Files Module's search.
_Avoid_: search (for this), spotlight, palette

**Work block**:
The foot of the rail, one button: running Tasks with the first one's progress, and the Locations' state. It opens the Work page: every Task and every Location, each opening in the Inspector.

**Query**:
The search expression that selects which Entries count. Every panel in the Explorer (tree, flat list, Treemap, Category breakdown) shows only matching Entries; an empty Query matches everything.
_Avoid_: search, filter, find

**Saved Query**:
A Query kept under a name in the settings, to apply again from the Explorer. Saving under an existing name (ignoring case) replaces that Query.

**Treemap**:
The panel that draws Filtered Sizes as nested rectangles coloured by Category. It draws the deepest folder that holds everything the Query shows; when that spans several Locations, or the Query is empty, it draws the whole Index with one tile per Location (an Offline Volume's tile is marked offline). Zooming into a folder (on the Treemap or in a list) adds that folder to the Query, so the tree and flat list follow and the Query can still be refined. Folders down to the chosen **Depth** carry a header with their name and size.
_Avoid_: size map, block view

**Permission**:
An approval the user granted for something beyond the app's core features, such as an elevated helper, the background service, start at login or an agent's access to a Module. Every Permission can be revoked.
_Avoid_: consent, grant, access right

**Agent**:
A program the user runs that talks to the app over MCP (`ve mcp serve`), such as Claude or an IDE assistant. An agent is its client name plus a key issued on first contact; it reads a Module, or makes Proposals in it, only under a Permission for that, which the user grants by approving the agent's 4-character code. Agents read and propose; only a person applies a change.
_Avoid_: client, bot, assistant (unqualified)

**Proposal**:
A list an agent submits for the user to apply or dismiss: a Cleanup Plan of Cleanables the Cleaner already found, or a list of Entries on local Volumes to Trash. A Proposal changes nothing by itself and lapses if left unanswered.
_Avoid_: request, suggestion, plan (unqualified)

### Changes

**Trash**:
Moving Entries to the operating system's trash, where they can be restored. Trashed bytes still occupy the Volume.
_Avoid_: delete, remove (unqualified)

**Empty Trash**:
Permanently removing everything in the operating system's trash. One of the app's two permanent changes, with Clean.
_Avoid_: purge, permanent delete

### Cleaning

**Cleaner**:
The view for reclaiming space from files that can be regenerated or discarded: temporary files, caches and build artefacts.
_Avoid_: cleanup window, optimizer

**Cleanup Rule**:
A Query, the project markers that must be present (or a location the Query names), and how to remove what matches: either the matched paths themselves or a tool's own command. Each rule files its Cleanables under Temporary Files, Caches or Build Artefacts, which decides the age limit for pre-ticking. Built-in and user-written rules are the same kind of thing.
_Avoid_: action, preset, Category

**Cleanable**:
One thing a Cleanup Rule found, such as a project's build-artefact folder.
_Avoid_: junk, candidate, finding

**Cleanup Plan**:
The reviewed list of Cleanables, with the exact paths and commands that Clean will apply.
_Avoid_: preview, report

**Clean**:
Permanently removing the Cleanables in a Cleanup Plan, bypassing the Trash so the space is actually freed.
_Avoid_: delete, purge, wipe

**Admin only**:
A Cleanable the user does not own, or that holds something they do not own. Clean never touches it; it is listed apart with the exact command that removes it, and removed only by a separate admin step that shows that command first and runs it elevated.

**Show in Browse**:
Opens Browse with the Query scoped to a folder. From the Cleaner, the Cleanable's folder; from the Inspector, the folder holding the Entry (or a group's kept copy), which is then selected among its siblings.
_Avoid_: Show in Explorer
