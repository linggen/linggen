#!/usr/bin/env bash
# Linggen for Cursor — install, remove, detect.
#
#   cursor.sh install    stage the hook under ~/.cursor/linggen and merge it
#                        into ~/.cursor/hooks.json
#   cursor.sh remove     take both away, and nothing else
#   cursor.sh detect     exit 0 when Cursor is on this machine
#
# Cursor has no plugin marketplace Linggen can be added to, so this is the
# install step Claude Code and Codex get from `plugin add`. Two pieces:
#
#   ~/.cursor/linggen/     the hook and the scripts it runs (a copy of the
#                          files in STAGE). Session start injects the task
#                          rules; a commit whose message has Task: is written
#                          back onto that task.
#   ~/.cursor/hooks.json   sessionStart and afterShellExecution point at
#                          ./linggen/hooks/cursor.sh. The person's other hooks
#                          stay. A timestamped backup is taken when the file
#                          changes, and a second run changes nothing.
#
# User hooks run with cwd ~/.cursor, so the command is relative to there
# (https://cursor.com/docs/hooks). The address is read the way every hook
# reads it — hooks/mcp.sh, i.e. ~/.linggen/client.json.

set -u

PLUGIN_SRC="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CURSOR_DIR="${CURSOR_HOME:-$HOME/.cursor}"
HOOKS_FILE="$CURSOR_DIR/hooks.json"
PLUGIN_DIR="$CURSOR_DIR/linggen"
HOOK_CMD="./linggen/hooks/cursor.sh"

# "source-in-plugin-tree  path-in-staged-plugin"
STAGE=(
  ".cursor-plugin/plugin.json plugin.json"
  "hooks/cursor.sh hooks/cursor.sh"
  "hooks/autostart.sh hooks/autostart.sh"
  "hooks/commit-task.sh hooks/commit-task.sh"
  "hooks/mcp.sh hooks/mcp.sh"
  "hooks/scope.sh hooks/scope.sh"
  "skills/linggen/scripts/install.sh skills/linggen/scripts/install.sh"
)

die() { printf 'cursor: %s\n' "$*" >&2; exit 1; }
command -v jq >/dev/null 2>&1 || die "jq is required"

# The merged hooks file, on stdout. $1 = add | drop. Dies, writing nothing,
# on a file that is not a JSON object (an empty file counts as {}).
merged_hooks() {
  local cur='{}'
  if [ -s "$HOOKS_FILE" ] && [ -n "$(tr -d '[:space:]' <"$HOOKS_FILE")" ]; then
    cur="$(cat "$HOOKS_FILE")"
  fi
  printf '%s' "$cur" | jq -e 'type == "object"' >/dev/null 2>&1 \
    || die "$HOOKS_FILE is not a JSON object — left untouched"
  printf '%s' "$cur" | jq --indent 2 --arg op "$1" --arg cmd "$HOOK_CMD" '
    def ours: .command == $cmd;
    def drop($event):
      if (.hooks[$event] // [] | length) == 0 then .
      else .hooks[$event] |= map(select(ours | not))
        | if .hooks[$event] == [] then del(.hooks[$event]) else . end
      end;
    def add($event):
      .hooks = (.hooks // {})
      | .hooks[$event] = ((.hooks[$event] // [])
          | if any(ours) then . else . + [{command: $cmd}] end);
    if $op == "drop" then drop("sessionStart") | drop("afterShellExecution")
    else .version = (.version // 1) | add("sessionStart") | add("afterShellExecution")
    end'
}

apply_hooks() {
  local want
  want="$(merged_hooks "$1")" || exit 1
  if [ -f "$HOOKS_FILE" ] && [ "$(cat "$HOOKS_FILE")" = "$want" ]; then return 1; fi
  mkdir -p "$CURSOR_DIR" || die "cannot create $CURSOR_DIR"
  if [ -s "$HOOKS_FILE" ]; then
    cp -p "$HOOKS_FILE" "$HOOKS_FILE.linggen-backup-$(date +%Y%m%d%H%M%S)" || die "could not back up $HOOKS_FILE"
  fi
  printf '%s\n' "$want" >"$HOOKS_FILE" || die "could not write $HOOKS_FILE"
}

plugin_is_ours() {
  [ -f "$PLUGIN_DIR/hooks/cursor.sh" ] \
    && [ "$(jq -r '.name // empty' "$PLUGIN_DIR/plugin.json" 2>/dev/null)" = linggen ]
}

# The same steps as antigravity.sh's, which also carries a rules block over.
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
    mkdir -p "$tmp/$(dirname "$dst")" && cp -p "$PLUGIN_SRC/$src" "$tmp/$dst" \
      || { rm -rf "$tmp"; die "could not stage $src"; }
  done
  if [ -d "$PLUGIN_DIR" ] && diff -rq "$tmp" "$PLUGIN_DIR" >/dev/null 2>&1; then
    rm -rf "$tmp"; return 1
  fi
  rm -rf "$PLUGIN_DIR"
  mv "$tmp" "$PLUGIN_DIR" || die "could not place $PLUGIN_DIR"
}

hooks_only_ours() {
  [ -f "$HOOKS_FILE" ] || return 1
  jq -e --arg cmd "$HOOK_CMD" '
    (keys - ["version", "hooks"] | length) == 0
    and ([.hooks // {} | to_entries[] | .value[] | .command] | all(. == $cmd))
  ' "$HOOKS_FILE" >/dev/null 2>&1
}

cmd_install() {
  local changed=0
  apply_hooks add && changed=1
  stage_plugin && changed=1
  if [ "$changed" = 1 ]; then
    printf 'Cursor: Linggen hooks installed (%s). Restart Cursor to load them.\n' "$HOOKS_FILE"
  else
    printf 'Cursor: Linggen hooks already set up (%s).\n' "$HOOKS_FILE"
  fi
}

cmd_remove() {
  local changed=0
  if [ -f "$HOOKS_FILE" ]; then
    if hooks_only_ours; then
      rm -f "$HOOKS_FILE" && changed=1
    else
      apply_hooks drop && changed=1
    fi
  fi
  if [ -e "$PLUGIN_DIR" ] && plugin_is_ours; then rm -rf "$PLUGIN_DIR" && changed=1; fi
  if [ "$changed" = 1 ]; then printf 'Cursor: Linggen hooks removed. Restart Cursor.\n'
  else printf 'Cursor: nothing of Linggen to remove.\n'; fi
}

cmd_detect() {
  [ -d /Applications/Cursor.app ] || [ -d "$HOME/Applications/Cursor.app" ] \
    || [ -d "$CURSOR_DIR" ] || command -v cursor >/dev/null 2>&1
}

case "${1:-install}" in
  install) cmd_install ;;
  remove)  cmd_remove ;;
  detect)  cmd_detect ;;
  -h|--help) sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//' ;;
  *) die "unknown command $1 (install | remove | detect)" ;;
esac
