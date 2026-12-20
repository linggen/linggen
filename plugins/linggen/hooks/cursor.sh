#!/usr/bin/env bash
# Cursor's hook adapter. One script, two events, registered in ~/.cursor/hooks.json
# by scripts/cursor.sh:
#
#   sessionStart          core memory plus the task rules, as additional_context.
#                         Cursor loads no rules file before this hook, so the
#                         rules ride in every start (autostart.sh, when the
#                         plugin root is under ~/.cursor).
#   afterShellExecution   a git commit whose message has a Task: line is
#                         forwarded to the store (commit-task.sh). Cursor does
#                         not deliver additional_context from this event; the
#                         task row is the record.
#
# Input is Cursor's hook JSON on stdin (https://cursor.com/docs/hooks). Output
# is one JSON object. A failure prints {} and never blocks the session.

set -u
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/.." && pwd)"
input="$(cat 2>/dev/null || true)"
command -v jq >/dev/null 2>&1 || { echo '{}'; exit 0; }
[ -n "$input" ] || { echo '{}'; exit 0; }
printf '%s' "$input" | jq -e 'type == "object"' >/dev/null 2>&1 || { echo '{}'; exit 0; }

event="$(printf '%s' "$input" | jq -r '.hook_event_name // .hookEventName // empty' 2>/dev/null || true)"
if [ -z "$event" ]; then
  if printf '%s' "$input" | jq -e 'has("command")' >/dev/null 2>&1; then
    event=afterShellExecution
  else
    event=sessionStart
  fi
fi

session_start() {
  local cwd out ctx
  cwd="$(printf '%s' "$input" | jq -r '.cwd // .workspace_roots[0] // empty' 2>/dev/null || true)"
  out="$(jq -nc --arg c "$cwd" '{cwd: $c}' \
    | PLUGIN_ROOT="$root" CLAUDE_PLUGIN_ROOT="$root" "$here/autostart.sh" 2>/dev/null)" || true
  ctx="$(printf '%s' "$out" | jq -r '.hookSpecificOutput.additionalContext // empty' 2>/dev/null || true)"
  if [ -z "$ctx" ]; then echo '{}'; return; fi
  jq -nc --arg c "$ctx" '{additional_context: $c}' || echo '{}'
}

# The store records the commit. This event's stdout is not shown to the agent.
# It goes with no session: Cursor's task writes are held by its MCP session,
# which the door stamps (src/server/mcp/session.rs) and this hook cannot
# know — the conversation id would be another session, and the store would
# hold the commit off Cursor's own active task.
commit_task() {
  local translated
  translated="$(printf '%s' "$input" | jq -c '{
    tool_input: {command: (.command // "")},
    cwd: (.cwd // .workspace_roots[0] // "")
  }' 2>/dev/null)" || { echo '{}'; return; }
  printf '%s' "$translated" | LINGGEN_CLIENT=cursor "$here/commit-task.sh" >/dev/null 2>&1 || true
  echo '{}'
}

case "$event" in
  sessionStart)          session_start ;;
  afterShellExecution)   commit_task ;;
  *)                     echo '{}' ;;
esac
