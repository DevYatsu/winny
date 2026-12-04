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

codesign --force --sign "${CODESIGN_IDENTITY:--}" --identifier com.devyatsu.winny "$app"
echo "Built $app"
