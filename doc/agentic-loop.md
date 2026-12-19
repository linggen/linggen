---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Agentic Loop

The kernel of linggen. Every agent run — chat, idle prompt, delegation — is one loop instance.

## Related docs

- `product-spec.md`: vision, OS analogy.
- `agent-spec.md`: delegation and the tool interface.
- `session.md`: IPC, message queue.

## Loop iteration

```
for iter in 0..step_limit {
    1. Check cancellation          → abort if cancelled
    2. Check user message queue    → inject into context if present
    3. Build context               → system prompt + history + observations
    4. Call model                  → streaming response
    5. Parse actions               → tool calls, delegation, done
    6. Execute actions             → dispatch tools, spawn subagents
    7. Feed observations           → results back into history
}
```

**Termination**: Done (plain text answer), EnterPlanMode, cancellation, or the step limit reached.

A reply the provider cut at its output limit runs none of its tool calls. If it was cut in words, the model is told to continue from where they stopped. If it was cut inside a tool call, the model is told so — the call was incomplete, nothing ran, make a smaller call — because "go on" cannot continue a call. After three cut replies in a row the turn ends as a failure of kind `output_cut` ("the model's output limit keeps cutting its answer"), saying which kind the last was, noted on the run as why it could not go on.

**Step limit.** A step is one model reply and the tool calls in it. A turn takes at most `agent.max_iters` steps (default 1000, the most the config allows), the same in every session, a coding one included (Hanli 2026-12-19: guidance and step budget the same for every session). A config from before that still holds `agent.coding_max_iters` has the larger of the two read as `max_iters`, and it is not written again. A turn that ends at its limit is not a failure and its request was fine: it says it reached its limit of N steps and can be continued in the same session, and its run carries that as the typed reason `step_limit` in `cannot_run` (`mcp-spec.md` § Model readiness), its work kept for the turn that continues it.

Same loop for all execution types: user chat, idle prompt, delegation.

**Implementation**: `engine/mod.rs` → `run_agent_loop()`

## User message queue (interrupt)

While the loop runs, users can send messages. These are queued per-agent.

At the **top of each iteration**, the engine checks the queue. If present, messages are injected into context. The model then decides:

| User says | Model decides |
|:----------|:-------------|
| "cancel" | Stop loop, report progress |
| "wait" | Pause, ask what's up |
| "change to X" | Adapt plan, continue |
| "progress?" | Report status, continue |

This is **cooperative interruption** — the loop yields at each iteration boundary. The model handles all interrupt logic, no hardcoded signal handlers.

Messages are queued per-agent and checked at each iteration boundary via an interrupt channel.

Two exceptions leave the running turn alone — the message waits and runs when the run ends: an **open question** (AskUser or a permission prompt) is never cancelled by a message, and a session bound to a skill declaring `queue: after-turn` never interrupts (`skill-spec.md` § Queue).

## Closing question

A skill declaring `closing-ask` hands each turn its question in its tools' results (`ask`). When the model ends a turn on text without asking it, the loop calls AskUser itself (recorded like the model's own call) and continues with the answer; unanswered, the run ends. At most once per question. See `skill-spec.md` § Closing question; `engine/closing_ask.rs`.

## Cancellation (signals)

- Checked at loop entry and before/after each tool execution.
- `cancel_run_tree()` cascades to all descendants.
- Run status persisted (`running` → `cancelled`).
- User can also cancel via message queue (model decides to stop gracefully).

**Implementation**: `engine/agent/mod.rs` → `is_run_cancelled()`, `cancel_run_tree()`

## Context management

- Context is built from system prompt + conversation history + tool observations.
- Before each model call, a context past the trigger (the window less a headroom) is compacted: old tool results are replaced by a placeholder first; if still over, one model-written summary replaces the older messages and is written into the session. A failed summary leaves the messages as they were — there is no deterministic fallback, and no message is kept for its importance. See `session.md` § Compaction.
- A request the provider refuses as too long is compacted and sent once more; three compactions in a turn that refill at once end the turn.
- `/compact [focus]` command forces compaction regardless of budget. Optional focus parameter guides the summarizer to emphasize specific topics, beside the standing `agent.compact_instructions` (`session.md` § Compaction).
- Tool results are trimmed to fit within limits.
- The read cache (`Read`/`Grep`/`Glob`) is dropped after any other tool runs — a Write, a shell command or a skill tool may have changed what the reads saw.

## Guardrails

The loop includes gates and streak detection:

- **Permission gate** — tools are checked against the effective path-mode grant, path zones, and deny/ask rules. See `permission-spec.md`.
- Empty search results → nudge to broaden query.
- Redundant tool calls → nudge to try different approach.
- Invalid JSON parsing → retry hint.
- Repetition detection → loop breaker prompt.
