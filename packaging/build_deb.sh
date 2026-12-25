#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
version=1.1.4
export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-0}

command -v cargo >/dev/null 2>&1 || {
    echo "Missing build dependency: cargo (install Rust from https://rustup.rs)" >&2
    exit 1
}
arch=$(dpkg --print-architecture)
case "$arch" in
    amd64)
        # Baseline CPU (x86-64 v1): the target machines include 2010-era
        # Pentium laptops with no AVX; never let the build host's CPU leak in.
        export RUSTFLAGS="${RUSTFLAGS:-} -C target-cpu=x86-64"
        elf_grep='x86-64' ;;
    arm64)
        # Raspberry Pi 3/4/5 baseline; never let the build host's CPU leak in.
        export RUSTFLAGS="${RUSTFLAGS:-} -C target-cpu=generic"
        elf_grep='ARM aarch64' ;;
    *) echo "Unsupported deb architecture: $arch" >&2; exit 1 ;;
esac
(cd "$root" && cargo build --release --locked)
# Regression gate: v1.1.0 required GLIBC_2.43 (built on ubuntu-latest)
# and the loader killed it before main() on Linux Mint (glibc 2.39).
chmod +x "$root/packaging/check_glibc.sh" "$root/packaging/pacify-launcher.sh"
"$root/packaging/check_glibc.sh" "$root/target/release/pacify" 2.35
file "$root/target/release/pacify"
file "$root/target/release/pacify" | grep -q "$elf_grep" || { echo "wrong ELF arch for $arch" >&2; exit 1; }

stage=$(mktemp -d "${TMPDIR:-/tmp}/pacify-deb.XXXXXX")
trap 'rm -rf "$stage"' EXIT HUP INT TERM

install -d "$stage/DEBIAN" "$stage/usr/bin"
install -d "$stage/usr/share/applications" "$stage/usr/share/icons/hicolor/scalable/apps"
sed -e "s/^Version:.*/Version: $version/" -e "s/^Architecture:.*/Architecture: $arch/" "$root/packaging/debian/control" > "$stage/DEBIAN/control"
install -m 0644 "$root/packaging/pacify.desktop" "$stage/usr/share/applications/pacify.desktop"
install -m 0644 "$root/packaging/pacify.svg" "$stage/usr/share/icons/hicolor/scalable/apps/pacify.svg"
install -m 0755 "$root/target/release/pacify" "$stage/usr/bin/pacify-bin"
install -m 0755 "$root/packaging/pacify-launcher.sh" "$stage/usr/bin/pacify"
mkdir -p "$root/dist"
dpkg-deb --build --root-owner-group "$stage" "$root/dist/pacify_${version}_${arch}.deb"
dpkg-deb -f "$root/dist/pacify_${version}_${arch}.deb" Package Version Architecture Depends
printf 'Built %s\n' "$root/dist/pacify_${version}_${arch}.deb"
