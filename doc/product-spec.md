---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Product Spec: Linggen

## Vision

Linggen is **a personal assistant who knows you and keeps you company** (Hanli, 2026-12-22: 「一个懂你, 陪伴你的私人助理」). Ling and Yinyue are more like people: they remember you, understand you, and grow with you. They live on your own Mac and iPhone; the phone is whole without the Mac.

Under them is a local engine for AI apps. It is how Linggen is made, not what it is sold as: DJ, CFO, Health, Lingyu, Lingjing and Shifu are rooms of the one app, and a skill anyone adds is one more.

Architecturally, the engine is **the root system for AI agents** — the core runtime manages agent processes, communication, and execution; everything else (skills, agents, missions) grows on top as files: an "AI app" is markdown and scripts, not a code plugin. The runtime gives every app a process, syscalls (built-in tools), a filesystem (memory), permissions, and a network surface (P2P rooms, off by default). Skills follow the [Agent Skills](https://agentskills.io) open standard (aligned with Claude Code) and work across AI tools.

### The kernel boundary

**No skill-specific Rust in the engine.** The engine is a general core. Every capability it offers must be usable by any skill and named in general terms — never after one app. A skill is external: markdown, HTML, JS, and its own scripts.

When a skill needs something the engine can't do, the fix is a **general primitive the skill declares or calls**, never a module named after the skill. If it can't be generalized, it doesn't belong in the engine yet.

Test before adding engine code: *would a second, unrelated skill use this?* If no, it's the skill's job.

For why an AI app engine is needed and where it sits, see [`insight.md`](insight.md).

### OS analogy

| OS Concept | Linggen Equivalent |
|:-----------|:-------------------|
| Process | Agentic loop — one running agent |
| Interrupt | User message queue — read at each step, model decides |
| Thread/Fork | Subagent delegation — concurrent child execution |
| Syscall | Tool call — built-in tools are the kernel API |
| Dynamic library | Skill — loaded at runtime, no code changes |
| Shell/scripting | Bash tool — model runs shell commands |
| Signal | Stop — cancels a run and its children |
| IPC | Event bus + delegation for inter-agent communication |
| Cron job | Mission — a scheduled agent run |
| Driver | Model provider — Linggen Cloud, a sign-in, a key, or Ollama |
| Filesystem | Memory store — one store inside the engine, searched by meaning |
| Process privilege | Permission modes + path scoping |
| User account | linggen.dev account — data kept apart per account |
| Network share | Rooms — share models with peers over WebRTC (off by default) |

### Related docs

| Doc | OS Layer |
|:----|:---------|
| `agentic-loop.md` | Kernel — loop, interrupts, cancellation |
| `agent-spec.md` | Agents and syscalls — who answers, tools, who speaks first |
| `session.md` | Session and chat — turns, shared threads, live talk |
| `skill-spec.md` | Dynamic extensions — what a skill declares |
| `mission-spec.md` | Cron jobs — scheduled runs |
| `permission-spec.md` | Privilege model |
| `plan-spec.md` | Plan mode — research, then execute |
| `memory-spec.md` | Memory |
| `models.md` | Hardware abstraction — providers, routing |
| `webrtc-spec.md` | Transport |
| `room-spec.md` | Rooms — off by default |
| `storage-spec.md` | Filesystem layout |
| `log-spec.md` | Logging |
| `cli.md` | Shell — CLI reference |
| `insight.md` | Why the engine exists |

---

## Settings

The browser and the Mac app open the same full-window settings page. In the Mac app, Back or Esc returns to the selected app without restarting it. Desktop controls appear only inside the native shell.

## Design Principles

### 0. Design for five years from now — build what stronger models will not take away

Hanli, 2026-11-24: 「设计要面向未来5年. 5年后llm会强大到, agent可以做得很薄, 只给简单工具就能让llm完成任务.
因此linggen的设计要能提供差异化, focus在不会被吃掉的部分, 比如用户的情绪价值, yinyue对llm不做的部分的,
面向人类的设计, 情感第一, 人情世故第二.」

Assume that in five years a model with a handful of simple tools does what today needs a thick harness. Whatever a
stronger model, or the model makers' own free agents, will do by themselves is not where Linggen spends its effort.

**Invest in what stays human:**
1. **Feeling first** — the emotional value of a companion: Yinyue's warmth, continuity, presence (voice, face,
   phone), being remembered as a person (body, mind, family, small moments), play that people come back to.
2. **人情世故 second** — social sense: when to speak and when to stay quiet, tact, timing, care for the people around
   the person, the things a good friend remembers without being asked.
3. **What only the person's own devices hold** — their life data and senses (health, music, money, play), kept on
   their devices, and the trust that comes with that.

**Keep thin, do not race:** agent loops, tool orchestration, prompt tricks, coding-agent features, task delegation,
retrieval plumbing, model routing. Keep them general and small (Hanli 2026-11-15: 「工具要底层通用, 数量尽量少, 尽量让agent去做」 — few
low-level tools, the model judges), take the vendors' improvements, and do not build a moat there.

**Linggen's strength is being like a person, not finishing tasks** (Hanli, 2026-11-24:
「linggen的产品力不体现在完成任务的能力, 体现在更像一个人.」).

**The goal this serves — a personal companion, people first** (Hanli, 2026-11-24): 「linggen不仅是用户的情感伴侣,
还是人生导师… yinyue要像人, linggen要以人为本.」 Linggen grows up with the person over years and, like a good friend
and mentor, connects what it has seen: two years after a break-up the person has thrown themselves into research and
done well — now and then she may say it is also time to think of their own life; last Black Friday they regretted a
1,000 spend — this Black Friday she reminds them. These are examples, not features: Yinyue gets the person's long
memory and the date, and judges for herself when and how to speak (Hanli 2026-11-15: no tool or
coded condition per scenario).

