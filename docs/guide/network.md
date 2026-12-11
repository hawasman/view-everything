# Network

The Network Module shows what each network interface is receiving and sending, what each Program moves with each Destination, and which connections are open and which process holds each, now or at any second of the last hour. It is read-only and needs no permissions; complete Traffic (UDP and every user's processes) is an opt-in helper. Linux only for now; on other platforms nothing is recorded and the Module does not appear.

## The Network page

**Network** appears in the rail, under Performance → System, once a sample has a network reading, about two seconds after the window opens. It shows the second the Moment points at:

- **Receiving** and **Sending**: the sum over every interface, in bytes per second.
- **Received, last hour** and **Sent, last hour**: what every interface moved in the recorded seconds of the hour up to the Moment, and the interface that moved the most; "—" while no second of it had a known count.
- **Interfaces**: one row per interface (`eth0`, `wlp3s0`, `tun0`…) with its receive and send rates that second and its totals for the hour. Loopback (`lo`) is left out: it is no link.

An interface that goes away (a VPN that disconnects, a USB tether unplugged) keeps its row for the rest of the hour, marked "gone" with the last second it was seen (at a past Moment, "not there at this Moment"); scrub back to see its rates then. A new interface shows "—" for its first second, since a rate needs two readings; so does a counter that went back (the interface was reset), and the hour's totals leave those seconds out. A counter of a 32-bit kernel that wraps past its limit is still read as the bytes moved.

## Traffic per Program

**Traffic per Program** lists each Program moving bytes: what it receives and sends per second at the Moment, and what it moved in the last hour; the most bytes first. A Program is what a Process runs, known by its executable, so every Process of one program (a browser's many) counts as one. Where the executable lies under an Owner root it is shown under its Owner (`Steam › steamwebhelper`); otherwise by its path. Under it, Traffic is split per **Destination**: the remote address each Program talks to, with its reverse-DNS name once looked up (in the background, only for the rows shown; where none is found, the address).

Without administrator rights, its title carries the line **TCP only, your processes**: UDP, other users' processes (and the system's) and connections too short to be seen between two readings are not counted.

- The kernel counts each TCP connection's bytes, received and sent (acknowledged by the other end), and tells any user, the way `ss -ti` shows them. Every two seconds, with the connections, the app reads those counts and finds which of your processes holds each connection, and the executable it runs; a Program's rate is what its connections moved since the reading before, over the seconds between.
- A connection that closes counts no more; it never makes a rate go back. A new one counts every byte it moved since it opened. A connection handed to another process (a server passing it to a worker) counts for the Program holding it now, from then on.
- A process that cannot be read, or that ended between the two readings, counts for no one.
- A connection to the machine itself (loopback, `127.0.0.1` or `::1`, or the machine's own address at both ends) is no network traffic and is left out, as `lo` is left out of the interfaces.
- Live lists every Program holding a TCP connection, idle ones too; each past second keeps the 200 Program and Destination pairs that moved the most bytes then, so scrubbing the Timeline dock to a past Moment shows that second's Traffic, with the rates of the two-second reading it falls in.
- Totals over a stretch older than the last hour come from the per-minute record (30 days, see [The Timeline](#the-timeline)), which keeps each minute's 20 Program and Destination pairs that moved the most; what the others moved is summed as "other".

### Complete Traffic: the `ve-nettrace` helper (Linux)

Counting UDP and every user's processes needs root, so it is opt-in: Network's one button, **Show traffic per app (needs administrator)**, explains what it starts and then starts a small helper, `ve-nettrace`, with `pkexec` (one password prompt). Nothing prompts when the page opens.

- It counts with eBPF: the kernel tells it how many bytes each process sends and receives, over TCP and UDP, and to which address; it reads no contents. It needs Linux 5.8 or later with BTF (most distributions' kernels).
- It runs only while the app runs, and stops when the app does.
- It is recorded as the **Traffic helper** Permission; revoking it in **Settings → Permissions** stops the helper, and Traffic is TCP only again. If you deny the password prompt, the Permission is not kept and the app says so.
- It is installed by the AUR package in `/usr/libexec/view-everything/`. It cannot work from the AppImage, because root cannot read inside it.

### Destination names: what the Program asked for (Linux, systemd-resolved)

A Destination is named by its reverse-DNS (PTR) name, which is often a hosting provider's machine name rather than the site. Where `systemd-resolved` is the system's resolver (`/etc/resolv.conf` names `127.0.0.53`), granting its query monitor once, in the same flow as the administrator button, names each Destination by the name a Program asked DNS for instead: `example.com` rather than `a23-45-67-89.deploy.example.net`.

- The app runs `resolvectl monitor` while the app runs; systemd-resolved asks through polkit whether you allow it. It sees every DNS answer the resolver gives, and remembers which name was answered with which address, and when; a Destination at a Moment takes the name last answered for its address up to then.
- It is recorded as the **Requested names monitor** Permission (on `systemd-resolved`); revoking it in **Settings → Permissions** stops the monitor and forgets the names, and Destinations show reverse-DNS names again.
- Nothing prompts when the page opens. Without systemd-resolved, or without the Permission, reverse-DNS names stay. There is no location lookup (GeoIP).

## Connections

**Connections** lists every open TCP and UDP socket, IPv4 and IPv6: protocol, local and remote address, state and the process holding it, with its PID. Open conversations come first, then ones opening and closing, then listening ports and UDP sockets waiting for anyone ("open"), then closed ones the kernel is finishing ("time wait").

- A socket held by a process the app cannot read (another user's, or the system's) says **unknown**: it belongs to some process, the app is just not allowed to see which. A closed connection the kernel is finishing belongs to no process and says **none, closed**.
- A listening port or an unconnected UDP socket has no remote end: its Remote reads "none".
- Click a connection to open its process in the Inspector (command line, user, start time, parent, CPU time); **Show on Performance** there opens Performance → System with that process selected in the table. Its row stays in view as the table re-sorts, until you scroll the table yourself.
- The list shows about a dozen rows at a time and scrolls; only the rows in view are drawn, so thousands of connections cost no more than a few.

The Overview's "Talking on the network" answer counts the distinct connections the hour's kept seconds hold and names the Program that moved the most bytes in the hour. Where Traffic cannot be read it names the process holding the most open connections with a remote end now; clicking it then opens Network with that process inspected and its first connection at the top of the list.

Connections are read every two seconds, with the process table. Live lists every one; each past second keeps the 200 most worth keeping by state (open conversations first): a UDP socket's bytes, and those of other users' connections, cannot be read without administrator rights, so bytes cannot rank them all.

## The Timeline

Network is recorded with Performance, in the same samples: once a second, kept for the last hour, and boiled down per minute for 30 days, on disk beside the Index ([When it records](performance.md#when-it-records), [ADR-0019](../adr/0019-timeline-storage-format-and-retention.md)). On the Network page the **Timeline dock** shows that hour as bars of the busiest second in each column, received plus sent, scaled to the hour's peak (the caption gives it). Press or drag on it to move the **Moment** there; **Back to Live** returns. Seconds with no sample are gaps, drawn blank.

It reads `/proc/net/dev` once a second, alongside the Performance counters, and `/proc/net/tcp`, `tcp6`, `udp` and `udp6` every two seconds, with each TCP socket's byte counts from the kernel's socket diagnostics (`sock_diag`, as `ss -ti` does); it finds each socket's process, and the executable it runs, through the `/proc/<pid>` of your own processes only. With the Traffic helper running, Traffic comes from its counts instead.

### Marks

The per-minute record marks three things, for the Network page's Timeline to show and for the Overview:

- **Spike**: a minute whose Traffic received or sent is above the 99th percentile of the minutes of the past 7 days and at least 10 MB, so a quiet machine is never marked. Consecutive marked minutes are one spike, named by the Program that moved the most in it and that Program's top Destination.
- **New Program**: a Program's first Traffic ever recorded (within the 30 days kept).
- **New Destination**: a Destination a Program never reached before; a new Program's Destinations are not marked again.

A minute is marked once it is rolled up, at its end. Marks raise no notification. The Overview's "Talking on the network" answer ends with the latest spike of the last 24 hours, e.g. "14:02–14:09: Steam received 3.1 GB from cdn.steamstatic.com".
