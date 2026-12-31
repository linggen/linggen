---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
---

# Linggen MCP — the one door

One MCP server, `linggen`, on the engine, for **every** outside agent (Claude Code, Codex, Antigravity, Cursor and others): `http://127.0.0.1:9527/mcp`, streamable HTTP, stateless. Its tools come from one catalogue (`src/server/mcp/catalog.rs`, composed with memory's), which also decides each argument; this page says what they are for. A test checks that this table names each one.

| Group | Tools | What it reaches |
|:------|:------|:-------|
| Memory | `memory_search`, `memory_add`, `memory_update`, `memory_delete`, `memory_upkeep`, `task_get` | the store the engine hosts |
| Agents | `agent_run`, `agent_status`, `agent_permit`, `agent_end` | Linggen's agents, to hand a task to |
| Browser | `browser_open`, `browser_read`, `browser_act` | the person's Chrome (`browser-control-spec.md`) |
| Apps | `app` | what the person's apps do on this Mac |

Why one door: memory needs the engine (dream, scan, review), and one install should show the other tools beside it. The file and shell tools of Linggen's own sessions are never at the door.

## Views — one address, the view by caller

| Caller | Sees |
|:-------|:-----|
| this machine | every tool |
| an approved computer (its token in `x-linggen-device`) | the memory tools only, `memory_upkeep` without `dream_run`. Delegation and browser control are this machine's alone |
| a phone, or a caller with no token off this machine | refused. Phones use `/api/memory/<verb>` |

A tool or op outside the caller's view cannot be called. A web page's request is refused, unless the page is this machine's own. An approved computer's calls show it as seen in Settings → devices.

The engine's own agents reach memory at `/mem/mcp`, on this machine only. It is not for hosts.

## Two revisions

Hosts move to MCP's 2026-07-28 revision one by one, so the one address serves it and 2025-06-18 at once. A request speaks the revision its own `_meta` names; one that names none is of 2025-06-18. `src/server/mcp/protocol.rs` decides which, and holds all that differs by it.

| | 2025-06-18 | 2026-07-28 |
|:--|:--|:--|
| Opens with | `initialize` | nothing; `server/discover` gives versions and the server text |
| A request | says nothing of itself | names version, client and capabilities, and repeats some in headers |
| A host with no hook is known by | the session id given at `initialize` | its client name (`cursor`, or `cursor@<device>` from another computer) |

A memory write that names no writer is stamped with who is calling, so a host with no hook, like Cursor, holds its tasks as a hooked one does. The cost of the new revision: nothing in it tells two conversations of one host apart, so two Cursor windows on one computer are one writer and do not hold a task from each other.

Who may call, and what they see, does not depend on the revision. The door announces no changes, so `subscriptions/listen` is not served.

## Memory tools

What a row, a tier and a task are: `memory-spec.md`.

- **`memory_search`** — with only a `query`, a ranked search. `op=get` reads one row by id; `op=list` browses by filter.
- **`memory_add`**, **`memory_update`**, **`memory_delete`** — one row at a time. `replace_ids` on an add merges rows in one step. `log_line` on an update adds one dated line and leaves the rest of the row alone. An unknown field is refused, never dropped.
- **`task_get`** — the person's open tasks, one by id, or those with one status.
- **`memory_upkeep`** — needs an `op`. `session_start`, `recall` and `task_commit` are the hosts' own calls: what a session loads, what a turn recalls, and a commit whose `Task: <id>` lines move those tasks. The rest are the steps of the scan, dream and solve runbooks.
  - `dream_status` says what upkeep is due and why the last run failed.
  - `dream_run` starts the dream on this machine's Linggen model. Hosts are steered to run the dream with their own model (`/linggen:dream`) and use this only to hand it over.

The fields a host fills (`cwd`, `root`, `scope_root`, the writer) are marked HOST-FILLED in the schema, and a model leaves them out.

## The app tool

`app` lets an outside agent do what the person's apps do on this Mac: "play some jazz" in Claude Code plays it. `op=list` names the apps with an action it may use, or one app's actions with their arguments. `op=call` runs one and returns its result; a command that exits non-zero is an error.

It is not a second list or a second judge. It lists what a skill declares `reach: anywhere` (`skill-spec.md` § reach) and keeps to what the outside agent may run. Every call is judged as the action it is, with the outside agent as one more asker (`permission-spec.md` § App actions):

- `read` and `edit` run under the app's own grant.
- `destructive` is refused — "the person does this themselves, in the app" — since an outside agent has no way to ask the person here. So are `admin` and unclassed actions.
- An action the app keeps to its own session, or offers to Yinyue alone, is not offered.

It is for the owner at this Mac alone. Anyone else is refused before an app is looked up, and the answer does not say whether the app exists.

An app that declares `outside-agents: closed` is not listed and not run until its owner opens it in Settings → Tools & MCP → Outside agents. The refusal names that setting. Other apps are open. The choice is set only at this Mac.

## Agents (`agent_run`, `agent_status`, `agent_permit`, `agent_end`)

`agent_run` hands a task to a local Linggen agent in a session of its own. Only its final reply comes back; its steps show in the web UI.

**What it may touch.**

- For code, the caller makes a git worktree and passes its path as `write_dir`, with its own `permission_mode`: `plan` is read-only, `default` and `acceptEdits` give edit there, `auto` and `bypassPermissions` give admin. With no mode named, it is admin there. Every other path stays read-only.
- `grants: {read: […], write: […]}` adds folders for a new session; `write` ones get `write_dir`'s level. One that is not allowed is refused by name and the run still starts.
- No folder may be `/`, the home folder or Linggen's own.
- A run whose folder is a project codes (`session.md` § Coding follows the folder) and runs programs where it may edit (`permission-spec.md` § Coding sessions).

**Asking the caller.** Linggen never prompts a person for these runs. An action beyond the grants waits for the caller, never one on the deny floor. `agent_permit` answers: `allow_once`; `allow_session`, for its path or folder in this session; or `deny`, which closes that action's project to the rest of the run. A request marked `outward` has an effect that leaves the machine: it is asked whatever the grants and takes `allow_once` or `deny` only (`permission-spec.md` § Outward commands). No answer in 10 minutes is a deny.

**Watching.** A call returns the reply if the run ends within 45 s; otherwise it returns early with a watch address, as it does when a request is raised. Don't poll: watch `ws://127.0.0.1:9527/api/agent/wait?session_id=…` in the background. It sends JSON frames:

- `permission_request` — once for each request, including those raised before the watcher came; repeated each minute while it waits.
- `finished` — last: `status` (`completed`, `failed`, `cancelled`), `reply`, `denied`, `error`, `cannot_run` and the `model` that answered. `followup` is always `null`, kept for older callers.

A host's watcher has its own time limit. One that ends without `finished` gets one `agent_status op=session`, and a new watch if the run goes on. A run is finished only when its turn and its own background work have both ended. A run that an engine restart interrupts goes on afterwards.

**The model.** `model` and `effort` are set on a new session. The run does not fall back to another model unless `model_fallback` is true: it ends `failed`, naming the model and the reason, and the caller decides.

**Following up.** `agent_run` with `session_id` keeps the context, the first grants and the toolset. Continuing never widens them, so `write_dir`, `permission_mode`, `grants`, `model` and `effort` are refused there.

**Ending.** `agent_end op=stop` cancels the turn and its subagents. `op=close` with `remove_worktree=true`, after the diff is reviewed and merged, also removes the worktree: only a clean, linked one whose HEAD is on a remote branch.

`agent_status op=session` also reports what the session used and cost (`models.md` § What a session cost). It is the session's total, and an estimate at list price.

## Model readiness

`agent_status op=models` lists every model, `ready` or why not (`not_signed_in`, `no_key`, `usage_limit` with its reset time, …), with one line on what to do. When none is ready the line says to add a model or sign in to Linggen Cloud; it does not push sign-up while a local model works.

A run that cannot go on carries `cannot_run`: the reason, the model, when a limit resets, what to do, and whether the same `session_id` still has what the run read. A caller reads the reset time, then picks a ready model or comes back after it, and never retries before.

A run that ends at its step limit is not a failure: it is `completed`, with `cannot_run` saying `step_limit` (`agentic-loop.md` § Step limit). Continue with the same `session_id`.

## Server text

The server's own instructions, one text for each view, are at most 2,048 characters, because Claude Code cuts them there; a test holds it. This machine's text covers memory, watching runs, usage limits, the browser, upkeep and apps. An approved computer's covers memory only.

## The old plugin

`/mcp/memory` is retired: every request there gets HTTP 410 `UPGRADE_PLUGIN`. A retired tool name, op or shape sent to `/mcp` runs nothing; the answer says to update the plugin and names the form that replaces it. There are no aliases.

An old plugin's hooks swallow that answer, so the engine tells the person instead. It remembers which host called, once a day for each host. `ling status` lists the hosts of the last two days with the update for each, and Yinyue raises it once (`perception-spec.md`), since nothing on the Mac updates a host's plugin by itself.

A plugin that works but is behind the published one is named by `ling status` and brought up by `ling update` (`cli.md` § status).

## Distribution

One product name in every host: **linggen**. The plugin is `plugins/linggen` in this repo, with its marketplace files at the root. `https://linggen.dev/install-plugin.sh` installs it in each host it finds.

| Host | How |
|:-----|:----|
| Claude Code | `claude plugin marketplace add linggen/linggen --sparse .claude-plugin plugins`, then `claude plugin install linggen@linggen` |
| Codex | `codex plugin marketplace add linggen/linggen`, then `codex plugin add linggen@linggen` |
| Antigravity | No marketplace: `scripts/antigravity.sh` adds the server to its config and stages the hooks and rules |
| Cursor | No marketplace: `scripts/cursor.sh` stages two hooks, session start and after a commit |
| Any other | The address above in its own MCP config |

The two scripts keep the person's other servers and hooks, back the file up before a change, and change nothing on a second run. `/linggen:config` points a host at another machine's Linggen.

What the hooks do, each through `/mcp`:

- **Session start** loads core memory, the open tasks and the task rules. It starts the engine if it is installed; if not, it installs it in the background and says so, for the engine is a required part. `LINGGEN_NO_ENGINE_INSTALL=1` opts out. When the address is another machine it installs and starts nothing: a local engine would open a second, empty store.
- **Each prompt** gets its recall. In Claude Code, so does a subagent's caller.
- **A memory call** is stamped with the folder and the session.
- **A commit** with a `Task:` line is written on that task.
- **A stop** reminds the session of the tasks it still holds.

The browser tools also need the Chrome extension (`browser-control-spec.md`).

Settings to turn off whole groups of tools for a host that wants fewer: wanted, not built.

## History

- **Before 2.3** memory had its own daemon on port 9528, and the plugin shipped two servers. Two, because the same memory tool offered twice is a choice a model makes at random.
- **2.3** moved memory into the engine: one process, one port.
- **2.5** (2026-11-18, the owner's call) merged the two servers into this door and folded 41 tools into a few, each with an `op`.
- **2.7** (2026-11-21, the owner's call) added `app`: an outside agent reaches the person's apps the way a session does, never the file and shell tools.
