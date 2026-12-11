---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Background tasks

Work an agent starts and does not wait for: a long shell command, a
subagent. It runs beside the chat, never in front of it.

## Related docs

- `session.md` § Message queue: queued messages and Steer.
- `agent-spec.md`: delegation (`Task`) and `Bash`.

## Rules

1. **Never blocks the chat.** A turn that started background work ends when
   its reply is written. The person keeps talking; their messages start
   turns as usual. The agent is not "busy" because a task is running.
2. **Ends as a turn.** When a task finishes, fails or is stopped, the agent
   is told in a new turn of its own (who started it, how it ended, a short
   summary, where the full output is). No person's message is needed. Only
   the agent that started it is told: a subagent's own task never starts a
   turn of the session; its end is told to the subagent, as a turn of its
   run (rule 6). Beside an open live talk of that agent, the end is told
   without waiting for the talk: its turn stands beside the talk (the turn
   lock alone, as typed words do), its notice is still kept as a row as it
   came. As its turn starts, while a talk with a voice is still open, a note
   beside that turn (never the row) tells the text side the voice is talking,
   so it tells her the result with `tell_voice` (`live_talk/watch.rs`
   `task_end_beside_the_talk`, `note_beside_the_talk`;
   `session.md` § Two sides and the shared view). A task a spoken ask handed
   over is not told done to her while it runs on. Each
   end is told once, when the task's own work ends — never later for work it
   started that runs on, and never lost to the list marking it interrupted. While the agent's plan waits for the person's approval,
   its task ends wait too, and are told after the plan is approved or
   rejected, or once the person writes on without deciding — as Claude Code
   holds them behind its plan prompt.
3. **Visible and in the person's hands.** Every background task of the
   session is listed while it runs and for a while after: what it is, how
   long it has run, its latest output or activity, how it ended. Any
   running task can be stopped from the list. Stopping one never stops the
   turn or the other tasks; Stop on the turn never stops background tasks.
4. **One list, one surface.** One session task list. The
   subagent pane shows it together with the session's subagents, each item
   once (a background subagent is one row, not a task and a subagent):
   running on top, ended folded below. A row opens its detail in the same
   pane — a subagent's rich chat view, or a shell or watch task's command,
   status and output tail — and back returns to the list. A subagent's row
   and detail show its context window, as the chat header shows the main
   one's. A long task
   does not hold the pane open; when the pane is closed, the chat header
   shows how many run and opens the pane, at the list.
5. **What ends them.** Finishing, the person's stop, the agent's own stop,
   Clear or delete of the session, an engine restart. A task the engine
   restart ended is listed as interrupted, not as failed. Clear and delete
   stop a session's tasks before the session is cleared or removed, and
   their ends are told to no agent.
6. **A subagent waits for its own work.** A delegated run does not end
   while its own background shells or subagents still run: when its loop
   would end, it waits on its notices, and each end comes in as its next
   turn. It ends once nothing of its own runs, and that last reply is its
   result to the agent that started it — a foreground `Task` returns it, a
   background one's end notice carries it. Its caller never hears only
   "started in the background". Stop on the subagent (or on its caller)
   stops its own tasks with it. As Claude Code.

## Kinds

| Kind | How it starts |
|:-----|:--------------|
| Shell | `Bash` with `run_in_background`, or moved by its foreground limit or Steer |
| Subagent | `Task` with `run_in_background` |

An agent lists, reads, messages and stops what it started with tools
of its own (`TaskList`, `TaskOutput`, `SendMessage`, `TaskStop`). The session's agent owns its tasks by name, so a later
turn still reaches them; a subagent owns its own, their ends are told to
it alone, and it runs until they have ended (rule 6). A subagent starts with its parent's path grants and asks the
person for more only when its parent could.

## Engine restart

An agent restarts the engine it runs in on a new build with `ling restart`
(`cli.md`). Every session whose turn the restart interrupts continues
afterwards, not only the one that asked:

1. **Wait first.** The engine waits up to two minutes for other sessions'
   turns to finish, so ideally only the caller is interrupted.
2. **Remember who.** It records each session with a running turn or running
   background work (missions excepted: their catch-up covers them), the
   owner of each background task and
   the messages queued in any session, then a detached helper swaps the
   build, restarts, and rolls back if the new engine is not healthy. A
   message sent after that record joins its queue instead of a turn — a
   person's (any surface), a task's end, or a turn of Yinyue's, also one
   still waiting for its place in line. A queued message is kept in the
   chat before it leaves the queue. If the helper never stops the engine
   (the swap failed first), the engine goes on: the record goes, the
   messages kept in it meanwhile are sent as they came, and the caller is
   told the restart did not happen.
3. **Say what happened.** Once the helper has said how it went, the engine
   gives each recorded session a turn: the old and new version, healthy or
   rolled back, that its last step may not have finished and it should check
   the state before redoing anything that changes things, and which
   background tasks the restart ended, addressed to the agent that started
   them. Child-owned tasks do not wake a session agent. Interrupted tasks
   remain in the session list marked interrupted. An old Claude session
   (`session.md` § Old Claude sessions) named in a plan is not
   continued. Idle sessions are not touched. Each plan runs
   once: it is removed only after every turn's message is in its chat, and a
   plan replayed after a crash skips the messages already there. A rolled-back
   engine continues them at once. A turn that cannot be kept is tried a few
   times; then the plan is retired — what was not delivered, the person's
   queued messages with it, kept in `restart/unrecovered-<time>.json`, and
   Yinyue tells the person — so a later restart is never refused for it.
4. **Judge the queue.** Messages the person had queued in a session (their
   text, pictures and intended agent) are recorded in order and given to the
   continuing agent. Whether each was already processed is unknown: the agent
   checks the conversation and current state, judges whether any work needs
   retrying, and continues. It does not blindly replay the messages or pause
   for the person to decide.

## Native sessions

A background shell is a child process of the engine, owned by the session.
Its output goes to a file in the session's directory; the list shows the
tail. A background subagent runs on its own engine like any delegation,
but the parent's tool call returns at once with the task's id.

### Moved at the foreground limit

A foreground `Bash` that is still running at `timeout_ms` (default 120,000
ms, capped at 600,000 ms) moves to the same shell task list as a command
moved by Steer. The call returns the task id, output file, and output so
far; the starting agent is told when the command ends. This applies to a
subagent's own Bash too. If the session cannot keep the task, Bash kills
the command and says why. Cancel still kills a foreground command; after
the move, use `TaskStop` or stop the task from the list.

### Moved by Steer

Steer on a queued message (`session.md` § Message queue) moves the turn's
running foreground work here, as Claude Code does. A
foreground `Bash` that does not end within a second of the Steer is not
killed: it becomes a shell task, its output from then on going to its task
file (what it printed so far opens the file). A running foreground `Task`
becomes a subagent task, no longer stopped by Stop on the turn. Each call
returns at once with the task's id and output file, and the task ends as a
turn like any other. Nothing else moves; a subagent's own work never moves on
its parent's Steer.
