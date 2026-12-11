#!/usr/bin/env bash
# Offer recall to the caller of a host subagent. Never change the call or
# decide its permission. Linggen's agent_run recalls in its own session.
set -u
[ "${LINGGEN_DELEGATE:-1}" = 0 ] && exit 0
command -v jq >/dev/null 2>&1 || exit 0
input="$(cat)"
query="$(printf '%s' "$input" | jq -er '
  select(.tool_name == "Agent" or .tool_name == "Task") |
  .tool_input.prompt | select(type == "string" and length >= 40 and test("\\s")) | .[:2000]
' 2>/dev/null)" || exit 0
cwd="$(printf '%s' "$input" | jq -r '.cwd // empty' 2>/dev/null)" || exit 0
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)" || exit 0
. "$here/scope.sh" 2>/dev/null || exit 0
scope=""
if [ -n "$cwd" ]; then
  scope="$(session_root "$cwd" 2>/dev/null)" || exit 0
fi
args="$(jq -nc --arg q "$query" --argjson l "${LINGGEN_DELEGATE_LIMIT:-3}" --arg c "$scope" '
  {op:"recall", delegated:true, query:$q, limit:$l, skip_if_warming:true}
  + (if ($c | length) > 0 then {scope_root:$c} else {} end)
' 2>/dev/null)" || exit 0
if [ -n "${LINGGEN_SEARCH_CMD:-}" ]; then
  out="$("$LINGGEN_SEARCH_CMD" memory_upkeep "$args" "${LINGGEN_RECALL_TIMEOUT:-3}" 2>/dev/null)" || exit 0
else
  command -v curl >/dev/null 2>&1 || exit 0
  . "$here/mcp.sh" 2>/dev/null || exit 0
  out="$(mcp_call memory_upkeep "$args" "${LINGGEN_RECALL_TIMEOUT:-3}")" || exit 0
fi
[ -n "$out" ] || exit 0
# The words and the line format are memory's (`ops::reminders`, the block of
# a `delegated` recall); this hook prints the block, unless every row it
# names is already in the brief.
block="$(printf '%s' "$out" | jq -r --argjson input "$input" '
  select(type == "object" and (.block | type) == "string" and (.block | length) > 0)
  | select([.rows[]?.id | select(type == "string") | . as $id | $input.tool_input.prompt | contains($id) | not] | any)
  | .block
' 2>/dev/null)" || exit 0
[ -n "$block" ] || exit 0
jq -nc --arg b "$block" '
  {hookSpecificOutput: {hookEventName:"PreToolUse", additionalContext:$b}}
' 2>/dev/null || exit 0
exit 0
