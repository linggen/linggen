#!/usr/bin/env bash
# Antigravity's hook adapter: the one place Antigravity's hook contract meets
# the plugin's own hooks. Registered in `.antigravity-plugin/hooks.json` for
# SessionStart and PreInvocation; it runs `autostart.sh` / `recall.sh` as they
# are and wraps what they print as `injectSteps` (Antigravity's way to add
# context). Contract: https://antigravity.google/docs/hooks
#
# The hooks' own logic stays in autostart.sh and recall.sh; nothing here forks
# it. Bails with `{}` on any failure — never blocks the session.
#
# PreInvocation fires before EVERY model call, and what it injects stays in
# the conversation. Recall therefore runs once per user message: the last
# message is remembered per conversation, and the same one is skipped.
#
# Not here: cwd stamping of memory writes (Antigravity's matchers name its own
# tools, not MCP ones) and the Stop-hook heat count (no session id is passed
# to recall, so it records nothing).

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

case "$event" in
  SessionStart)  session_start ;;
  PreInvocation) recall ;;
  *)             echo '{}' ;;
esac
