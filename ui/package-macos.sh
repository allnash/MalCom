#!/bin/sh
# Build the native Scope application for the current Mac.
set -eu
cd "$(dirname "$0")"
cargo build --locked --release --bin malcom-ui
target_dir=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])')
app="$target_dir/apps/MalCom Scope.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 644 ../sound/TWO-TONE-LICENSES.txt "$app/Contents/Resources/"
install -m 755 "$target_dir/release/malcom-ui" "$app/Contents/MacOS/malcom-ui"
cat > "$app/Contents/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleExecutable</key><string>malcom-ui</string>
<key>CFBundleIdentifier</key><string>org.malcom.scope</string>
<key>CFBundleName</key><string>MalCom Scope</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>CFBundleVersion</key><string>1</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSMicrophoneUsageDescription</key><string>Receive text messages played as tones by a nearby speaker.</string>
</dict></plist>
EOF
codesign --force --sign - "$app"
printf '%s\n' "$app"
