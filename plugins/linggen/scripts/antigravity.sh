#!/usr/bin/env bash
# Linggen for Google Antigravity (App, IDE and CLI) — install, remove, sync.
#
#   antigravity.sh install   register Linggen's MCP server and stage the plugin
#   antigravity.sh remove    take both away again, and nothing else
#   antigravity.sh sync      re-point an existing registration at client.json's
#                            address (config.sh calls this); does nothing when
#                            Linggen was never registered
#   antigravity.sh detect    exit 0 when Antigravity is on this machine
#
# Antigravity has no plugin marketplace Linggen can be added to from here, so
# this is the install step the other hosts get from their `plugin add`. Two
# pieces, both under ~/.gemini/config (the global customization root):
#
#   mcp_config.json            ONE `linggen` server — Linggen's one MCP door,
#                              /mcp, streamable HTTP. Merged into the person's
#                              own file: their other servers stay, a timestamped
#                              backup is taken when the file changes, and a
#                              second run changes nothing. MCP server names are
#                              global in Antigravity, so the server is NOT also
#                              declared inside the plugin (a second `linggen`
#                              would collide silently).
#   plugins/linggen/           the native plugin: session-start and per-turn
#                              recall hooks (hooks.json → hooks/antigravity.sh)
#                              and a short rules/AGENTS.md. Staged as a copy of
#                              the files listed in STAGE below. Each session
#                              start adds the task rules to rules/AGENTS.md as a
#                              marked block (scripts/rules-block.sh, text from
#                              Linggen); a restage keeps it, and `remove` takes
#                              it away with the folder. The person's own
#                              ~/.gemini/GEMINI.md is never touched.
#
# Sources: https://antigravity.google/docs/mcp, /docs/plugins, /docs/hooks, and
# the customization guides Antigravity ships (agy-customizations, plugin).
#
# The address (and, for another machine, the token) is read the way every hook
# reads it — hooks/mcp.sh, i.e. ~/.linggen/client.json — never a second copy.
# Never edits Antigravity's config.json (it holds the person's permission grants;
# plugins on/off is theirs to toggle in Customizations).

set -u

PLUGIN_SRC="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
GEMINI_CONFIG="$HOME/.gemini/config"
MCP_FILE="$GEMINI_CONFIG/mcp_config.json"
PLUGIN_DIR="$GEMINI_CONFIG/plugins/linggen"

# What the staged plugin holds: "source-in-plugin-tree  path-in-staged-plugin".
# Antigravity wants hooks.json, plugin.json and rules/ at the plugin root.
STAGE=(
  ".antigravity-plugin/plugin.json plugin.json"
  ".antigravity-plugin/hooks.json hooks.json"
  ".antigravity-plugin/rules/AGENTS.md rules/AGENTS.md"
  ".antigravity-plugin/workflows/taskwall.md workflows/taskwall.md"
  "hooks/antigravity.sh hooks/antigravity.sh"
  "hooks/autostart.sh hooks/autostart.sh"
  "hooks/recall.sh hooks/recall.sh"
  "hooks/stamp-cwd.sh hooks/stamp-cwd.sh"
  "hooks/commit-task.sh hooks/commit-task.sh"
  "hooks/stop-tasks.sh hooks/stop-tasks.sh"
  "hooks/mcp.sh hooks/mcp.sh"
  "hooks/scope.sh hooks/scope.sh"
  "scripts/rules-block.sh scripts/rules-block.sh"
  "skills/linggen/scripts/install.sh skills/linggen/scripts/install.sh"
)

die() { printf 'antigravity: %s\n' "$*" >&2; exit 1; }
command -v jq >/dev/null 2>&1 || die "jq is required"

# Address + token: client.json > env > default, as the hooks resolve them.
# shellcheck source=../hooks/mcp.sh
. "$PLUGIN_SRC/hooks/mcp.sh" || die "hooks/mcp.sh missing"

# ── The MCP registration ────────────────────────────────────────────────────

