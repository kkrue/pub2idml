#!/bin/sh
# Wrap the GUI binary in a macOS .app bundle.
#   packaging/macos/make-app.sh <pub2idml-gui binary> <version> <output dir>
set -eu
bin="$1"; version="$2"; out="$3"
app="$out/pub2idml.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp "$bin" "$app/Contents/MacOS/pub2idml-gui"
sed "s/VERSION/$version/g" "$(dirname "$0")/Info.plist" > "$app/Contents/Info.plist"
# Ad-hoc signature so Apple Silicon will run it; not notarized.
codesign --force --sign - "$app" 2>/dev/null || true
echo "$app"
