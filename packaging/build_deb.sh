#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
version=1.0.0
export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-0}

command -v cargo >/dev/null 2>&1 || {
    echo "Missing build dependency: cargo (install Rust from https://rustup.rs)" >&2
    exit 1
}
(cd "$root" && cargo build --release --locked)

stage=$(mktemp -d "${TMPDIR:-/tmp}/pacify-deb.XXXXXX")
trap 'rm -rf "$stage"' EXIT HUP INT TERM

install -d "$stage/DEBIAN" "$stage/usr/bin"
install -d "$stage/usr/share/applications" "$stage/usr/share/icons/hicolor/scalable/apps"
install -m 0644 "$root/packaging/debian/control" "$stage/DEBIAN/control"
install -m 0644 "$root/packaging/pacify.desktop" "$stage/usr/share/applications/pacify.desktop"
install -m 0644 "$root/packaging/pacify.svg" "$stage/usr/share/icons/hicolor/scalable/apps/pacify.svg"
install -m 0755 "$root/target/release/pacify" "$stage/usr/bin/pacify"
mkdir -p "$root/dist"
dpkg-deb --build --root-owner-group "$stage" "$root/dist/pacify_${version}_amd64.deb"
printf 'Built %s\n' "$root/dist/pacify_${version}_amd64.deb"
