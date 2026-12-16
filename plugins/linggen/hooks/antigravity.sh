#!/usr/bin/env bash
# Antigravity's hook adapter: the one place Antigravity's hook contract meets
# the plugin's own hooks. Registered in `.antigravity-plugin/hooks.json` for
# SessionStart, PreInvocation, PreToolUse, PostToolUse and Stop. It translates their
# payloads to the shared hooks and back. Contract: https://antigravity.google/docs/hooks
#
# The shared hooks decide what to stamp and when to remind; this adapter only
# translates. Bails with `{}` on any failure — never blocks the session.
#
# PreInvocation fires before EVERY model call, and what it injects stays in
# the conversation. Recall therefore runs once per user message: the last
# message is remembered per conversation, and the same one is skipped.
#

set -u
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
input="$(cat 2>/dev/null || true)"
command -v jq >/dev/null 2>&1 || { echo '{}'; exit 0; }

event="$(printf '%s' "$input" | jq -r '.hookEventName // empty' 2>/dev/null || true)"
cwd="$(printf '%s' "$input" | jq -r '.cwd // empty' 2>/dev/null || true)"
conv="$(printf '%s' "$input" | jq -r '.conversationId // empty' 2>/dev/null || true)"

emit() { # $1 text — one system message, or nothing
  if [ -z "$1" ]; then echo '{}'; return; fi
  jq -nc --arg t "$1" '{injectSteps: [{systemMessage: {systemMessage: $t}}]}'
}

session_start() {
  # PLUGIN_ROOT is set by Antigravity for plugin hooks; the path tells
  # autostart.sh the host (`*/.gemini/*`).
  local out
  out="$(jq -nc --arg c "$cwd" '{cwd: $c}' \
    | PLUGIN_ROOT="${PLUGIN_ROOT:-$(cd "$here/.." && pwd)}" "$here/autostart.sh" 2>/dev/null)" || true
  emit "$(printf '%s' "$out" | jq -r '.hookSpecificOutput.additionalContext // empty' 2>/dev/null || true)"
}

recall() {
  local prompt seen_dir seen sum out
  prompt="$(printf '%s' "$input" | jq -r '.lastUserInput // empty' 2>/dev/null || true)"
  [ -n "$prompt" ] || { echo '{}'; return; }
  seen_dir="${TMPDIR:-/tmp}/linggen-antigravity-$(id -u)"
  mkdir -p "$seen_dir" 2>/dev/null || true
  seen="$seen_dir/${conv//[^A-Za-z0-9_-]/}"
  sum="$(printf '%s' "$prompt" | cksum)"
  if [ -n "$conv" ] && [ "$(cat "$seen" 2>/dev/null || true)" = "$sum" ]; then echo '{}'; return; fi
  [ -n "$conv" ] && printf '%s' "$sum" > "$seen" 2>/dev/null
  out="$(jq -nc --arg p "$prompt" --arg c "$cwd" '{prompt: $p, cwd: $c}' \
    | LINGGEN_CLIENT=antigravity "$here/recall.sh" 2>/dev/null)" || true
  emit "$out"
}

stamp() {
  local name args translated out updated
  [ -n "$conv" ] || { echo '{}'; return; }
  name="$(printf '%s' "$input" | jq -r '.toolCall.name // empty' 2>/dev/null)" || { echo '{}'; return; }
  case "$name" in
    call_mcp_tool)
      name="$(printf '%s' "$input" | jq -r '.toolCall.args.ToolName // empty' 2>/dev/null)" || { echo '{}'; return; }
      args="$(printf '%s' "$input" | jq -c '.toolCall.args.Arguments | select(type == "object")' 2>/dev/null)" || { echo '{}'; return; }
      ;;
    mcp_*)
      # Eager names contain a server prefix; preserve the memory/task suffix.
      name="$(printf '%s' "$input" | jq -r '.toolCall.name | capture("(?<tool>memory_add|memory_update|memory_delete|memory_search|memory_upkeep|task_get)$").tool // empty' 2>/dev/null || true)"
      args="$(printf '%s' "$input" | jq -c '.toolCall.args | select(type == "object")' 2>/dev/null)" || { echo '{}'; return; }
      ;;
    *) echo '{}'; return ;;
  esac
  [ -n "$name" ] && [ -n "$args" ] || { echo '{}'; return; }
  translated="$(jq -nc --arg n "$name" --arg c "$cwd" --arg s "$conv" --argjson a "$args" '{tool_name:$n, tool_input:$a, cwd:$c, session_id:$s}')" || { echo '{}'; return; }
  out="$(printf '%s' "$translated" | LINGGEN_CLIENT=antigravity "$here/stamp-cwd.sh" 2>/dev/null)" || { echo '{}'; return; }
  updated="$(printf '%s' "$out" | jq -c '.hookSpecificOutput.updatedInput | select(type == "object")' 2>/dev/null || true)"
  [ -n "$updated" ] || { echo '{}'; return; }
  if [ "$(printf '%s' "$input" | jq -r '.toolCall.name')" = call_mcp_tool ]; then
    jq -nc --argjson a "$updated" '{overwrite:{Arguments:$a}}' || echo '{}'
  else
    jq -nc --argjson a "$updated" '{overwrite:$a}' || echo '{}'
  fi
}

commit_task() {
  local translated out context result
  [ "$(printf '%s' "$input" | jq -r '.toolCall.name // empty' 2>/dev/null)" = run_command ] || { echo '{}'; return; }
  translated="$(printf '%s' "$input" | jq -c '{tool_input:{command:(.toolCall.args.CommandLine // "")}, cwd:(.cwd // ""), session_id:(.conversationId // "")}')" || { echo '{}'; return; }
  out="$(printf '%s' "$translated" | LINGGEN_CLIENT=antigravity "$here/commit-task.sh" 2>/dev/null)" || { echo '{}'; return; }
  context="$(printf '%s' "$out" | jq -r '.hookSpecificOutput.additionalContext // empty' 2>/dev/null || true)"
  [ -n "$context" ] || { echo '{}'; return; }
  result="$(printf '%s' "$input" | jq -r '.result // empty' 2>/dev/null || true)"
  jq -nc --arg r "$result" --arg c "$context" '{overwriteResult: (if $r == "" then $c else $r + "\n\n" + $c end)}' || echo '{}'
}

stop() {
  local translated out
  translated="$(printf '%s' "$input" | jq -c '{session_id: (.conversationId // ""), stop_hook_active: (.continuationActive // false)}' 2>/dev/null)" || { echo '{}'; return; }
  out="$(printf '%s' "$translated" | "$here/stop-tasks.sh" 2>/dev/null)" || { echo '{}'; return; }
  [ -n "$out" ] || { echo '{}'; return; }
  printf '%s' "$out" | jq -c 'if .decision == "block" and (.reason | type == "string") then {decision:"continue", reason:.reason} else {} end' 2>/dev/null || echo '{}'
}

case "$event" in
  SessionStart)  session_start ;;
  PreInvocation) recall ;;
  PreToolUse)    stamp ;;
  PostToolUse)   commit_task ;;
  Stop)          stop ;;
  *)             echo '{}' ;;
esac
