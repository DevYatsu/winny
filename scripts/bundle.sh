#!/bin/sh
# Builds the release binary and assembles a signed winny.app.
# Set CODESIGN_IDENTITY to sign with a real identity; the default is ad hoc.
set -eu
cd "$(dirname "$0")/.."

export MACOSX_DEPLOYMENT_TARGET=26.0
cargo build --release --locked

target_dir=${CARGO_TARGET_DIR:-target}
app="$target_dir/winny.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp packaging/Info.plist "$app/Contents/Info.plist"
cp "$target_dir/release/winny" "$app/Contents/MacOS/winny"

identity=${CODESIGN_IDENTITY:--}
if [ "$identity" = "-" ]; then
    codesign --force --sign - --identifier com.devyatsu.winny "$app"
else
    # Notarization requires the hardened runtime and a timestamp. The
    # entitlements keep the microphone and Apple events usable under it.
    codesign --force --sign "$identity" --identifier com.devyatsu.winny \
        --options runtime --timestamp --entitlements packaging/winny.entitlements "$app"
fi
echo "Built $app"
