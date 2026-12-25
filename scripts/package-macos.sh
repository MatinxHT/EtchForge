#!/usr/bin/env bash
# Package a locally signed prototype. This is not Developer ID distribution.
set -euo pipefail
cd "$(dirname "$0")/.."
bundle=target/release/bundle
app="$bundle/macos/EtchForge.app"
version="$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
qemu="$app/Contents/MacOS/etchforge-qemu"
env -i PATH=/usr/bin:/bin "$qemu" --version
deps="$(otool -L "$qemu" "$app"/Contents/Resources/qemu/lib/*.dylib)"
if grep -Eq '^[[:space:]]+/(opt/homebrew|usr/local)/' <<< "$deps"; then
  echo 'QEMU has unbundled Homebrew libraries' >&2
  exit 1
fi
mkdir -p "$bundle/dmg"
stage="$(mktemp -d "$bundle/dmg/stage.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
ditto "$app" "$stage/EtchForge.app"
ln -s /Applications "$stage/Applications"
dmg="$bundle/dmg/EtchForge-$version-$(uname -m).dmg"
hdiutil create -ov -format UDZO -volname EtchForge -srcfolder "$stage" "$dmg"
hdiutil verify "$dmg"
