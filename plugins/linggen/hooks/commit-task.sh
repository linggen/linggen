#!/usr/bin/env bash
# PostToolUse hook (Bash; Claude Code and Codex) installed by the linggen plugin: a commit whose
# message names a task in a trailer line moves that task on.
#
#   Task: <id>         the task gets `[YYYY-MM-DD HH:MM] commit <sha7> <subject>` and turns
#                      active
#   Task: <id> close   the same line, and the task is closed
#
# The store reads the trailers and acts (`memory_upkeep op=task_commit`,
# `ops/tasks.rs` in the engine); this hook only forwards the commit. It runs
# on every Bash call, so it leaves at once unless the command ran `git commit`
# and the last commit's message has a `Task:` line. The same commit sent
# twice (a failed or amended commit leaves HEAD where it was) is written once:
# the store checks the hash.
#
# Known limit: the commit is read from the session's cwd. A command that
# commits elsewhere (`git -C <dir> commit`, `cd <dir> && git commit`) reads
# that cwd's HEAD instead — usually no `Task:` line, so nothing happens.
#
# Bails silently on anything unexpected — never blocks the session.

set -u
input="$(cat 2>/dev/null || true)"
case "$input" in *"git commit"*|*"git -c "*commit*) ;; *) exit 0 ;; esac
command -v jq >/dev/null 2>&1 || exit 0
command -v git >/dev/null 2>&1 || exit 0

command="$(printf '%s' "$input" | jq -r '.tool_input.command // empty' 2>/dev/null || true)"
case "$command" in *"git "*commit*) ;; *) exit 0 ;; esac
cwd="$(printf '%s' "$input" | jq -r '.cwd // empty' 2>/dev/null || true)"
sid="$(printf '%s' "$input" | jq -r '.session_id // empty' 2>/dev/null || true)"
# Codex runs a hook in the session's cwd; its input may leave `cwd` out.
[ -n "$cwd" ] || cwd="$PWD"
[ -d "$cwd" ] || exit 0

head="$(git -C "$cwd" log -1 --format='%H%n%B' 2>/dev/null || true)"
sha="$(printf '%s\n' "$head" | head -n 1)"
message="$(printf '%s\n' "$head" | tail -n +2)"
[ -n "$sha" ] || exit 0
printf '%s\n' "$message" | grep -qiE '^[[:space:]]*task:' || exit 0

# shellcheck source=./mcp.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/mcp.sh" 2>/dev/null || exit 0
# The committing session goes along: a task another session has active is not
# moved by this commit (the store's claim, `ops/memory/claim.rs`). No session id,
# no stamp: the store reads the commit as the person's.
writer="$(jq -nc --arg w "$sid" --arg h "${LINGGEN_CLIENT:-claude-code}" \
  'if $w == "" then {} else {writer_session: $w, writer_host: $h} end' 2>/dev/null)" || exit 0
[ "$writer" = "{}" ] || writer="$(mcp_taken memory_upkeep "$writer")"
args="$(jq -nc --arg m "$message" --arg s "$sha" --argjson w "$writer" '
  {op: "task_commit", message: $m, sha: $s} + $w' 2>/dev/null)" || exit 0
out="$(mcp_call memory_upkeep "$args" 5)"
[ -n "$out" ] || exit 0

# Say what moved, and what another session holds, in lines the agent sees.
said="$(printf '%s' "$out" | jq -r '
  [.tasks[]? | select(.action == "advanced" or .action == "closed") | "\(.id) \(.action)"] | join(", ")
' 2>/dev/null || true)"
held="$(printf '%s' "$out" | jq -r '[.tasks[]? | select(.action == "held") | .note] | join(" ")' 2>/dev/null || true)"
[ -n "$said" ] || [ -n "$held" ] || exit 0
ctx=""
[ -z "$said" ] || ctx="Linggen recorded commit ${sha:0:7} on task: $said."
[ -z "$held" ] || ctx="${ctx:+$ctx }Linggen did not record commit ${sha:0:7} on a task: $held"
jq -nc --arg ctx "$ctx" '{
  hookSpecificOutput: { hookEventName: "PostToolUse", additionalContext: $ctx }
}'
