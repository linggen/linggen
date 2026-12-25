---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Plan Spec

Plan mode separates research from the work, with the person's yes between
them. It follows Claude Code and works with any model.

**Plan mode is only for work that will change things**: code, docs, config or
files. Questions, research, comparisons, shopping and advice change nothing;
they are answered directly, never planned.

**When to plan.** The model enters plan mode by itself before non-trivial
work: a new feature, a change to existing behavior, several valid approaches,
an architectural choice, edits to more than two or three files, or unclear
requirements. It skips it for a few-line fix, one function with clear
requirements, or a task the person spelled out.

## Related docs

- `agentic-loop.md`: the loop and how a turn ends.
- `agent-spec.md`: tools and permissions.
- `session.md` § Event categories: how the engine reports turn activity.
- `storage-spec.md`: message persistence.

## Design principles

1. **Enforce in the engine, not by asking the model.** Tools that change
   things are left out of the call.
2. **Plans are free-form markdown.** Any model can write text.
3. **Progress is separate from planning.** `UpdatePlan` tracks work with or
   without plan mode.
4. **The session is the single source of truth.** A plan is a message in the
   session's `messages.jsonl`; there are no plan files.
5. **Short, self-contained plans.** One recommended approach, a sentence or
   two of context, the files to change and functions to reuse, numbered steps
   under a Steps heading, and a Verification section. Real paths and names, no
   code listings.
6. **One flow.** Every plan is approved by the person the same way; nothing
   starts by itself.

## Lifecycle

`Planned` → `Approved` → `Executing` → `Completed`. Also `Planned` →
`Rejected`; a run that failed → `Failed`; a run the person stopped → `Planned`
again.

### Entry

The model calls `EnterPlanMode`. Its run ends there and planning runs as a run
of its own on the same task. A person asks for a plan in words; `/plan <task>`
reaches the model as such a request.

### Research phase

Offered: `Read`, `Glob`, `Grep`, `WebSearch`, `ImageSearch`, `VideoSearch`,
`WebFetch`, `AskUser`, `Task` and `ExitPlanMode`. `Write`, `Edit`, `Bash`,
`Skill` and `UpdatePlan` are not. `Task` lets a subagent do the reading, so the
planner's context stays clean.

The model writes the plan and calls `ExitPlanMode`. Only that submits a plan. A
reply without it is an answer: the engine leaves plan mode, drops the draft and
shows the text. One exception: when a model stops answering mid-plan, the
engine submits what it had gathered.

### Approval

The checklist is taken from the plan's numbered step headings or its Steps
list, so the model never writes the steps twice.

The plan card offers **Start building**, **Reject** and **Edit**. Editing the
markdown rebuilds the checklist. To ask for changes, the person writes an
ordinary message. The conversation is kept when a plan is approved.

While a plan waits, its agent's background-task ends wait behind it
(`background-tasks-spec.md`). A message that does not decide the plan lets them
go; the card still works from the session's history.

### Execution

The plan and its checklist are in the system prompt. The model works with its
full tools and updates the checklist with `UpdatePlan`, one item in progress at
a time. Compaction is skipped while a plan is approved or executing, so the
model keeps its tool results; a request the provider refuses as too long is
compacted all the same (`session.md` § Compaction).

### Completion

An approved plan's run ends `Completed`, also with items left open; `Failed`
when it failed; `Planned` again when the person stopped it, so it can be
approved again. A plan updated in any other run completes when every item is
done; a partial checklist stays open for the next turn.

## Progress tracking

`UpdatePlan` works without plan mode and drives the task list on screen. It
follows Claude Code's todo rules:

- **Use** it for file-changing work of three or more steps, several tasks at
  once, or other non-trivial changes. **Skip** it for one trivial step or a
  question.
- One item in progress. Each is marked done the moment it is done, never while
  tests fail or work is partial; a new item names the blocker.
- An item has a title ("Run tests") and may have an **active form** ("Running
  tests"), shown as the status line while it is in progress.

A checklist with no plan text shows the checklist as its text.

## Limits

- A subagent's plan is its own, never the session's.
- A live voice has no plan mode.
