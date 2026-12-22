#!/usr/bin/env bash
#
# Stamp the engine's version into the plugin: the VERSION file and the version
# in every manifest (scripts/plugin/manifests.sh).
#
# The engine repo has one version ([workspace.package] in Cargo.toml) and the
# plugin in plugins/linggen is part of it — one tree that Claude Code, Codex
# and Antigravity all load, no per-host build output. scripts/sync-version.sh calls
# this with the release version; run alone, it stamps what Cargo.toml says.
#
#   ./scripts/plugin/build-plugin.sh [X.Y.Z]
#
# A plugin-only fix: give the next patch (X.Y.Z+1) and push; the plugin may
# lead the engine by patches (manifests.sh, plugin_ahead).
#
# `scripts/plugin/plugin-check.sh` fails when they disagree.

set -euo pipefail

cd "$(dirname "$0")/../.."

VERSION="${1:-}"
if [ -z "$VERSION" ]; then
  VERSION="$(sed -n '/^\[workspace\.package\]/,/^\[/{s/^version = "\(.*\)"/\1/p;}' Cargo.toml | head -1)"
fi
VERSION="${VERSION#v}"
[ -n "$VERSION" ] || { echo "build-plugin: no version (give one, or fix [workspace.package] in Cargo.toml)" >&2; exit 1; }

ROOT="plugins/linggen"
# shellcheck source=./manifests.sh
. scripts/plugin/manifests.sh

# A plugin fix already out ahead of this engine keeps its number: a lower one
# would never reach the people who have it.
HAVE="$(tr -d '[:space:]' < "$ROOT/VERSION" 2>/dev/null || true)"
if plugin_ahead "$HAVE" "$VERSION"; then
  echo "build-plugin: the plugin is already ${HAVE#v}, ahead of $VERSION — kept"
  VERSION="${HAVE#v}"
fi

printf 'v%s\n' "$VERSION" > "$ROOT/VERSION"
for manifest in "${PLUGIN_MANIFESTS[@]}"; do
  # The top-level "version" line; the file keeps its layout.
  tmp="$(mktemp)"
  sed -E "s/^(  \"version\": )\"[^\"]*\"/\1\"$VERSION\"/" "$manifest" > "$tmp"
  cat "$tmp" > "$manifest"
  rm -f "$tmp"
  grep -q "^  \"version\": \"$VERSION\"" "$manifest" \
    || { echo "build-plugin: no top-level \"version\" line in $manifest" >&2; exit 1; }
done

echo "build-plugin: plugin stamped $VERSION (VERSION and ${#PLUGIN_MANIFESTS[@]} manifests)"
