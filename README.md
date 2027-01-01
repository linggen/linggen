<p align="center">
  <img src="logo.svg" width="120" alt="Linggen" />
</p>

<h1 align="center">Linggen</h1>

<p align="center">
  <strong>A personal assistant who knows you and stays with you.</strong><br>
  For iPhone and Mac. Tell it once about your sore knee, your favourite song or
  the lunch you owe, and it brings it up when it helps.
</p>

<p align="center">
  <a href="https://linggen.dev">Website</a> &middot;
  <a href="https://linggen.dev/zh">中文</a> &middot;
  <a href="https://linggen.dev/docs/help/start">Help</a> &middot;
  <a href="https://linggen.dev/developers">Developers</a>
</p>

<p align="center">
  <a href="https://github.com/linggen/linggen/releases"><img src="https://img.shields.io/github/v/release/linggen/linggen?style=flat-square" alt="Release" /></a>
  <a href="https://github.com/linggen/linggen/blob/main/LICENSE"><img src="https://img.shields.io/github/license/linggen/linggen?style=flat-square" alt="Apache 2.0 License" /></a>
  <a href="https://github.com/linggen/linggen"><img src="https://img.shields.io/github/stars/linggen/linggen?style=flat-square" alt="Stars" /></a>
</p>

<p align="center">
  <a href="https://linggen.dev/#films"><img src="doc/media/home.webp" width="800" alt="Ink-wash painting: a young man and a white fox at a tea table under an old tree" /></a>
</p>
<p align="center">
  <sub><a href="https://linggen.dev/#films">Eight short films</a>: small troubles in a student dorm, and the real app helping with each.</sub>
</p>

---

## Install

**One installer** — installs Linggen.app and the `ling` command on Mac, or
`ling` with its web UI on Linux (glibc 2.39+, Ubuntu 24.04 or newer):

```bash
curl -fsSL https://linggen.dev/install.sh | bash
ling
```

`ling` opens the web UI at `http://localhost:9527`. See the [install and upgrade contract](doc/release-install.md).

