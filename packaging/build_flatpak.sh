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
mkdir -p "$root/dist"
flatpak-builder --force-clean --repo="$root/dist/flatpak-repo" \
    "$root/dist/flatpak-build" "$manifest"
flatpak build-bundle "$root/dist/flatpak-repo" \
    "$root/dist/pacify.flatpak" com.pacify.Pacify stable
printf 'Built %s\n' "$root/dist/pacify.flatpak"
