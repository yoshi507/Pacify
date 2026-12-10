#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
manifest="$root/packaging/flatpak/com.pacify.Pacify.yml"
command -v flatpak-builder >/dev/null 2>&1 || {
    echo "Missing build dependency: flatpak-builder" >&2
    exit 1
}
command -v flatpak >/dev/null 2>&1 || {
    echo "Missing build dependency: flatpak" >&2
    exit 1
}
command -v cargo >/dev/null 2>&1 || {
    echo "Missing build dependency: cargo (install Rust from https://rustup.rs)" >&2
    exit 1
}
(cd "$root" && cargo build --release --locked)
mkdir -p "$root/dist/flatpak-app"
install -m 0755 "$root/target/release/pacify" "$root/dist/flatpak-app/pacify"
flatpak-builder --force-clean --default-branch=main --repo="$root/dist/flatpak-repo" \
    "$root/dist/flatpak-build" "$manifest"
flatpak build-bundle "$root/dist/flatpak-repo" \
    "$root/dist/Pacify.flatpak" com.pacify.Pacify main
printf 'Built %s\n' "$root/dist/Pacify.flatpak"