**Releases** — the Mac app (signed and notarized): [linggen-releases](https://github.com/linggen/linggen-releases/releases/latest) · the engine: [linggen/linggen](https://github.com/linggen/linggen/releases/latest) · what changed: [CHANGELOG.md](CHANGELOG.md)

**iPhone** — [Linggen on the App Store](https://apps.apple.com/app/id6798304906).

---

## What it looks after

You talk to **Ling**, by typing or aloud. She remembers what you tell her and
does the work, on your Mac and your iPhone. With your hands busy, ask her to
play a song, open an app or press a button on its page; when a longer job ends,
she tells you how it went. **Yinyue**, a fox spirit you meet
in the story, keeps you company after that.

- **Health** — reads Apple Health on your iPhone, compares you with your own usual, and tells you what changed. Wellness only.
- **Music · DJ** — name a mood or a song. Your music from the Mac plays on the phone, offline, with lyrics and karaoke.
- **Languages · Lingyu** — practise English or Chinese by talking with Ling. After class a card shows what you said and a better way to say it. On the Mac, and on the iPhone from version 3.3.
- **Money · CFO** — give it a bank or card statement (CSV or PDF), no bank login. The file stays on your device; the AI reads totals and the transactions it needs (date, merchant, amount), with account numbers removed.
- **Play · Lingjing (灵境)** — a cultivation story you play: ink-wash scenes, small games, a herb field, card duels. In beta.
- **Your devices · Shifu** — finds what fills your phone or Mac. It recommends; you confirm before anything is deleted.
- **Memory** — one memory for all of them, kept on your own devices. Read it, change it or delete it at any time.

It is free with your own model: a ChatGPT plan you already have, or on the Mac
a local model or an API key. [What the plan adds](https://linggen.dev/docs/help/price)
· [where your data goes](https://linggen.dev/docs/help/privacy)
· [common questions](https://linggen.dev/docs/help/questions)

- [Play your own Mac music on your iPhone, offline](https://linggen.dev/play-mac-music-on-iphone)
- [Make a budget from a bank statement, with no bank login](https://linggen.dev/budget-from-bank-statement)
- [An AI assistant that remembers you, and shows its notes](https://linggen.dev/ai-that-remembers-you)

---

## For developers: how it is built

Skills, agents, missions — all files. A new app is a folder, written by you or installed from a GitHub repository. The engine in this repository is open source; Linggen's own apps are not, from version 3.3.

- **The task wall** — one task list for every agent. Claude Code, Codex, Antigravity, Cursor and Linggen take tasks from the same board, one task one agent, and what needs you waits in its own lane. `/linggen:taskwall` makes a session its manager. [See it](https://linggen.dev/memory#task-wall).
- **Memory** — cross-agent semantic memory, part of Linggen: the same store reachable from Linggen, Claude Code, or Codex through the [`linggen` plugin](plugins/linggen).

Architecturally, Linggen is **the root system for AI agents**. The core
runtime manages agent processes, communication, and execution; everything
else (skills, agents, missions) grows on top as files. An "AI app" in
Linggen is a skill, an agent, or a mission — markdown + scripts, not code
plugins. The runtime gives every app a process, syscalls (built-in tools),
a filesystem (memory), permissions, and a network surface (P2P rooms).

Apps drop into a folder and run.

### OS analogy

| OS | Linggen |
|:---|:---|
| Process | Agentic loop — one running agent |
| Interrupt | User message queue — checked each iteration |
| Thread / Fork | Subagent delegation — concurrent child execution |
| Syscall | Tool call — built-in tools are the kernel API |
| Dynamic library | Skill — loaded at runtime, no code changes |
| Cron job | Mission — a scheduled agent run |
| Driver | Model provider — Linggen Cloud, Claude, GPT, Gemini, Ollama and more |
| Filesystem | Memory store — LanceDB, hosted by the engine |
| Process privilege | Permission modes (chat / read / edit / admin) + path scoping |
| Network share | Rooms — share models with peers over WebRTC (off by default) |

Full table and design principles in [`doc/product-spec.md`](doc/product-spec.md);
why it exists in [`doc/insight.md`](doc/insight.md).

---

## Add an app

Drop a markdown file in `~/.linggen/` — available immediately, no restart:

```markdown
---
# ~/.linggen/agents/reviewer.md
name: reviewer
description: Code review specialist.
tools: ["Read", "Glob", "Grep"]
model: claude-sonnet-5
---

You review code for bugs, style issues, and security vulnerabilities.
```

Skills (`~/.linggen/skills/<name>/SKILL.md`) and missions (cron-scheduled
agent / app / script) follow the same drop-in pattern. Skills use the open
[Agent Skills](https://agentskills.io) standard and work in Claude Code
and Codex too.

An app is a skill with a page and tools of its own. [`examples/plants`](examples/)
is a whole one in three files: copy it and make it yours.

---

## Where Linggen sits

- **Local-first.** The runtime and your data live on your machine, and so does the model when you pick a local one. With a cloud model, what the answer needs goes to that model.
- **Model-agnostic.** Any model — Ollama, Claude, GPT, Gemini, DeepSeek, Groq, OpenRouter or Linggen Cloud. You choose the default and what to fall back to.
- **P2P, not centralized.** Remote access and model sharing flow over WebRTC data channels. `linggen.dev` acts as a signaling relay; it does not see chat content.
- **Skills as the contract.** Apps follow the open Agent Skills standard.

---

## Remote access

Sign in from the app (or `ling account login`). Signing in links this machine
automatically — there is no separate step.

Then open `linggen.dev/app` from any browser. P2P-encrypted tunnel back to
your machine; no VPN, no port forwarding.

---

## Hand work to Linggen from Claude Code or Codex (MCP)

The daemon is one MCP server at `http://127.0.0.1:9527/mcp`, with the
tools listed in `doc/mcp-spec.md`: memory, agents, browser and apps. Its `agent_run`
tool lets another agent hand a task to a local Linggen agent:

- **A different model does the work.** The Linggen agent runs on whatever you
  have set up here: a ChatGPT plan, a local model through Ollama, or an API
  key. The caller spends tokens on the brief and the answer, not on the file
  reads and test runs in between.
- **Writes stay in one folder.** The caller passes a git worktree as
  `write_dir`. Everything else on disk is read-only to the agent.
- **The caller answers permission requests.** A request for more goes back
  over a WebSocket to the agent that called; it answers with `agent_permit`
  (`allow_once`, `allow_session` or `deny`). No answer in ten minutes is a deny.
- **Long jobs run in the background.** `agent_run` returns a session id, and
  one frame arrives when the job ends. `agent_status` with `op: session` has the reply.

The story of using it day to day, with what the second agent got wrong:
[My Claude Code quota kept running out…](https://linggen.dev/blog/claude-code-hands-work-to-chatgpt-plan)

The same server carries the browser tools (`browser_open`, `browser_read`,
`browser_act`: drive one visible tab in your own Chrome, with per-site
permission prompts) and Linggen's durable memory (`memory_search`,
`memory_add`, `memory_update`, `memory_delete`, `memory_upkeep`, and
`task_get`, the person's open tasks). Another computer you have approved sees
the six memory tools only.

`agent_status` with `op: models` says which model can be used now and, for one
that cannot, why. A run that stops on a usage limit says so with its reset
time.

On Claude Code / Codex, install the `linggen` plugin (source:
[`plugins/linggen`](plugins/linggen)). It adds the one server and the per-turn
memory recall hook, and installs Linggen on first session start:

```bash
# Claude Code
claude plugin marketplace add linggen/linggen --sparse .claude-plugin plugins
claude plugin install linggen@linggen

# Codex
codex plugin marketplace add linggen/linggen
codex plugin add linggen@linggen
```

The browser tools need the Chrome extension, whose source is in this repo:
[`browser-extension/`](browser-extension).

Without git (a fresh Mac): `curl -fsSL https://linggen.dev/install-plugin.sh | bash`.

Then pick the model the Linggen agent runs on: in Linggen, Settings → Models →
**Sign in with ChatGPT**, or add an API key, or choose a local model.

Any other MCP client just points at the endpoint. Details in
[`doc/mcp-spec.md`](doc/mcp-spec.md).

---

## Documentation

- [Design docs](doc/) — architecture, specs, internals
- [Product spec](doc/product-spec.md) — system definition + design principles
- [Insight](doc/insight.md) — why Linggen exists, the problems it solves
- [Skill spec](doc/skill-spec.md) — how to write skills
- [Help](https://linggen.dev/docs/help/start) — for people who use Linggen
- [Full docs](https://linggen.dev/docs) — guides and reference

## Credits

- Character animation credits to pixiv Inc.'s VRoid Project.

---

## License

Apache 2.0 — the engine. Linggen's own apps (Lingjing, DJ, CFO and the others) and the branded apps shipped from [linggen-releases](https://github.com/linggen/linggen-releases) ship under their own terms.
