---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Agentic Loop

The kernel of Linggen. A chat turn, a mission, a delegated run and a
subagent all run the same loop (`engine/mod.rs` `run_agent_loop`).

## Related docs

- `agent-spec.md`: tools and delegation.
- `session.md`: how a turn is set up, the message queue, compaction.
- `plan-spec.md`: plan mode.

## Loop iteration

```
until the turn ends, at each step:
    1. Step limit reached?         → end, resumable
    2. Take in run notices         → background work that ended, plan progress
    3. Cancelled?                  → end
    4. Take in the person's messages that wait for this turn
    5. Compact the context if it is past the trigger
    6. Call the model              → streamed reply
    7. Run its tool calls          → results back into the context
```

**What ends a turn:** a reply with no tool call, a submitted plan or a
request for plan mode, cancellation, the step limit, a failure the model
chain cannot get around, or a guardrail below.

**Step limit.** A step is one model reply and the tool calls in it. A turn
takes at most `agent.max_iters` steps (default 1000, the most the config
allows), the same in every session, a coding one included (Hanli
2026-12-19). Reaching it is not a failure: the turn says it reached its limit
of N steps and can be continued in the same session, and its run carries the
typed reason `step_limit` in `cannot_run` (`mcp-spec.md` § Model readiness).
An old config's `agent.coding_max_iters` is read into `max_iters`, the larger
of the two.

**A reply cut at the output limit** runs none of its tool calls. Cut in
words, the model is told to go on from where it stopped. Cut inside a tool
call, it is told the call was incomplete and nothing ran, so make a smaller
one: "go on" cannot continue a call. After three cut replies in a row the
turn fails as `output_cut`, saying which kind the last was.

## User message queue (interrupt)

A person can write while the loop runs. The message waits, joins at the next
step, and the model decides what it means: stop, change course, or report and
go on. No code reads the words. Steer takes it in sooner, moving a running
foreground command or subagent to the background.

Two cases leave the running turn alone: an open question (AskUser or a
permission prompt) is never cancelled by a message, and a skill that declares
`queue: after-turn` has messages wait for the whole turn (`skill-spec.md` §
Queue). See `session.md` § Message queue.

## Closing question

A skill declaring `closing-ask` hands each turn its question in its tools'
results. When the model ends on text without asking it, the loop calls AskUser
itself and goes on with the answer; unanswered, the run ends. At most once per
question. See `skill-spec.md` § Closing question.

## Cancellation (signals)

Checked at every step and around each tool call. Stopping a run stops its
descendants, but not its background tasks (`background-tasks-spec.md`). The
run is recorded as `cancelled`. (`engine/agent/runs_api.rs`)

## Context management

- Past the trigger, old tool results are replaced by a placeholder; if that is
  not enough, one model-written summary replaces the older messages. A summary
  that fails leaves the messages as they were. `session.md` § Compaction
  decides the sizes, the cut, `/compact [focus]`, and what happens when a
  provider refuses a request as too long.
- Tool results are trimmed to a budget.
- `Read`, `Grep` and `Glob` results are reused within a turn until any other
  tool runs: a write, a shell command or a skill tool may have changed what
  they saw.

## Guardrails

- **Permission gate.** Every call is judged before it runs (`permission-spec.md`).
- **Searches that keep finding nothing** and **the same read repeated**: the
  model is nudged to try something else.
- **The same reply repeated**: one nudge, then the turn ends with a message.
- **Empty replies**: three in a row end the turn with a message, six for a
  reasoning model.
- **A tool call that does not parse** (models without native tools): a hint to
  retry, then the turn ends.
- **Tasks still held** when a delegated run ends: it is reminded once.
