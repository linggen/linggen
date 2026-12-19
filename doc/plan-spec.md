---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Plan Spec

Redesign of the plan feature, aligned with Claude Code. Separates planning (read-only research) from execution, with user approval gates. Multi-model compatible.

**Plan mode is only for work that will change things** — writing code, writing docs, editing config or files. Questions, research, comparisons, recommendations, shopping and advice change nothing: they are answered directly, never planned.

**When to plan — as Claude Code does.** The model enters plan mode on its own before non-trivial implementation work: a new feature, a change to existing behavior, several valid approaches, an architectural choice, edits likely to touch more than two or three files, or unclear requirements. It skips plan mode for simple work: a few-line fix, one function with clear requirements, or a task the person has spelled out in detail. The prompt sections and the `EnterPlanMode` / `UpdatePlan` tool descriptions state these rules.

## Related docs

- `agentic-loop.md`: kernel loop, termination.
- `agent-spec.md`: syscall interface, permissions.
- `session.md` § Event categories: how the engine reports turn activity.
- `storage-spec.md`: session message persistence.

## Design principles

1. **Enforce at infrastructure, not model level.** Remove tools from the API call — don't trust the model to not call them.
2. **Plans are free-form markdown, not structured JSON.** Any model can write text. No JSON parsing for plan creation.
3. **Progress tracking is separate from planning.** `update_plan` is for execution-time task tracking, decoupled from plan mode.
4. **Session-inlined persistence.** Plans are stored as JSON messages in the session's `messages.jsonl`. No separate plan files — the session is the single source of truth. Context compaction handles token cost; compaction is skipped during plan execution.
5. **Short, self-contained plans.** Claude Code style: one recommended approach, a sentence or two of context, the files to change and functions to reuse, short numbered steps under a Steps heading, and a Verification section. No code listings or line numbers by default; real paths and names so the plan still works after the context is cleared.
6. **Unified flow.** No `PlanOrigin` enum — all plans use the same approval flow. Plan mode requires user initiation and approval.

## Changes from previous design

### Dropped

- `PlanOrigin` enum — single unified flow, no `ModelManaged` vs `UserRequested` distinction.
- Per-session plan persistence to separate files — now inlined in session `messages.jsonl`.
- Plan auto-resume (`load_latest_plan()`) — session resume replaces it.
- `plan_file_path` field — removed. No separate plan files.
- `generate_plan_filename()` — removed. No `~/.linggen/plans/` directory.
- Sidecar `.meta.json` files — removed.
- Stale `Planned` → `Executing` auto-promotion — no silent approval bypass.
- Implicit `ExitPlanMode` on a reply — a plan-mode reply without `ExitPlanMode` was turned into a plan (2026-10-22: a coffee-machine shortlist got Start building / Reject). Now it is an answer.
- Bash in plan mode — blocked entirely for safety.
- Task blocked in plan mode — now allowed so the model can delegate research to subagents for complex tasks (keeps main context clean).

### Kept

- `PlanUpdate` events.
- `update_plan` action for execution-time progress (separate feature).
- `plan_mode: bool` on engine.
- Status lifecycle: `Planned` → `Approved` → `Executing` → `Completed`. Also `Planned` → `Rejected`; a run that failed → `Failed`; a run the person stopped → `Planned` again.

### Added

- **`ExitPlanMode` tool** — model calls this when plan is ready, triggers approval.
- **Reply without `ExitPlanMode` is an answer** — the engine leaves plan mode, drops any unsubmitted draft, and shows and saves the text like any reply. Only `ExitPlanMode` submits a plan (CC-aligned).
- **Direct plan editing** — user can edit plan markdown before approving (Web UI: inline editor).
- **Approval UI** — inline: "Start building" / "Reject" / custom feedback. Web UI: approve endpoint with `clear_context` option.
- **Short plan prompts** — plan-mode prompt asks for a scannable plan: context, files, steps, Verification.
- **Compaction guard** — context compaction is skipped when plan status is `Approved` or `Executing`, ensuring the model retains full tool-result context during plan execution. A request the provider refuses as too long is compacted all the same (`session.md` § Compaction).

