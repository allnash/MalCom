#!/bin/sh
# Assemble double-clickable applications for the architecture of this Mac.
set -eu
cd "$(dirname "$0")"
cargo build --locked --release --bins
target_dir=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])')
for role in sender listener; do
    case "$role" in
        sender) title="Sound Sender"; mic="" ;;
        listener) title="Sound Listener"; mic="<key>NSMicrophoneUsageDescription</key><string>Listen for 22 kHz messages from the sending laptop.</string>" ;;
    esac
    app="$target_dir/apps/$title.app"
    mkdir -p "$app/Contents/MacOS"
    cp "$target_dir/release/$role" "$app/Contents/MacOS/$role"
    cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleExecutable</key><string>$role</string>
<key>CFBundleIdentifier</key><string>org.malcom.sound.$role</string>
<key>CFBundleName</key><string>$title</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>CFBundleVersion</key><string>1</string>
<key>NSHighResolutionCapable</key><true/>
$mic
</dict></plist>
EOF
    codesign --force --sign - "$app"
    printf '%s\n' "$app"
done
