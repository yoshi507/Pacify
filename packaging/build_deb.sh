#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
version=1.0.0
export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-0}
stage=$(mktemp -d "${TMPDIR:-/tmp}/pacify-deb.XXXXXX")
trap 'rm -rf "$stage"' EXIT HUP INT TERM

install -d "$stage/DEBIAN" "$stage/usr/lib/pacify" "$stage/usr/bin"
install -d "$stage/usr/share/applications" "$stage/usr/share/icons/hicolor/scalable/apps"
install -m 0644 "$root/packaging/debian/control" "$stage/DEBIAN/control"
install -m 0644 "$root/packaging/pacify.desktop" "$stage/usr/share/applications/pacify.desktop"
install -m 0644 "$root/packaging/pacify.svg" "$stage/usr/share/icons/hicolor/scalable/apps/pacify.svg"
cp -R "$root/pacify" "$stage/usr/lib/pacify/"
find "$stage/usr/lib/pacify" -type d -name '__pycache__' -prune -exec rm -rf -- {} +
install -m 0755 "$root/packaging/pacify-launcher" "$stage/usr/bin/pacify"
mkdir -p "$root/dist"
dpkg-deb --build --root-owner-group "$stage" "$root/dist/pacify_${version}_all.deb"
printf 'Built %s\n' "$root/dist/pacify_${version}_all.deb"
