# Complete per-Program Traffic through an eBPF helper

Without privileges, Traffic (CONTEXT.md) can only be TCP, and only the user's own Processes. The kernel tells any user each TCP socket's byte counts through `sock_diag`, but not a UDP socket's, and another user's socket cannot be traced to a Process without reading that user's `/proc/<pid>/fd`. Network says so on its one line, "TCP only, your processes". Complete Traffic, meaning every protocol and every user's Processes per Program and Destination, needs root. On Linux it comes from an opt-in helper, `ve-nettrace`, built on the `ve-fanotify` pattern (ADR-0009). Other platforms stay without Traffic.

## Decision

- **eBPF, loaded with `aya`.** The helper attaches small programs to the kernel's own send and receive functions and counts bytes per process (the thread group's PID), protocol and remote address in one hash map. It reads that map once a second.
  - **TCP:** `fentry/tcp_sendmsg` (the size asked to send) and `fexit/tcp_recvmsg` (the bytes copied out).
  - **UDP:** `fentry/udp_sendmsg` and `udpv6_sendmsg`, plus `fentry/skb_consume_udp` (the bytes `udp_recvmsg` copied out of one datagram, with the sender read from its IP header).
  - **Address:** a connected socket's remote end is its address; an unconnected UDP socket's is the address the sender named.
  - **Left out:** loopback, and a socket with its own address at both ends, are left out, as without the helper. No payload is read.
- **Arguments read from fentry/fexit's array, not registers.** fentry/fexit programs read their arguments from an array instead of the architecture's registers. Their kernel types are declared in the C source with `preserve_access_index`, and `aya` relocates each field offset against the running kernel's BTF (CO-RE). One object therefore runs on every architecture and on every kernel from 5.8 with BTF. `tcp_recvmsg` lost an argument in 5.19 (and in some distributions' older kernels), which moves its return value. The object carries both variants. The loader tries the six-argument one first, which the verifier refuses on a five-argument kernel, so each kernel gets the one that fits without the loader parsing version numbers.
- **The program is C, built by clang; the object is committed.** `crates/ve-nettrace/bpf/nettrace.bpf.c` is built by `bpf/build.sh` (`clang -O2 -g -target bpf`, no headers), and `nettrace.bpf.o` is committed next to it. The helper embeds it with `include_bytes`.
  - **Why not Rust for the kernel half:** `aya-ebpf` would need nightly Rust and `bpf-linker`. Neither is in this workspace's toolchain or in CI, and both are heavy for under 300 lines.
  - **What the build needs:** building the helper needs no BPF toolchain, and `aya` is a dependency only for `target_os = "linux"`. So `cargo build` passes on Windows, on macOS and on a Linux box without clang or bpf tools.
  - **Rebuilding:** only a change to the C file needs a rebuild. A test parses the committed object with `aya-obj` and checks its programs and map, so an object out of step with the loader fails CI.
  - **Licence:** the object's licence is "Dual MIT/GPL", because `bpf_probe_read_kernel` is a GPL-only helper.
- **Started by pkexec, reporting on its stdout.** The helper starts only behind Network's one button, "Show traffic per app (needs administrator)", after its explanation. Nothing prompts when the page opens (PRD §5.5).
  - **Reporting:** like `ve-fanotify`, it writes NUL-terminated records to the pipe pkexec gives the engine: `!ready`, then `flow\t<pid>\t<tcp|udp>\t<address>\t<received>\t<sent>\t<program>`. Each record carries what moved since the last round, and the program is the executable root can read.
  - **Why the pipe and not the engine socket:** the engine's local socket (ADR-0016) would need a new method and a one-time token, so the engine could tell its own root helper from any other root process. The pipe is already private to the two of them.
  - **Stopping:** the helper takes no input. It exits at the end of stdin, which is how the engine stops it (it is root's, so it cannot be killed), and exits when its parent dies. It sets no-new-privileges.
  - **Recording:** while it counts, the recorder takes its counts every two seconds instead of the TCP-only reading. That Traffic is marked complete and the line goes away.
- **A Permission.** "Traffic helper" (`net_trace`, subject `ve-nettrace`) is listed and revocable through the engine's permissions module.
  - **Revoking** it, from any client, stops the helper by closing its stdin. Traffic is TCP only again at once.
  - **Refused authentication:** a refused prompt (pkexec exit 126 or 127) forgets the Permission, as for the Live updates helper.
  - **Settings:** its Settings UI comes with the Settings page (#103).
- **Testable without a kernel.** `ve-nettrace --fake <fixture>` replays recorded snapshots of the map through the same code that tells what moved and writes the records. The engine's tests drive a fake helper over the same protocol. CI cannot load eBPF, so the live kernel check is its own ticket for a person on a real kernel (#133).

## Rejected: conntrack accounting

With `nf_conntrack_acct` on, netfilter's connection tracking counts bytes and packets per flow, for every protocol and every user, and `conntrack -L` (netlink) lists them.

- **It does not say which process a flow belongs to.** Mapping a flow to a Process means matching its addresses and ports against `sock_diag`, for every user's sockets, which needs root anyway. A short UDP exchange is gone before the next listing, and its bytes with it.
- **It is a machine-wide setting the app would have to switch on.** Accounting is off by default, so the app would have to turn `net.netfilter.nf_conntrack_acct` on for the whole system.
- **It depends on conntrack being loaded at all.** A machine without a stateful firewall does not load conntrack.
- **What it sees is shaped by the firewall.** NAT and container namespaces rewrite the tuples, and traffic the firewall marks `notrack` is not counted.
- **It saves nothing.** It needs root (`CAP_NET_ADMIN`) as well, so it spares no prompt, and it answers "per flow", not "per Program".

Packet capture (libpcap, as nethogs does) was also set aside. It copies every packet's headers to user space and still has to map them to Processes through `/proc`, at a CPU cost the tray process should not have.

## Consequences

- It needs Linux 5.8 or later with BTF (`/sys/kernel/btf/vmlinux`). Without it the helper ends with a reason ("This kernel cannot run the Traffic helper") and Traffic stays TCP only.
- TCP sent bytes are what was asked to send, not what the other end acknowledged, so they can differ slightly from the TCP-only reading. `sendfile` and `splice` are not counted.
- The map keeps a process's counts until it ends. The helper drops the keys of ended processes once a second, so the map's 16 384 entries are enough for any desktop. A count that finds the map full is dropped.
- Packaging installs `/usr/libexec/view-everything/ve-nettrace` and a polkit action naming that path, as for `ve-fanotify`. Like `ve-fanotify`, it cannot run from the AppImage.
