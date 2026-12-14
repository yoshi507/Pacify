#!/bin/sh
# Fail if a Linux binary requires a glibc newer than the given ceiling.
#
# Regression guard for v1.1.0: the .deb was built on ubuntu-latest,
# which had drifted to a release whose glibc (2.43) was newer than
# Linux Mint's (2.39), so the loader killed Pacify before main() and
# the window simply never opened. Linux release jobs are pinned to
# ubuntu-22.04 (glibc 2.35); this check makes any future drift a loud
# CI failure instead of a silent no-window bug on users' machines.
#
# Usage: check_glibc.sh <binary> [max-version]   (default max 2.35)
set -eu

bin=${1:?usage: check_glibc.sh <binary> [max-version]}
max=${2:-2.35}

command -v objdump >/dev/null 2>&1 || {
    echo "check_glibc: objdump not found (install binutils)" >&2
    exit 1
}

required=$(objdump -T "$bin" 2>/dev/null \
    | grep -o 'GLIBC_[0-9][0-9.]*' \
    | sed 's/^GLIBC_//' \
    | sort -Vu \
    | tail -n 1)

if [ -z "$required" ]; then
    echo "check_glibc: no GLIBC symbols found in $bin (static binary?)"
    exit 0
fi

# Version comparison via sort -V: the larger of the two sorts last.
largest=$(printf '%s\n%s\n' "$required" "$max" | sort -V | tail -n 1)
if [ "$largest" != "$max" ]; then
    echo "check_glibc: FAIL $bin requires GLIBC_$required, ceiling is GLIBC_$max" >&2
    echo "check_glibc: build on an older pinned runner (ubuntu-22.04 = glibc 2.35), never ubuntu-latest" >&2
    exit 1
fi

echo "check_glibc: OK $bin requires at most GLIBC_$required (ceiling GLIBC_$max)"
