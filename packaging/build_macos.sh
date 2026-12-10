#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
command -v cargo >/dev/null 2>&1 || {
    echo "Missing build dependency: cargo (install Rust from https://rustup.rs)" >&2
    exit 1
}
(cd "$root" && cargo build --release --locked)

app="$root/dist/macos/Pacify.app"
rm -rf "$app"
install -d "$app/Contents/MacOS" "$root/dist"
install -m 0755 "$root/target/release/pacify" "$app/Contents/MacOS/Pacify"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Pacify</string>
    <key>CFBundleDisplayName</key>
    <string>Pacify</string>
    <key>CFBundleIdentifier</key>
    <string>com.pacify.Pacify</string>
    <key>CFBundleVersion</key>
    <string>1.0.0</string>
    <key>CFBundleShortVersionString</key>
    <string>1.0.0</string>
    <key>CFBundleExecutable</key>
    <string>Pacify</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>LSMinimumSystemVersion</key>
    <string>10.15</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
PLIST

hdiutil create -volname "Pacify" -srcfolder "$app" \
    -ov -format UDZO "$root/dist/Pacify.dmg"
printf 'Built %s\n' "$root/dist/Pacify.dmg"
