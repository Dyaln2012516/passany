#!/usr/bin/env bash
# PassAny - https://github.com/Dyaln2012516/passany
# Copyright 2026 猛码 (mengma)
# Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
# SPDX-License-Identifier: Apache-2.0
# Local release package. macOS: dist/macos/PassAny.app and PassAny-<ver>.dmg
# (ad-hoc signed, drag-to-Applications layout). Linux: dist/linux/passany.
set -euo pipefail
cd "$(dirname "$0")/.."
ver=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

# Keep local build paths (cargo registry, rustup toolchain, this checkout) out of
# the binaries by mapping them to neutral prefixes.
remap_root=$(pwd -P)
remap_cargo=$(cd "${CARGO_HOME:-$HOME/.cargo}" 2>/dev/null && pwd -P || echo "${CARGO_HOME:-$HOME/.cargo}")
remap_rustup=$(cd "${RUSTUP_HOME:-$HOME/.rustup}" 2>/dev/null && pwd -P || echo "${RUSTUP_HOME:-$HOME/.rustup}")
export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$remap_cargo=/cargo --remap-path-prefix=$remap_rustup=/rustup --remap-path-prefix=$remap_root=/build"
cargo build --release -p passany

if [ "$(uname -s)" != Darwin ]; then
  mkdir -p dist/linux && cp target/release/passany dist/linux/passany
  echo "wrote dist/linux/passany"; exit 0
fi

out=dist/macos; app="$out/PassAny.app"; assets=crates/passany/assets
rm -rf "$app" && mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/passany "$app/Contents/MacOS/passany"
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>PassAny</string>
<key>CFBundleDisplayName</key><string>PassAny</string>
<key>CFBundleIdentifier</key><string>app.passany</string>
<key>CFBundleExecutable</key><string>passany</string>
<key>CFBundleIconFile</key><string>PassAny</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$ver</string>
<key>CFBundleVersion</key><string>$ver</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>LSUIElement</key><true/>
</dict></plist>
EOF
tmp=$(mktemp -d)
iconset="$tmp/PassAny.iconset"; mkdir "$iconset"
for s in 16 32 128 256 512; do
  d=$((s*2))
  # icon-macos.svg keeps the standard transparent margin; icon.svg stays full-bleed for Windows.
  magick -background none -density 1200 "$assets/icon-macos.svg" -resize "$s"x"$s" "$iconset/icon_$s"x"$s.png"
  magick -background none -density 1200 "$assets/icon-macos.svg" -resize "$d"x"$d" "$iconset/icon_$s"x"$s@2x.png"
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/PassAny.icns"
# A real identity keeps the designated requirement stable, so TCC grants
# survive updates. PASSANY_SIGN_ID overrides; ad-hoc when none is found.
sign_id=${PASSANY_SIGN_ID:-$(security find-identity -v -p codesigning | awk -F'"' '/Apple Development|Developer ID Application/{print $2; exit}')}
if [ -n "$sign_id" ]; then
  codesign --force --deep --options runtime --timestamp=none --sign "$sign_id" "$app"
else
  sign_id=-; codesign --force --deep --sign - "$app"
fi

# DMG: app + Applications link on a styled background.
stage="$tmp/stage"; mkdir -p "$stage/.background"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
tiffutil -cathidpicheck "$assets/dmg/background.png" "$assets/dmg/background@2x.png" -out "$stage/.background/background.tiff" >/dev/null
rw="$tmp/rw.dmg"; dmg="$out/PassAny-$ver.dmg"
hdiutil create -quiet -srcfolder "$stage" -volname PassAny -fs HFS+ -format UDRW -size 80m "$rw"
mnt=$(hdiutil attach -readwrite -noverify -noautoopen "$rw" | awk -F'\t' '/\/Volumes\//{print $NF}')
osascript <<EOF
tell application "Finder"
  tell disk "PassAny"
    open
    set w to container window
    set current view of w to icon view
    set toolbar visible of w to false
    set statusbar visible of w to false
    set bounds of w to {200, 120, 840, 548}
    set o to icon view options of w
    set arrangement of o to not arranged
    set icon size of o to 96
    set text size of o to 12
    set background picture of o to file ".background:background.tiff"
    set position of item "PassAny.app" of w to {180, 205}
    set position of item "Applications" of w to {460, 205}
    update without registering applications
    delay 1
    close
  end tell
end tell
EOF
sync
hdiutil detach -quiet "$mnt"
rm -f "$dmg"
hdiutil convert -quiet "$rw" -format UDZO -imagekey zlib-level=9 -o "$dmg"
codesign --force --timestamp=none --sign "$sign_id" "$dmg"
rm -rf "$tmp"
ls -lh "$dmg" "$app/Contents/MacOS/passany" | awk '{print $5, $NF}'
