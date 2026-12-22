#!/usr/bin/env bash
# A Linggen.app tarball holding another engine: a copy of <base tarball> with this `ling` inside, ad-hoc signed, for
# the phone ↔ Mac lane (phone.sh --app) on an engine that is not released yet, or on one with a bug seeded back.
# Local only: nothing is notarized or uploaded, and the shell and its bundled skills stay the base's.
#
#   bash scripts/gate/app-with-ling.sh <base linggen-X-darwin-arm64.tar.gz> <ling> <out.tar.gz>
set -euo pipefail
[ $# = 3 ] || { sed -n '2,6p' "$0" >&2; exit 2; }
base="$1" ling="$2" out="$3"
[ -f "$base" ] && [ -x "$ling" ] || { echo "app-with-ling: need a base tarball and an executable ling" >&2; exit 2; }
stage="$(mktemp -d "${TMPDIR:-/tmp}/app-with-ling.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
tar -xzf "$base" -C "$stage"
app="$stage/Linggen.app"
[ -f "$app/Contents/MacOS/ling" ] || { echo "app-with-ling: no Linggen.app/Contents/MacOS/ling in $base" >&2; exit 1; }
cp "$ling" "$app/Contents/MacOS/ling"
codesign --force --deep --sign - "$app" 2>/dev/null
codesign --verify --deep "$app"
mkdir -p "$(dirname "$out")"
tar -C "$stage" -czf "$out" Linggen.app
echo "$out: $("$app/Contents/MacOS/ling" --version), ling sha256 $(shasum -a 256 "$app/Contents/MacOS/ling" | cut -c1-12)"
