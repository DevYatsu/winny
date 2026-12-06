#!/bin/sh
# Packages target/winny.app into a styled drag-to-install disk image.
# Usage: scripts/dmg.sh <output.dmg>. Requires dmgbuild (pip install dmgbuild).
set -eu
cd "$(dirname "$0")/.."

out=${1:?usage: scripts/dmg.sh <output.dmg>}
app="${CARGO_TARGET_DIR:-target}/winny.app"
[ -d "$app" ] || { echo "$app not found; run scripts/bundle.sh first" >&2; exit 1; }

rm -f "$out"
dmgbuild -s packaging/dmg/settings.py -D app="$app" winny "$out"
echo "Built $out"
