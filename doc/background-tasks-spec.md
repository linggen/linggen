---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Background tasks

Work an agent starts and does not wait for: a long shell command or a
subagent. It runs beside the chat, never in front of it.

## Related docs

- `session.md` § Message queue: queued messages and Steer.
- `agent-spec.md`: delegation (`Task`) and `Bash`.

## Rules

1. **Never blocks the chat.** A turn that started background work ends when
   its reply is written. The person keeps talking, and the agent is not "busy"
   because a task is running.
2. **Ends as a turn.** When a task finishes, fails or is stopped, the agent
   is told in a new turn: who started it, how it ended, a short summary, where
   the full output is.
   - Only the agent that started it is told. A subagent's own task never
     starts a turn of the session (rule 6).
   - Each end is told once, when the task's own work ends.
   - Beside an open live talk of that agent, the end does not wait for the
     talk. A note beside its turn has the text side tell the voice
     (`session.md` § Two sides and the shared view).
   - While the agent's plan waits for approval, its task ends wait too. They
     are told once the plan is approved or rejected, or the person writes on
     without deciding, as in Claude Code.
3. **Visible and in the person's hands.** Every background task of the
   session is listed while it runs and after it (the newest 20 that ended):
   what it is, how long it has run, its latest activity, how it ended. The
   person can stop any running task there. That never stops the turn or other
   tasks, and Stop on the turn never stops background tasks.
4. **One list, one surface.** The subagent pane shows the session's tasks and
   subagents together, each once: running on top, ended folded below. A row
   opens its detail in the same pane: a subagent's chat, or a shell task's
   command, status and output tail. A subagent also shows its context window.
   The pane stays open while something runs, and closes a few seconds after
   the last one ends unless the person is reading it. When it is closed, the
   chat header shows how many run and opens it at the list.
5. **What ends them.** Finishing, the person's stop, the agent's own stop,
   Clear or delete of the session, an engine restart. A restart leaves a task
   *interrupted*, not failed. Clear and delete stop the tasks first and tell
   no agent.
6. **A subagent waits for its own work.** A delegated run does not end while
   its own background shells or subagents run: each end comes in as its next
   turn, and its last reply is its result. So its caller never hears only
   "started in the background". Stop on the subagent, or on its caller, stops
   its own tasks with it.

## Kinds

| Kind | How it starts |
|:-----|:--------------|
| Shell | `Bash` with `run_in_background`, or moved by its foreground limit or Steer |
| Subagent | `Task` with `run_in_background`, or moved by Steer |

An agent works on what it started with `TaskList`, `TaskOutput`,
`SendMessage` and `TaskStop`. The session's agent owns its tasks by name, so a
later turn still reaches them; a subagent owns its own. A subagent starts with
its parent's path grants and asks the person for more only when its parent
could.

## Engine restart

An agent restarts the engine it runs in on a new build with `ling restart`
(`cli.md`). Every session whose turn the restart interrupts goes on
afterwards, not only the one that asked:

1. **Wait first.** The engine waits for other sessions' turns to finish: two
   minutes by default, ten at most. A `/restart` the person types does not
   wait.
2. **Remember who.** It records each session with a running turn or running
   background work, each task's owner, and the messages queued anywhere.
   Missions are left to their catch-up. Then a detached helper swaps the
   build, restarts, and rolls back if the new engine is not healthy. A message
   that arrives after the record joins its queue instead of starting a turn.
   If the helper never stops the engine, the record goes, those messages are
   sent as they came, and the caller is told the restart did not happen.
3. **Say what happened.** Each recorded session gets a turn: the old and new
   version, healthy or rolled back, which background tasks ended, and that its
   last step may not have finished, so check before redoing anything that
   changes things. Idle sessions, old Claude sessions (`session.md` § Old
   Claude sessions) and a live talk are not continued. Each record runs once,
   also after a crash. A turn that cannot be kept is tried three times; then
   what was not delivered is kept in `restart/unrecovered-<time>.json` and
   Yinyue tells the person, so a later restart is never refused for it.
4. **Judge the queue.** Messages the person had queued go in order to the
   agent that continues. Whether one was already handled is unknown, so the
   agent checks the conversation and the current state first. It neither
   replays them blindly nor stops to ask.

## Native sessions

A background shell is a child process of the engine. Its output goes to a file
in the session's folder; the list shows the tail. A background subagent runs on
its own engine like any delegation, but the parent's call returns at once with
the task's id.

### Moved at the foreground limit

A foreground `Bash` still running at `timeout_ms` (default 120,000 ms, at most
600,000) becomes a shell task. The call returns the task id, the output file
and the output so far. This holds for a subagent's Bash too. If the session
cannot keep the task, the command is killed and the call says why. Cancel still
kills a foreground command; after the move, stop the task.

### Moved by Steer

Steer on a queued message (`session.md` § Message queue) moves the turn's
running foreground work here, as Claude Code does. A foreground `Bash` that
does not end within a second becomes a shell task; a foreground `Task` becomes
a subagent task that Stop on the turn no longer stops. Nothing else moves, and
a subagent's own work never moves on its parent's Steer.
