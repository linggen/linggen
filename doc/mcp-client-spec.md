---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
---

# Ling as an MCP client

Linggen connects to MCP servers the person adds, as Claude Code, Codex and Cursor do, and their tools join its sessions. Memory reaches the agents the same way, as a server that comes built in. (Linggen as a *server*, for other agents: `mcp-spec.md`.)

## Servers

- **Config** — `[mcp_servers]` in `linggen.runtime.toml`, with the field names every host uses (`command`, `args`, `env`, or `url`, `headers`), so an entry copies across unchanged. `command` means stdio, `url` means streamable HTTP; an entry with both is refused. `enabled = false` parks a server without losing its entry. Servers are connected when the engine starts, so an edit counts after a restart.
- **One scope: the person's own.** A repo's `.mcp.json` is never read. A stdio entry is a command to run, so honouring a file inside a cloned repo would mean launching whatever it names (2026-07-29).
- **Protocol** — a server is opened with `initialize`; one that refuses it is asked `server/discover` and spoken to in the 2026-07-28 revision. Not built: arguments repeated in headers (`x-mcp-header`); a server that wants them refuses the call and says so.
- **Tools** are named `mcp__<server>__<tool>`, so two servers can both offer `search`. A skill, agent or mission may name a whole server (`mcp__memory`) or one tool.
- **Instructions** — what a server says of its own use goes into the prompt of every session that has one of its tools. The rules travel with the server that owns them, and Linggen keeps no copy.
- **Failure** — a server gets 15 seconds to connect and 30 seconds a call. One that is slow or dead costs its own tools and a log line, never a turn.

## Permission

MCP has no permission model to inherit: its tool annotations are, by its own words, hints not to be trusted. So the person's config decides (2026-07-29, following Claude Code).

- **An added server is gated.** Its tools count as `admin` actions, since they can write files and call out (`permission-spec.md`). `gated = false` on its entry says the person trusts it, and its tools then run unasked.
- **A server never clears its own gate.** `readOnlyHint` widens nothing. Trust flows one way, from the person's config.
- **Memory ships with `gated = false`** on its entry, not as an exception in the permission code. A session that cannot remember would defeat the feature. Under a turn's ceiling it is judged like any other tool.
- Claude Code's `deny` and `ask` rules for `mcp__…` names count here too.

Decided 2026-07-29, not built: allow rules for one tool of a server, and honouring a server's own wish to be asked on every call.

**Settings → Tools & MCP** shows every server Linggen connects to, and only those: connected with its tools, failed with the reason, or parked; and whether it is gated. A server shown without what it may do would be real power, unseen.

## Memory, the built-in server

The entry `memory` points at the engine's own `/mem/mcp`. An entry of the person's with that name wins, a disabled one too: that is how memory is turned off for the agents.

The engine fills in what a model cannot know: which host speaks, the session that wrote a row, and where the session stands (`cwd`, `root`, `scope_root`; an app's session stands in its skill's folder, which keeps an app to its own rows). It does so only for a server named `memory`, and only for fields that server's schema declares for the operation called, so no other server is ever handed them. It also refuses to replace the person's own words unless they have just answered an `AskUser` (`engine/tools/memory_mcp.rs`).

Auto-recall runs before the model and is not a tool choice, so nothing gates it. The engine calls the `memory` server itself, for the same `recall` a plugin's hook asks for, so every host shows a model the same words: a model is needed to *choose* a tool, not to call one. It must fail soft: with no answer in 3 seconds the turn goes on without it, and the log says so once.

**Another computer** with only the plugin uses the owner's memory by calling the owner's Linggen on the local network, `http://<that Mac>:9527/mcp`, with its device token, and sees the memory tools only (`mcp-spec.md` § Views). A computer with Linggen of its own shares memory as a replica (`memory-spec.md` § Across machines).

Not decided: offering every server configured here again on Linggen's own `/mcp`.
