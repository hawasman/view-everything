#!/bin/sh
# Rebuilds nettrace.bpf.o from nettrace.bpf.c (ADR-0020). Needs clang with the BPF target; the
# object is committed, so only a change to the C file needs this. -g keeps the BTF the loader
# relocates field offsets with (CO-RE).
set -eu
cd "$(dirname "$0")"
clang -O2 -g -target bpf -Wall -Werror -c nettrace.bpf.c -o nettrace.bpf.o
# Debug line info is not needed at run time; BTF stays.
llvm-strip -g nettrace.bpf.o 2>/dev/null || true
