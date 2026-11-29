#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
python3 -c 'import tkinter' || {
    echo "The build Python must include tkinter." >&2
    exit 1
}
python3 -c 'import PyInstaller' || {
    echo "Missing build dependency: PyInstaller (python3 -m pip install pyinstaller)" >&2
    exit 1
}
temporary=$(mktemp -d "${TMPDIR:-/tmp}/pacify-macos.XXXXXX")
trap 'rm -rf "$temporary"' EXIT HUP INT TERM
mkdir -p "$root/dist/macos"
PYTHONPATH="$root${PYTHONPATH:+:$PYTHONPATH}" python3 -m PyInstaller \
    --clean --noconfirm --windowed --name Pacify \
    --osx-bundle-identifier com.pacify.Pacify \
    --distpath "$root/dist/macos" --workpath "$temporary/work" \
    "$root/packaging/launcher.py"
hdiutil create -volname "Pacify" -srcfolder "$root/dist/macos/Pacify.app" \\
    -ov -format UDZO "$root/dist/Pacify-1.0.0.dmg"
printf 'Built %s\\n' "$root/dist/Pacify-1.0.0.dmg"