**Who it is for — a family, not a crowd** (Hanli, 2026-12-02: 「我们本来也是定位家庭, 照顾家人, 一起娱乐, 生活」). Using
Linggen together means the person's household and close circle: a few people who know each other, never strangers.
The companion knows the person's family and cares for them; what passes between family members passes with their
consent; play together is people who know each other at one table. Private to the outside, shared inside
(principle 9 is its ground). Linggen is not an online game: no lobby, no strangers, no tradeable economy.

**The test for every design:** if models were ten times stronger, would this still matter, and would it still make
Linggen different? If not, build the thinnest version or none.

### 1. Skills-first architecture

Skills are the primary extension mechanism. Built-in tools only for core operations needing safety/state/performance. Everything else (web search, APIs, git workflows) is a skill.

- Each skill is a directory with `SKILL.md` entrypoint and optional supporting files.
- Adding a skill = dropping a directory. No code changes needed.
- Skill format aligns with Claude Code and the Agent Skills open standard.

### 2. Multi-agent management

- Framework ships with default agents; users create more by dropping `agents/*.md` files.
- Each session has its own context, effective tools, model, and optional bound skill.
- One default agent: `ling` (versatile, adapts to any context via skills). Yinyue is the companion. Missions are cron-scheduled tasks, not a separate agent.
- Address one with `@name` in the chat.

### 3. Unified CLI and shared sessions

- Single command `ling` starts backend server + opens Web UI.
- All communication over WebRTC data channels.
- Chat messages from any client appear in real-time on all clients.

### 4. Trigger symbols

Parsed from user input only (not model output):

- `/` — built-in commands and skill invocation.
- `@` — addresses an agent or mentions a file.
- User-defined triggers via skill frontmatter.

### 5. Multi-model routing

Users configure multiple providers (Linggen Cloud, ChatGPT, OpenAI, Claude, Gemini, Ollama and more). An ordered list of default models picks which model handles each request, with auto-fallback on transient errors. See `models.md`.

### 6. Cross-tool skill ecosystem

- Skills written for Linggen work in Claude Code and Codex (shared Agent Skills standard).
- Users manage all agents, skills, and models from one place.

### 7. Durable memory

The agent remembers who the user is and how to work with them across sessions. It lives in the engine and is served over MCP, so the same store is reachable from any AI tool. See `memory-spec.md`.

### 8. Sharing without the cloud

Owners can open rooms to share their models with others. Inference flows P2P over WebRTC — no cloud middleman. Rooms are built and off by default. See `room-spec.md`.

### 9. All data follows the account

A global constraint, every app included (the builder, 2026-12-02: "所有app和手机的同步都要区分账号… 所有数据都跟账号走"). The common household is several phones paired with one Mac, each phone signed in to its own linggen.dev account.

- A piece of data belongs to one account. App data, saves, sync, push, chores, logs and backups are kept apart and carried apart by account, on the Mac, on a phone and in the cloud.
- A device of another account that reaches this Mac sees and writes only its own account's data. The Mac's own use belongs to the account signed in there. Signing another account in never merges or overwrites someone else's data.
- Closed by default: a path that cannot say whose data it carries is refused. A new app, sync or route answers that question in its design.
- Yinyue is an account's too: a machine with none signed in shows no Yinyue, and Ling still answers (`agent-spec.md` § Appearing only once met).
- One place decides (the engine's judgement of who is asking and what they may use), held by tests; an app never writes its own version of the rule.
- One exception, opened by the owner's own hand: an app may offer to **share** its synced folder with the household (DJ's music — the builder, 2026-12-23: "DJ 里直接一个设置, 分享 就好了吧"). Off by default, one switch for the whole folder, moved only by the owner at this Mac and taken back the same way. While it is on, another account whose group has the app may see the folder and copy from it; it changes nothing there, its own data stays apart, and nobody is told what another does with the app. What was copied is the other's own from then on. The engine judges it in one place (`skill-spec.md` § Device sync, *Share*).

### 10. One Ling, one app

A global constraint, every app included (the builder, 2026-12-04: "一个ling是全局统一的设计… linggen是一个app, 其他dj, lingyu, lingjing只是linggen app的目录, ling了解整体架构, 能打开所有目录完成任何工作"). Linggen is one app; DJ, Lingyu, Lingjing and the rest are its folders.

- Ling is the same person in every app, on the Mac and the phone, typed or spoken: one soul, one memory, her own tools. Asked for music in a lesson, she plays it; asked in the day's session, she opens Lingyu and starts the lesson.
- An app adds to her — what she does there, its own tools and data. It never writes who she is, and never makes her someone who knows only that app.
- A realtime voice model is Ling, as a text model is: it has her one soul and her tools, and the engine (on the phone, the phone) runs its calls under the same permission.
- What limits her is permission, privacy and the account (principle 9), never which app is open.
- A new app answers in its design: what can Ling do here, what can she do with it from elsewhere, and how is she still herself?

At an app, in the owner's own talk, she has her own tools beside the app's (`session.md` § The app's tools and hers). Where the code still narrows her to an app's set, that is how it works today, not the aim.

---

## Safety Requirements

- A person can write to a running agent, and stop it.
- Every tool call is judged by path and permission mode, over a hardcoded deny floor. See `permission-spec.md`.
- Another person's device sees only its own data (principle 9).
- Chats and runs are kept on record; a stop reaches a run's children.

## Non-goals (early stage)

- Multi-tenant hosted SaaS.
- Unbounded autonomous production deployment.
- Container/VM sandboxing (local trust model).
