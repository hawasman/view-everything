// SPDX-License-Identifier: MIT OR GPL-2.0
//
// ve-nettrace's kernel half (ADR-0020): counts the bytes every process sends and receives
// over TCP and UDP, per remote address, in one hash map the helper reads once a second. It
// reads no payload: only the byte counts the kernel's own functions are called with, the
// socket's addresses and, for UDP received on an unconnected socket, the IP header's source.
//
// Built with `crates/ve-nettrace/bpf/build.sh` (clang, `-target bpf`); the object it makes,
// nettrace.bpf.o, is committed, so building the helper needs no BPF toolchain. It uses no
// headers: the kernel types it reads are declared below with `preserve_access_index`, and the
// loader (aya) relocates their offsets against the running kernel's BTF (CO-RE), so one object
// runs on every kernel from 5.8 with BTF, on every architecture (fentry/fexit read arguments
// from an array, not from registers).

typedef unsigned char __u8;
typedef unsigned short __u16;
typedef unsigned int __u32;
typedef unsigned long long __u64;
typedef __u32 __be32;

#define SEC(name) __attribute__((section(name), used))
#define INLINE static inline __attribute__((always_inline))
#define __uint(name, val) int(*name)[val]
#define __type(name, val) typeof(val) *name

#define BPF_MAP_TYPE_HASH 1
#define BPF_NOEXIST 1
#define AF_INET 2
#define AF_INET6 10
#define PROTOCOL_TCP 6
#define PROTOCOL_UDP 17

static void *(*bpf_map_lookup_elem)(void *map, const void *key) = (void *)1;
static long (*bpf_map_update_elem)(void *map, const void *key, const void *value, __u64 flags) = (void *)2;
static __u64 (*bpf_get_current_pid_tgid)(void) = (void *)14;
static long (*bpf_probe_read_kernel)(void *dst, __u32 size, const void *unsafe_ptr) = (void *)113;

#define READ(dst, src) bpf_probe_read_kernel(&(dst), sizeof(dst), __builtin_preserve_access_index(&(src)))

struct in6_addr {
	__u8 bytes[16];
};

struct sock_common {
	__be32 skc_daddr;
	__be32 skc_rcv_saddr;
	unsigned short skc_family;
	struct in6_addr skc_v6_daddr;
	struct in6_addr skc_v6_rcv_saddr;
} __attribute__((preserve_access_index));

struct sock {
	struct sock_common __sk_common;
} __attribute__((preserve_access_index));

struct msghdr {
	void *msg_name;
} __attribute__((preserve_access_index));

struct sk_buff {
	unsigned char *head;
	__u16 network_header;
} __attribute__((preserve_access_index));

// The socket addresses a sender names (the kernel's copy of them): fixed by the ABI.
struct sockaddr_in {
	unsigned short sin_family;
	__u16 sin_port;
	__be32 sin_addr;
};

struct sockaddr_in6 {
	unsigned short sin6_family;
	__u16 sin6_port;
	__u32 sin6_flowinfo;
	__u8 sin6_addr[16];
};

// What the helper reads; the same layout as `Key` and `Counts` in src/linux.rs.
struct key {
	__u32 pid;
	__u8 protocol;
	__u8 family;
	__u16 pad;
	__u8 addr[16];
};

struct counts {
	__u64 received;
	__u64 sent;
};

struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 16384);
	__type(key, struct key);
	__type(value, struct counts);
} COUNTS SEC(".maps");

INLINE void count(struct key *k, __u64 received, __u64 sent)
{
	struct counts *c = bpf_map_lookup_elem(&COUNTS, k);
	if (!c) {
		struct counts first = {received, sent};
		if (bpf_map_update_elem(&COUNTS, k, &first, BPF_NOEXIST) == 0)
			return;
		// Another CPU added it meanwhile.
		c = bpf_map_lookup_elem(&COUNTS, k);
		if (!c)
			return;
	}
	__sync_fetch_and_add(&c->received, received);
	__sync_fetch_and_add(&c->sent, sent);
}

INLINE int same16(const __u8 *a, const __u8 *b)
{
	for (int i = 0; i < 16; i++)
		if (a[i] != b[i])
			return 0;
	return 1;
}

INLINE int zero16(const __u8 *a)
{
	for (int i = 0; i < 16; i++)
		if (a[i])
			return 0;
	return 1;
}

// The key of `sk`'s remote end for the current process; non-zero when it has none (unconnected)
// or it is the machine itself (its own address at both ends).
INLINE int sock_key(struct key *k, struct sock *sk, __u8 protocol)
{
	unsigned short family = 0;
	READ(family, sk->__sk_common.skc_family);
	k->pid = bpf_get_current_pid_tgid() >> 32;
	k->protocol = protocol;
	k->pad = 0;
	if (family == AF_INET) {
		__be32 remote = 0, local = 0;
		READ(remote, sk->__sk_common.skc_daddr);
		READ(local, sk->__sk_common.skc_rcv_saddr);
		if (remote == 0 || remote == local)
			return 1;
		k->family = AF_INET;
		__builtin_memset(k->addr, 0, 16);
		__builtin_memcpy(k->addr, &remote, 4);
		return 0;
	}
	if (family == AF_INET6) {
		struct in6_addr remote = {}, local = {};
		READ(remote, sk->__sk_common.skc_v6_daddr);
		READ(local, sk->__sk_common.skc_v6_rcv_saddr);
		if (zero16(remote.bytes) || same16(remote.bytes, local.bytes))
			return 1;
		k->family = AF_INET6;
		__builtin_memcpy(k->addr, remote.bytes, 16);
		return 0;
	}
	return 1;
}

