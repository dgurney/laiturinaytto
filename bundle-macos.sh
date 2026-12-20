#!/bin/sh
set -eu

if [ "$(uname -s)" != Darwin ]; then
    echo "Building the app bundle requires macOS." >&2
    exit 1
fi

cd "$(dirname "$0")"
cargo build --release --locked --features sdl3-from-source
metadata=$(cargo metadata --locked --no-deps --format-version 1)
version=$(printf '%s' "$metadata" | plutil -extract packages.0.version raw -)
target=$(printf '%s' "$metadata" | plutil -extract target_directory raw -)
release="$target/release"

stage=$(mktemp -d "$release/.bundle.XXXXXX")
trap 'rm -rf "$stage"' EXIT

name=Laiturinäyttö
bundle="$stage/$name.app"
mkdir -p "$bundle/Contents/MacOS"
cp "$release/laiturinaytto" "$bundle/Contents/MacOS/"
cat > "$bundle/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>$name</string>
    <key>CFBundleIdentifier</key>
    <string>com.github.dgurney.laiturinaytto</string>
    <key>CFBundleExecutable</key>
    <string>laiturinaytto</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>CFBundleVersion</key>
    <string>$version</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
EOF

codesign --force --sign - "$bundle"
codesign --verify --strict "$bundle"
app="$release/$name.app"
if [ -d "$app" ]; then
    mv "$app" "$stage/previous.app"
fi
mv "$bundle" "$app"
printf 'Built %s\n' "$app"