# The merged file text, on stdout. $1 = add | drop. Dies, writing nothing, on
# a file that is not a JSON object (an empty file counts as `{}`).
merged_mcp() {
  local cur='{}'
  if [ -s "$MCP_FILE" ] && [ -n "$(tr -d '[:space:]' <"$MCP_FILE")" ]; then
    cur="$(cat "$MCP_FILE")"
  fi
  printf '%s' "$cur" | jq -e 'type == "object" and ((.mcpServers // {}) | type == "object")' >/dev/null 2>&1 \
    || die "$MCP_FILE is not a JSON object with an mcpServers object — left untouched"
  printf '%s' "$cur" | jq --indent 2 --arg op "$1" --arg u "$LINGGEN_MCP_URL" --arg t "$LINGGEN_TOKEN" '
    if $op == "drop" then
      if .mcpServers then .mcpServers |= del(.linggen) else . end
    else
      .mcpServers = ((.mcpServers // {}) + {linggen:
        ((.mcpServers.linggen // {})
         | del(.url)                 # `serverUrl` is the key every Antigravity surface reads
         | .serverUrl = $u
         | if $t != "" then .headers = ((.headers // {}) + {"x-linggen-device": $t})
           elif .headers then .headers |= del(."x-linggen-device")
           else . end
         | if .headers == {} then del(.headers) else . end)})
    end'
}

# Apply $1 (add | drop) to MCP_FILE; returns 1 when nothing changed. The
# write goes THROUGH the path: Antigravity keeps a symlink at
# ~/.gemini/antigravity/mcp_config.json onto this file, and a rename would
# replace the link, not the file. (The merge runs outside any `$(…)` that
# would swallow its `die`.)
apply_mcp() {
  local want
  want="$(merged_mcp "$1")" || exit 1
  if [ -f "$MCP_FILE" ] && [ "$(cat "$MCP_FILE")" = "$want" ]; then return 1; fi
  mkdir -p "$GEMINI_CONFIG" || die "cannot create $GEMINI_CONFIG"
  if [ -s "$MCP_FILE" ]; then
    cp -p "$MCP_FILE" "$MCP_FILE.linggen-backup-$(date +%Y%m%d%H%M%S)" || die "could not back up $MCP_FILE"
  fi
  printf '%s\n' "$want" >"$MCP_FILE" || die "could not write $MCP_FILE"
}

has_registration() {
  [ -s "$MCP_FILE" ] && jq -e '.mcpServers.linggen' "$MCP_FILE" >/dev/null 2>&1
}

# ── The plugin folder ───────────────────────────────────────────────────────

# Ours means: named linggen in its manifest and carrying the adapter.
plugin_is_ours() {
  [ -f "$PLUGIN_DIR/hooks/antigravity.sh" ] \
    && [ "$(jq -r '.name // empty' "$PLUGIN_DIR/plugin.json" 2>/dev/null)" = linggen ]
}

# The staged plugin's version tracks the engine's, so a re-run after an update
# refreshes it. Returns 1 when the folder already matches (nothing to do).
# cursor.sh has the same steps for its own folder.
stage_plugin() {
  local tmp="$PLUGIN_DIR.new.$$" line src dst
  if [ -e "$PLUGIN_DIR" ] && ! plugin_is_ours; then
    die "$PLUGIN_DIR exists and is not Linggen's — left untouched"
  fi
  mkdir -p "$(dirname "$PLUGIN_DIR")" || die "cannot create $(dirname "$PLUGIN_DIR")"
  rm -rf "$tmp"
  for line in "${STAGE[@]}"; do
    src="${line%% *}"; dst="${line#* }"
    [ -f "$PLUGIN_SRC/$src" ] || { rm -rf "$tmp"; die "$PLUGIN_SRC/$src is missing"; }
    mkdir -p "$tmp/$(dirname "$dst")" && cp -p "$PLUGIN_SRC/$src" "$tmp/$dst" || { rm -rf "$tmp"; die "could not stage $src"; }
  done
  # The task rules block a session start wrote is the staged plugin's, not
  # drift: carry it into the new copy before comparing.
  local kept
  kept="$(bash "$PLUGIN_SRC/scripts/rules-block.sh" show "$PLUGIN_DIR/rules/AGENTS.md" 2>/dev/null || true)"
  if [ -n "$kept" ]; then
    printf '%s\n' "$kept" | bash "$PLUGIN_SRC/scripts/rules-block.sh" ensure "$tmp/rules/AGENTS.md" >/dev/null 2>&1
    rm -f "$tmp/rules/AGENTS.md.linggen-bak"
  fi
  if [ -d "$PLUGIN_DIR" ] && diff -r -x '*.linggen-bak' "$tmp" "$PLUGIN_DIR" >/dev/null 2>&1; then
    rm -rf "$tmp"; return 1
  fi
  rm -rf "$PLUGIN_DIR"
  mv "$tmp" "$PLUGIN_DIR" || die "could not place $PLUGIN_DIR"
}

# ── Commands ────────────────────────────────────────────────────────────────

cmd_install() {
  local changed=0
  apply_mcp add && changed=1
  stage_plugin && changed=1
  if [ "$changed" = 1 ]; then
    printf 'Antigravity: Linggen registered (%s). Restart Antigravity to load it.\n' "$LINGGEN_MCP_URL"
  else
    printf 'Antigravity: Linggen already set up (%s).\n' "$LINGGEN_MCP_URL"
  fi
}

cmd_remove() {
  local changed=0
  if has_registration; then apply_mcp drop && changed=1; fi
  if [ -e "$PLUGIN_DIR" ] && plugin_is_ours; then rm -rf "$PLUGIN_DIR" && changed=1; fi
  if [ "$changed" = 1 ]; then printf 'Antigravity: Linggen removed. Restart Antigravity.\n'
  else printf 'Antigravity: nothing of Linggen to remove.\n'; fi
}

cmd_sync() {
  has_registration || return 0
  apply_mcp add && printf 'Antigravity: now points at %s. Restart it.\n' "$LINGGEN_MCP_URL"
  return 0
}

cmd_detect() {
  [ -d /Applications/Antigravity.app ] || [ -d "$HOME/Applications/Antigravity.app" ] \
    || [ -d "$GEMINI_CONFIG" ] || command -v agy >/dev/null 2>&1
}

case "${1:-install}" in
  install) cmd_install ;;
  remove)  cmd_remove ;;
  sync)    cmd_sync ;;
  detect)  cmd_detect ;;
  -h|--help) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//' ;;
  *) die "unknown command $1 (install | remove | sync | detect)" ;;
esac