// The address an unconnected UDP socket sends to: the one the sender names.
INLINE int named_key(struct key *k, struct msghdr *msg)
{
	void *name = 0;
	READ(name, msg->msg_name);
	if (!name)
		return 1;
	unsigned short family = 0;
	bpf_probe_read_kernel(&family, sizeof(family), name);
	__builtin_memset(k->addr, 0, 16);
	if (family == AF_INET) {
		struct sockaddr_in to = {};
		bpf_probe_read_kernel(&to, sizeof(to), name);
		k->family = AF_INET;
		__builtin_memcpy(k->addr, &to.sin_addr, 4);
		return to.sin_addr == 0;
	}
	if (family == AF_INET6) {
		struct sockaddr_in6 to = {};
		bpf_probe_read_kernel(&to, sizeof(to), name);
		k->family = AF_INET6;
		__builtin_memcpy(k->addr, to.sin6_addr, 16);
		return zero16(to.sin6_addr);
	}
	return 1;
}

SEC("fentry/tcp_sendmsg")
int ve_tcp_sendmsg(__u64 *ctx)
{
	struct key k = {};
	if (sock_key(&k, (struct sock *)ctx[0], PROTOCOL_TCP) == 0)
		count(&k, 0, ctx[2]);
	return 0;
}

// tcp_recvmsg(sk, msg, len, flags, addr_len) since Linux 5.19: the return value follows the
// five arguments.
SEC("fexit/tcp_recvmsg")
int ve_tcp_recvmsg5(__u64 *ctx)
{
	int copied = (int)ctx[5];
	struct key k = {};
	if (copied > 0 && sock_key(&k, (struct sock *)ctx[0], PROTOCOL_TCP) == 0)
		count(&k, copied, 0);
	return 0;
}

// tcp_recvmsg(sk, msg, len, nonblock, flags, addr_len) before Linux 5.19.
SEC("fexit/tcp_recvmsg")
int ve_tcp_recvmsg6(__u64 *ctx)
{
	int copied = (int)ctx[6];
	struct key k = {};
	if (copied > 0 && sock_key(&k, (struct sock *)ctx[0], PROTOCOL_TCP) == 0)
		count(&k, copied, 0);
	return 0;
}

INLINE void udp_send(__u64 *ctx)
{
	struct key k = {};
	if (sock_key(&k, (struct sock *)ctx[0], PROTOCOL_UDP) != 0 && named_key(&k, (struct msghdr *)ctx[1]) != 0)
		return;
	count(&k, 0, ctx[2]);
}

SEC("fentry/udp_sendmsg")
int ve_udp_sendmsg(__u64 *ctx)
{
	udp_send(ctx);
	return 0;
}

SEC("fentry/udpv6_sendmsg")
int ve_udpv6_sendmsg(__u64 *ctx)
{
	udp_send(ctx);
	return 0;
}

// skb_consume_udp(sk, skb, len): what udp_recvmsg and udpv6_recvmsg copied out of one
// datagram (negative when the reader only peeked). The sender is the IP header's source.
SEC("fentry/skb_consume_udp")
int ve_skb_consume_udp(__u64 *ctx)
{
	int len = (int)ctx[2];
	if (len <= 0)
		return 0;
	struct sk_buff *skb = (struct sk_buff *)ctx[1];
	unsigned char *head = 0;
	__u16 network = 0;
	READ(head, skb->head);
	READ(network, skb->network_header);
	unsigned char *ip = head + network;
	__u8 version = 0;
	bpf_probe_read_kernel(&version, 1, ip);
	struct key k = {};
	k.pid = bpf_get_current_pid_tgid() >> 32;
	k.protocol = PROTOCOL_UDP;
	if (version >> 4 == 4) {
		__be32 source = 0, destination = 0;
		bpf_probe_read_kernel(&source, 4, ip + 12);
		bpf_probe_read_kernel(&destination, 4, ip + 16);
		if (source == destination)
			return 0;
		k.family = AF_INET;
		__builtin_memcpy(k.addr, &source, 4);
	} else if (version >> 4 == 6) {
		__u8 source[16] = {}, destination[16] = {};
		bpf_probe_read_kernel(source, 16, ip + 8);
		bpf_probe_read_kernel(destination, 16, ip + 24);
		if (same16(source, destination))
			return 0;
		k.family = AF_INET6;
		__builtin_memcpy(k.addr, source, 16);
	} else {
		return 0;
	}
	count(&k, len, 0);
	return 0;
}

char LICENSE[] SEC("license") = "Dual MIT/GPL";
