#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
for tool in python3 pyinstaller linuxdeploy appimagetool; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "Missing AppImage build dependency: $tool" >&2
        exit 1
    }
done
python3 -c 'import tkinter' || {
    echo "The build Python must include tkinter (python3-tk)." >&2
    exit 1
}
temporary=$(mktemp -d "${TMPDIR:-/tmp}/pacify-appimage.XXXXXX")
trap 'rm -rf "$temporary"' EXIT HUP INT TERM
appdir="$temporary/Pacify.AppDir"
mkdir -p "$appdir/usr/bin" "$appdir/usr/share/applications" \
    "$appdir/usr/share/icons/hicolor/scalable/apps"
PYTHONPATH="$root${PYTHONPATH:+:$PYTHONPATH}" pyinstaller \
    --clean --noconfirm --onedir --windowed --name pacify \
    --distpath "$temporary/dist" --workpath "$temporary/work" \
    "$root/packaging/launcher.py"
cp -R "$temporary/dist/pacify/." "$appdir/usr/bin/pacify-runtime/"
cat > "$appdir/usr/bin/pacify" <<'LAUNCHER'
#!/bin/sh
exec "$(dirname "$0")/pacify-runtime/pacify" "$@"
LAUNCHER
chmod 0755 "$appdir/usr/bin/pacify"
install -m 0644 "$root/packaging/pacify.desktop" "$appdir/usr/share/applications/pacify.desktop"
install -m 0644 "$root/packaging/pacify.svg" \
    "$appdir/usr/share/icons/hicolor/scalable/apps/pacify.svg"
install -m 0644 "$root/packaging/pacify.svg" "$appdir/pacify.svg"
cat > "$appdir/AppRun" <<'APPRUN'
#!/bin/sh
exec "$(dirname "$0")/usr/bin/pacify" "$@"
APPRUN
chmod 0755 "$appdir/AppRun"
(
    cd "$temporary"
    linuxdeploy --appdir "$appdir" \
    --executable "$appdir/usr/bin/pacify" \
    --desktop-file "$appdir/usr/share/applications/pacify.desktop" \
    --icon-file "$appdir/pacify.svg" \
    --output appimage
)
set -- "$temporary"/*.AppImage
if [ "$#" -ne 1 ] || [ ! -f "$1" ]; then
    echo "linuxdeploy did not produce exactly one AppImage." >&2
    exit 1
fi
mv "$1" "$root/dist/pacify-x86_64.AppImage"
printf 'Built %s\n' "$root/dist/pacify-x86_64.AppImage"
