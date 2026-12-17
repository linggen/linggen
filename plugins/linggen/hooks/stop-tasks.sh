#!/usr/bin/env bash
# Stop hook (Claude Code and Codex) installed by the linggen plugin: when the
# agent is about to stop, remind it of the tasks THIS session still holds
# `active` (Hanli 2026-12-15, 「如果开始了, 就要完成」: what a session starts it
# finishes — close it, or back to todo / waiting with a dated line why).
# A session that holds none is told the next todo to take instead (Hanli
# 2026-12-17, 「stophook也做一样的一条todo的提醒」): the same line every
# turn's recall ends with, this folder's todo first.
#
# Memory decides which tasks and says the words: `task_get` with `held_by` =
# this session's id (`ops/tasks.rs` held_by, `reminders::held_tasks` /
# `reminders::next_todo_line`); this
# hook only asks, and blocks the stop once with what the answer carries.
#
# Stop fires at the end of every turn, not only at the end of a session, so a
# task the session is still working on is told once and then left alone: the
# ids already told are kept per session under ~/.linggen/hook-state/, and the
# stop is blocked only for an id not told before. `stop_hook_active` (the host
# says this stop is already a continuation of a block) never blocks again.
#
# Bails silently on anything unexpected — an unreachable engine, a missing
# tool, an unwritable marker. A stop is never blocked on an error.

set -u
command -v jq   >/dev/null 2>&1 || exit 0
command -v curl >/dev/null 2>&1 || exit 0

input="$(cat 2>/dev/null || true)"
sid="$(printf '%s' "$input" | jq -r '.session_id // empty' 2>/dev/null || true)"
[ -n "$sid" ] || exit 0
[ "$(printf '%s' "$input" | jq -r '.stop_hook_active // false' 2>/dev/null || true)" = "true" ] && exit 0

# shellcheck source=./mcp.sh
hooks_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$hooks_dir/mcp.sh" 2>/dev/null || exit 0
# shellcheck source=./scope.sh
. "$hooks_dir/scope.sh" 2>/dev/null || true

cwd="$(printf '%s' "$input" | jq -r '.cwd // empty' 2>/dev/null || true)"
root=""
if [ -n "$cwd" ] && command -v session_root >/dev/null 2>&1; then
  root="$(session_root "$cwd" 2>/dev/null || true)"
fi
args="$(jq -nc --arg s "$sid" --arg c "$root" \
  '{held_by: $s} + (if ($c | length) > 0 then {scope_root: $c} else {} end)')"
out="$(mcp_call task_get "$args" 3)"
[ -n "$out" ] || exit 0
# The held tasks' ids, or the next todo's when none is held.
ids="$(printf '%s' "$out" | jq -r '.tasks[]?.id, (.next // empty)' 2>/dev/null || true)"
[ -n "$ids" ] || exit 0
reason="$(printf '%s' "$out" | jq -r '.reminder // empty' 2>/dev/null || true)"
[ -n "$reason" ] || exit 0

# Told before? Only an id not in this session's marker blocks. The marker is
# written before the block is printed; a marker that cannot be written means
# no block (otherwise every stop would be blocked again).
dir="${LINGGEN_DATA_DIR:-$HOME/.linggen}/hook-state/stop-tasks"
marker="$dir/$(printf '%s' "$sid" | tr -c 'A-Za-z0-9_-' '_')"
told="$(cat "$marker" 2>/dev/null || true)"
fresh=""
for id in $ids; do
  case "
$told
" in *"
$id
"*) ;; *) fresh="$fresh $id" ;; esac
done
[ -n "$fresh" ] || exit 0
mkdir -p "$dir" 2>/dev/null || exit 0
for id in $fresh; do printf '%s\n' "$id" >>"$marker" 2>/dev/null || exit 0; done
# A session's marker is not needed once the session is a week old.
find "$dir" -type f -mtime +7 -delete 2>/dev/null || true

jq -nc --arg r "$reason" '{decision: "block", reason: $r}'