## Lifecycle

### Entry

1. `/plan <task>` command in Web UI (user-initiated).
2. Model emits `enter_plan_mode` → engine enters plan mode directly and runs the plan dispatch loop.

### Research phase

Tools available: `Read`, `Glob`, `Grep`, `WebSearch`, `WebFetch`, `AskUser`, `ExitPlanMode`, `Task`. `UpdatePlan` is not among them: the steps belong in the plan `ExitPlanMode` submits. A model that calls it anyway is told it is not available while planning, and nothing shows.

Tools blocked (removed from API call): `Write`, `Edit`, `Bash`, `lock_paths`, `unlock_paths`, `Skill`.

Model researches the codebase (directly or by delegating to a subagent via Task for complex tasks), then writes a self-contained markdown plan and calls `ExitPlanMode`. If the request turns out to change nothing, the model just answers; that reply ends plan mode. Delegation keeps the main agent's context clean — research results stay in the subagent's context, and only the analysis is returned.

### Approval

On submit the plan's checklist is extracted from its numbered step headings or its Steps list, so the model never writes the steps twice (`ExitPlanMode` still accepts a legacy `items` list, unadvertised). Editing the plan before approval rebuilds the checklist.

Inline approval (via AskUser bridge):
- **Start building** — approves the plan and begins execution.
- **Reject** — plan discarded.
- **Custom text** — user types feedback; model refines plan and re-submits.

Web UI approval (via `/api/plan/approve`):
- Passes `clear_context: bool` to choose whether to clear conversation history.
- Clear context → plan is sole context for execution. Keep context → full conversation retained.

While a plan waits, its agent's background-task ends wait behind it (`background-tasks-spec.md`). A message from the person that does not decide the plan lets them go; the plan card still approves or rejects the plan from the session's history.

### Execution

Plan text and its checklist are injected into the system prompt. Model executes with full tools and updates the existing checklist with `update_plan` as it goes, one item in progress at a time. Context compaction is skipped during execution to preserve tool-result context.

### Completion

When a run ends (typed chat, `agent_run`, a mission) and its plan is executing or approved with every checklist item done, the plan becomes `Completed` and a `PlanUpdate` goes out, so the block reads done. A partial checklist stays open for the next turn. An approved plan's execution also ends `Completed` and rewrites its saved plan message — `Failed` when its run failed, and `Planned` again when the person stopped it, so it can be approved again (a checklist already done stays `Completed`).

A checklist-only plan (`update_plan` with no plan text) shows its checklist as its text, rebuilt on every update; a real plan's text is kept.

## Progress tracking

`update_plan` remains as an independent feature — not coupled to plan mode. It follows Claude Code's todo rules:

- **Use** for file-changing work of three or more distinct steps, several tasks given at once, or other non-trivial changes. **Skip** for a single trivial step or a question.
- Exactly one item in progress; each marked completed the moment it is done, never batched; never completed while tests fail or work is partial — a new item names the blocker.
- Items are specific; stale ones are removed. Not available while planning.
- Each item has a title ("Run tests") and an optional **active form** ("Running tests"). While a plan is approved or executing, the in-progress item's active form is the run status line under the chat and its label in the checklist. Plans saved before the active form existed load unchanged.

Drives the task list UI. Both `plan_text` and `items` are optional — the model can update either or both.

## Storage

Plans are persisted as JSON messages in the session's `messages.jsonl`:

```json
{"type":"plan","plan":{"summary":"...","status":"planned","plan_text":"...","items":[...]}}
```

No separate plan files. The session is the single source of truth. On reload, the UI parses these messages and renders them as PlanBlock components via `tryRenderSpecialBlock`.

## Model compatibility

A plan is submitted only by `ExitPlanMode`, for every model: a model able to call `EnterPlanMode` can call `ExitPlanMode`. A plan-mode reply without it is an answer. If a model stops responding mid-plan (empty-response streak), the engine still finalizes what it gathered as a plan — a reliability bailout, not a reply.

Future: `capability_tier` config field to fine-tune per-model behavior (e.g., disabling `UpdatePlan` for small models).
