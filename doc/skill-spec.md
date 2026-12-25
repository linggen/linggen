---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Skills

A **skill** is the unit of extension in Linggen. Drop a folder under `~/.linggen/skills/` and your assistant gains a new capability — a memory store, a system diagnostic, a chess opponent, a finance analyst. No code changes, no SDK, no hosted plugin server.

This is what makes Linggen a platform, not a single product. The same agent loop that chats with you also powers Apple Shifu, ling-mem, and Lingjing — every "AI app" Linggen hosts is a skill on top of one shared runtime.

## What you can do with skills

- **Install one** from the marketplace (Settings → Skills) and your agent can answer weather questions.
- **Invoke one** in chat: type `/apple-shifu` to launch the system health dashboard, or just ask "scan my disk" and the agent finds and runs the skill on its own.
- **Stack them** in a single conversation — the agent reads memory through `ling-mem`, scans disk through `apple-shifu`, and drafts posts through `pulse`, all in the same chat. The skills don't know about each other; the agent loop composes them.
- **Make your own** by writing a `SKILL.md`. If you can write a markdown note, you can write a skill.

## Three flavors of skill

| Flavor | What it does | Example |
| :----- | :----------- | :------ |
| **Instructions** | Gives the agent rules and context for a topic. The body shapes how the agent responds; tools stay the same. | a house-style or review-checklist skill |
| **App** | Has its own UI in an embedded panel. The agent drives the UI through `PageUpdate` data tools. | `apple-shifu`, `lingjing`, `arcade-game` |

Most skills are the first kind. App skills are how you ship full AI apps with custom UI.

There used to be a third: a **service** skill backing an engine-defined capability, with the engine owning the tool names and the skill swappable underneath. That layer is gone — its one instance was memory, and memory is an **MCP server** now (`mcp-client-spec.md`). Swappability is better served there: point the `memory` entry in `[mcp_servers]` at a different server and the model sees whatever that server advertises. The engine defines no tool names on anyone's behalf.

## How skills get invoked

- **The user types `/skill-name [args]`** in chat — works for any user-invocable skill.
- **The model decides** — if the skill's `description` matches the conversation, the model invokes it on its own. Skills can opt out via `disable-model-invocation: true`.
- **Bound to a session** — interactive app skills create a session that has the skill active for every message in it.

## Why skills exist (system-level)

The skill is the **unit of distribution and the unit of composition** in Linggen. It's what turns the runtime from a single product into a platform:

- **Distribution** — a skill is a folder. Write one, drop it in `~/.linggen/skills/`, share it, install someone else's. No registry account, no plugin signing, no per-project config files.
- **Composition** — a session can pull in any subset of installed skills. The agent loop chooses based on the conversation; users can also force a skill with `/skill-name`.
- **Identity** — a skill defines what an "AI app" *is* in Linggen. Apple Shifu isn't hard-coded; it's a `SKILL.md` plus a few scripts. The runtime treats first-party and third-party skills identically.

This is what lets the same runtime power "your personal assistant" out of the box and "an AI app you built last weekend" with no architectural change. The dual framing in the product vision (app engine + assistant) is *enabled* by the skill system.

### The kernel boundary

**A skill is external. No skill-specific Rust lives in the engine.** No module, route, config key, or branch may be named after one app. The moment the engine knows what a "track" or a "photo" is, first-party skills have become privileged and the platform claim is false.

When a skill needs something it can't do from HTML/JS/scripts, add a **general primitive** — one the skill *declares* in frontmatter or *calls* through a generic route:

- Declared → the engine reads a config block and does something generic with it (see `sync`).
- Called → a route that takes the skill name as a parameter, never as a path literal.

Test before writing engine code: *would a second, unrelated skill use this?* If no, it's the skill's job. If it can't be generalized, it doesn't belong in the engine yet.

### Design goals

| Goal | What it enables |
| :--- | :-------------- |
| **Zero-code extension** | A non-coder can write a useful skill in markdown. The bar to extend Linggen is reading and writing English. |
| **Self-describing** | Each skill carries its own `description`; the model reads it and decides whether to invoke. No out-of-band registration. |
| **Portable** | Same directory works in Linggen, Claude Code, and Codex via the open [Agent Skills](https://agentskills.io) standard — the ecosystem isn't owned by any one vendor. |
| **Progressive disclosure** | Context is precious. Metadata for all skills, body only when active, resources only when read. The agent stays sharp with hundreds of skills installed. |
| **One primitive, many shapes** | Transient invocation, session-bound, iframe app, long-running daemon. Same `SKILL.md`, different deployments. |
| **Permission isolation** | Each skill declares its permission ask up front; activation grants exactly the listed paths and modes. |

## Related docs

- `session.md` § A turn's place — where skill context applies.
- `agent-spec.md` § Tools — built-ins and skill-declared tools.
- `permission-spec.md` — what `permission:` does at activation.
- `memory-spec.md` — how memory itself works.

## Format

Each skill is a directory with `SKILL.md` as entrypoint:

```
my-skill/
├── SKILL.md           # Main instructions (required)
├── references/        # Detailed docs, loaded on demand
├── scripts/           # Executable code the model can run
├── missions/          # Scheduled work the engine runs (mission-spec.md)
└── assets/            # Static resources (templates, schemas)
```

`SKILL.md` is YAML frontmatter + markdown body. Directory name should match `name`.

### Progressive disclosure

1. **Metadata** (~100 tokens): `name` + `description` loaded at startup for all skills.
2. **Instructions** (< 5000 tokens): full `SKILL.md` body loaded on activation.
3. **Resources**: files in `scripts/`, `references/`, `assets/` loaded only when needed.

Keep `SKILL.md` under 500 lines.

## Frontmatter

Three groups of fields. Standard fields work across tools; the others are extensions.

### Agent Skills standard

| Field | Purpose |
| :---- | :------ |
| `name` | Lowercase, hyphens, ≤64 chars. Becomes `/slash-command`. |
| `description` | What the skill does and when to use it. Model reads this to decide. |
| `allowed-tools` | The shared tools this skill works with. In an app's chat Ling has her own too; everyone else is held to these (`session.md` § The app's tools and hers). |

### Claude Code extensions (also supported)

| Field | Purpose |
| :---- | :------ |
| `argument-hint` | Autocomplete hint, e.g. `[issue-number]` |
| `disable-model-invocation` | `true` = user-only |
| `user-invocable` | `false` = model-only |
| `model` | Preference: `cloud`, `local`, or specific ID |
| `context` | `fork` = run in isolated subagent |
| `agent` | Subagent type when `context: fork` |

### Linggen extensions

| Field | Purpose |
| :---- | :------ |
| `trigger` | Custom prefix, e.g. `"!!"` |
| `app` | Makes the skill a runnable app with its own UI |
| `tools` | Custom tools the skill exposes to the agent (see "Custom tools") |
| `permission` | Permission request, prompted at activation |
| `cwd` | Starting cwd for sessions invoking this skill |
| `suggestions` | Starter prompts shown as buttons above the skill's chat (see `session.md` § Suggestions) |
| `install` | Script that runs once on installation |
| `sync` | Declares a directory the engine serves to paired devices (see "Device sync") |
| `cloud` | A save and/or a token meter kept on linggen.dev for the account (see "Cloud") |
| `keep` | Files of the skill that are the person's, kept on update (see "What an update keeps") |
| `product` | The Linggen Cloud product its turns bill to (see "Product") |
| `closing-ask` | `true`: the skill's tools hand each turn its closing question; the engine asks it when the model doesn't (see "Closing question") |
| `queue` | `steer` (default) or `after-turn`: whether a message sent mid-turn steers the turn or waits for it (see "Queue") |
| `outside-agents` | `closed`: outside agents need the owner's per-app switch; default `open` (see `mcp-spec.md` § The app tool) |
| `memory-scan` | `false`: what is said in this app's turns is practice or play, not fact, so the nightly scan does not read it, and a look in a live talk there writes memory only under her `remember` ask (see "Memory scan") |
| `data` | `per-account`: each account that may use the app keeps its own data of it; absent, the app is the Mac's home account's alone (see "Data per account") |
| `quests` | Which phone facts stamp which of the skill's quests, and the skill's own writer that stamps them (see "Quests") |
| `place` | Where the skill's sessions stand for each agent, and whether an agent is there yet (see "Place") |
| `live` | `instant: [tool, …]`: the skill's tools a live voice calls herself (see "A live talk: `live.instant`"); `modes` |
| `senses` | Real-world facts the engine reads for the skill, e.g. `[weather]` (see "Senses") |
| `activity-verbs` | The verbs it may write to the activity log under its own name, e.g. `[archive, import]`; `POST /api/activity` refuses others. Not the engine's own (`pair`, `connect`, `disconnect`, `restart`, `used`, `hold`) — see `perception-spec.md` §3 |
| `world-line` | The small file in its folder, and the fields of it, that make the app's one line in the world block (see "World line") |
| `session-params` | Values a session of the skill may be bound to when it is made, e.g. a save (see "Session parameters") |
| `requires` | External dependencies to resolve at install |
| `renamed-from` | Slugs this skill used to be called (see "Renaming a skill") |

## What an update keeps

A skill's directory is replaced on every install, except the person's own
files, which come through unchanged: `data/`, `state/`, `sessions/`,
`config.json`, `.installed`, the paths of `cloud.save` and `cloud.skip`, the
paths of `keep`, and any file named `*.local.*`. Caches are not the person's:
a folder named `__pycache__` or `node_modules` is replaced like any other.

```yaml
keep: [references/brief.md, notes]   # a skill's own file the person edits
```

`keep` is a top-level list of paths relative to the skill folder, files or
folders, written as one inline list on one line (the installers outside the
engine read it line by line; the skills repo's frontmatter test refuses a block
list). It adds to the fixed roots, `cloud` and `*.local.*`; it never removes
from them. A path outside the skill folder (absolute, or with `..`) is
ignored. A release that starts declaring a path keeps the person's copy at the
update that brings the declaration.

The rule is run by four installers — the engine's marketplace update
(`marketplace.rs` `state_paths`), the skills repo's `install-skill.mjs` and
`pulse/install.sh`, and the Mac app's bundled-skill sync (linggen-app
`shell/src/skill_sync`) — and held together by
`extensions/user_state_cases.json`, the same file as
`skills/tests/user-state-cases.json` and
`linggen-app/shell/src/skill_sync/user_state_cases.json`, run by each.

## Renaming a skill

A skill's directory is replaced on every install, but its `data/` belongs to
the user. Renaming the slug without moving that data starts everyone from
empty, so a renamed skill declares where it came from:

```yaml
name: apple-shifu
renamed-from: [mac-shifu, sys-doctor]   # newest first; a single string also works
```

Before any skill loads, the engine reads each installed `SKILL.md` and, for
every declared old slug still present on disk, moves `<old>/data` to
`<new>/data`, rewrites `skills/<old>/` inside the text state files it moved
(state files record absolute paths — a move alone leaves them dangling), and
removes the stale directory so both names cannot register as two skills.

If both sides already have a `data/` directory the old one is left untouched
and nothing is deleted — an ambiguous merge is the user's call, not ours.

## Custom tools

A skill can declare its own tools in the `tools:` frontmatter list. Each tool surfaces to the agent under the skill's namespace and dispatches according to which fields are populated:

| Kind | Trigger | What happens when the agent calls it |
| :--- | :------ | :----------------------------------- |
| **Shell** | `cmd: "..."` is set | Engine runs the command, stdout returns to the model. `$SKILL_DIR`, `{{argname}}` and `{{session.<name>}}` (see "Session parameters") placeholders are expanded in one pass — each value one single-quoted word; an omitted or null arg becomes its `default`, else `''`, so later positional args never shift (an `argv` arg with nothing is zero words). The command's env carries `LINGGEN_SESSION_ID` and `LINGGEN_USER_TURNS` — how many messages the person has sent in this session, the one being answered included — so a script that counts the person's turns takes the number from the engine, never from the model's report; a page's call that names a session (`?session=`, § Page door) carries that session's `LINGGEN_SESSION_ID`, one its caller may enter. Every command — the model's, a mission's, a page's — also carries `LINGGEN_LANGUAGE`, the language to write in for the person (`en`, `zh-Hans`, …); a page asks `GET /api/user/language` → `{"language": "<effective>", "setting": null\|"<tag>"}`; a `POST` of `{"setting": …}` there sets it alone, for whoever may save the config. |
| **HTTP** | `endpoint: "..."` is set (requires `daemon:` block) | Engine POSTs args as JSON to `http://127.0.0.1:<daemon.port>{endpoint}`; response body returns to the model. |
| **Press** | `press: <button>` is set | The app's open page on this Mac does what its own button does, and its word is the result (§ A button of the page). |
| **Data** | None of these | No backend execution. Args surface as a `content_block` event to the app's iframe. Used for app UI signals like `PageUpdate`. |

### Schema

```yaml
tools:
  - name: ScanDisk                          # Required. Tool name the agent calls.
    description: "Run a fresh disk scan."   # Required. Tells the agent when to use it.
    cmd: "$SKILL_DIR/scripts/scan-disk.sh"  # Shell tool
    tier: read                              # read | edit | destructive | admin (default: admin)
    timeout_ms: 30000                       # default: 30000
    max_output_bytes: 65536                 # default: 65536 (64 KB) per stream
    args:
      target:
        type: string                        # string | object | array | number | boolean
        required: true
        default: "~"
        description: "Path to scan"
        items: { type: object }             # for arrays only
    returns: "Sectioned text output."       # Optional, hint for the model
```

### Page door

A skill's page runs the skill's declared shell tools through `POST /api/skills/{skill}/tools/{tool}` (body: the args object) → `{exit_code, stdout, stderr}` — the same command, PATH and timeout as the model's call, in the skill's `cwd`, one call per skill at a time. `?session=<id>` runs it as that session of the skill would, with the values it is bound to (§ Session parameters); the day's session is one of every app that joins the day, bound to nothing; a session of another skill is refused (400). The tool's `tier` must be within the skill's own `permission.paths` grant on that folder (403 otherwise), and, for a caller from off this machine, within the level it stands at (`403 {"error":"beyond_level","level":…,"needs":…}`; `permission-spec.md` § A paired device's standing follows its account); a tool that may write pushes a cloud save afterwards. `page_only: true` keeps a tool off the model's list. An argument of `type: argv` takes a list of words, each passed as its own shell word — a page's generic verb door:

```yaml
  - name: Verb
    page_only: true
    cmd: "bash $SKILL_DIR/scripts/run.sh {{verb}} {{flags}}"
    args:
      verb: { type: string, required: true }
      flags: { type: argv }
```

### A button of the page: `press`

**Decided 2026-12-24** (Hanli: 「她说started了, 但是页面还是显示"开始聊"按钮」;
「理想状态是, 语音能操作整个linggenapp」). An app declares a button Ling may press:

```yaml
  - name: Begin
    description: Begin the lesson on the page. It has begun only when the answer says so.
    press: begin          # the name the page answers to
    tier: edit            # read or edit; a press that must be asked about is refused at load
    timeout_ms: 25000     # how long the page may take
```

```js
import { standForPresses } from '/shared/page-press.js';
standForPresses('my-app', { begin: async args => ({ done: true, said: 'The lesson is open.' }) });
```

- **The page's word is the answer.** The page does the work and says
  `{done, said}`: `done` for what it sees done now, else why not and where the
  button is. No page, no word, a page that failed: Ling is told that, never a success.
- A page that is not open is opened, once, and waited for (12 s); in the
  desktop app its tab comes to the front.
- **Who:** Ling, in a turn that answers the person's own words at this Mac,
  typed or spoken; the page of this Mac in the same account's data. Never
  Yinyue, an outside agent, a mission, a phone or a remote page
  (`Tools::press_button`, `server/api/page_press.rs`).
- What deletes, spends or sends is no press: it is a command with its own class.
- **Sound without a click** (measured 2026-12-24): the desktop app's webview
  starts sound in a page nobody touched. Chrome does once the person has
  clicked or typed in the page, or in the Linggen window that holds it, since
  it was loaded; before that a sound stays suspended. A page that needs sound
  tries first, and says when their own click is needed.

`press:` goes with `live.instant`: a voice then presses it herself; a page
slower than the call door answers `working`, and its word is told when it comes.

### Pet tools

`pet: true` offers a read tool to the companion (Yinyue), who calls it through her `AppTool` — `AppTool` with an `app` and no `tool` lists what that app offers her. The engine runs it through the same door as a page (lock, grant, cloud gate) and refuses a `pet` tool whose `tier` is above `read`: `pet` alone is a read, never a change. A pet tool is hers alone: no other member's model is offered it (the skill's lead included, `AppTool` included).

### Reach: offered anywhere

An action with no `reach:` is Ling's: she is offered it from any of the owner's talks. `reach: here` keeps it in the app's own session. `reach: anywhere` also offers it to Yinyue, to an agent outside Linggen, and to a person held to the apps they were given. An unknown word is `here`, and is said in the log. A `page_only` action is the page's. `Offer::to` (`engine/skill/reach.rs`) is the one place that says who is offered what. Mark `here` what makes sense only inside the app: a game's moves, a lesson's record, a mission's own pass. See [the tool catalogue](agent-spec.md#the-tool-catalogue).

```yaml
  - name: Play
    description: Play a song on this Mac.
    cmd: "bash $SKILL_DIR/scripts/play.sh {{what}}"
    tier: edit
    reach: anywhere
```

The prompt carries a short index of such apps (`## Apps you can reach`: one line each — name, its description cut to one line, the names of its offered actions), so a model knows that "play" is in this app and asks `AppTool{app}` for the actions' arguments only when it needs them. An app with no offered action adds no line and nothing to any tool schema. What a caller may then run is the tool's class (`tier:`), judged in one place (`permission-spec.md` § App actions), where the app runs — its own folder, under the grants its own `permission` block declares there, as its own session holds them (the caller's session table is not changed): a read passes; a change needs edit there; a destructive action always asks the person. A turn a ceiling holds (another device's, a person's) reaches nothing in Linggen's own folder, which holds every installed app: from such a turn no app is reached through `AppTool`. For Yinyue on a turn the person asked her: what Ling is offered, judged as Ling's is (a destructive action asks the person, with the same card), and her `pet` reads. On a turn of her own: a read only.

What does not reach through `AppTool`, whatever `reach` says: a person's turn is held to the apps the owner gave them; a user-only app (`disable-model-invocation: true`); an app that keeps the caller away (`place.<agent>.absent_until`) or withholds the action from it (`place.<agent>.withhold`); a mission and an `agent_run` delegate (they have no `AppTool`). A tool that is `page_only` cannot be `anywhere` — the skill is refused at load.

An agent outside Linggen reaches the same `anywhere` actions through the MCP door's `app` tool (`mcp-spec.md` § The app tool), for the owner at this Mac only: a destructive action is refused there, and an app declaring `outside-agents: closed` answers only once the owner has opened it in Settings → Tools & MCP.

### Remote tools

`remote: true` offers a tool to another device's agent: the Mac lists it on the retained `mac/tools` topic as `<app>_<verb>` (`ListLibrary` → `dj_list_library`), and the caller runs it through the page door above. Only a shell tool that is not `page_only` and sits within the skill's grant is listed; any tier — the caller gates writes.

### What others read

At a shared table (`session.md`) another member reads a tool's call as labelled text, with the head of its result. A tool whose JSON result opens with words for its caller — instructions, a guide — names the facts others read instead: `others_read: [scene.place, scene.setup, scene.people.name]`. Each entry is a dotted path (through a list, each item's); the reader gets `{"scene.place": …}` with the paths present, in order. Output with none of them (a refusal) falls back to the head.

### A tool that plays sound

`sound: <field>` names the field of the tool's JSON result that is `true` once the call has made this Mac play sound (`sound: playing` for `{"ok": true, "playing": true}`). It is the tool's word after the fact, never a promise. While a page listens through the microphone, as in a live talk (`session.md` § A live talk), it is told, and waits, so that the voice does not hear the sound.

### A tool that brings a card

`card: figures` says that the tool's JSON answer holds a `card` object, drawn in the chat beside the agent's words: the page shows the facts, the model tells.

```json
{"card": {"title": "Dec 2026, up to Dec 11", "view": "2026-12", "groups": [
  {"name": null, "figures": [{"label": "Spent", "amount": "$982", "short": false}],
   "bars": [{"label": "dining", "amount": "$500", "share": 0.51}], "note": "$40 more than usual by day 11"}]}}
```

- Data only, words and amounts already written in the person's language (`LINGGEN_LANGUAGE`). At most 6 groups, each 1–3 `figures` and up to 6 `bars`; a long name is cut, a long amount or note refuses the card. A wrong shape is no card, never an error.
- The engine takes `card` out of every answer, so no model is sent it (an outside agent's neither); she is told in one line that it stands. The page door hands a page the answer as the script wrote it.
- It stands only in a turn that answers a person's own words: not in a mission, a turn of the agent's own or a delegate's. The same card stands once in a turn, two at most.
- A tap opens the tool's own app at `view`, as a tapped offer does (`linggen:view`, below).
- One gate checks it (`SkillToolDef::take_card`), one place says it stands (`AgentEngine::card_beside`, `engine/tool_card.rs`), one component draws it by kind (`ToolCardView.tsx`). A second kind is a new case of `CardBody`. A kind the engine or the page does not know draws nothing.

### A live talk: `live.instant`

```yaml
live:
  instant: [write_board, start_lesson, lesson_over, next_unit]
```

In a live talk (`session.md` § A live talk) the voice holds `text_side`, one
`memory_search` and only the tools the app names here: answered at once, with
no words around them, and named in the voice's prompt. Any other tool of the
app is her text side's work, reached through `text_side`. The key is general:
any app may declare it, and an app that declares none gives the voice nothing
of its own.

Away from the app, at home or in another app, the voice has those of its
instant tools the app offers there: `reach`, `withhold`, `absent_until`,
`page_only` and the person's app limits decide, as for `AppTool`
([Reach](#reach-offered-anywhere)); a game's or a lesson's stay in it with
`reach: here`. She calls one by its own name, or as `<app>__<tool>` where the
engine, the place or another installed app has that name too. Letters, digits,
`_` and `-` only, 64 at most: a name a voice service would refuse is left out.

An instant tool is one step, with no search and no thinking,
and answers within the call door's ~1.5 s (`session.md` § Two sides and the
shared view); work that needs more is her text side's, handed off with
`text_side ask`. (`live.told` is gone, 2026-12-21: every place now tells her
only the first answer to her own asks and a card.) Lingyu's page-answered tools are its list, and a skills test holds it equal
to the page's own (`LiveDecl` in `engine/skill/record.rs`; read by
`is_instant`).

```yaml
live:
  modes: [realtime]
```

`live.modes` names the modes a talk may open in at the app's place
(`session.md` § A talk's two modes): `realtime`, `cascade`, or both. Absent
(or naming no known mode), both. A lesson that needs the live voice names
`[realtime]`; an open is refused `mode_not_here` for another.

### Output budget

`max_output_bytes` caps each of stdout and stderr at 64 KB by default. Past
the budget the head and tail survive and the dropped middle becomes a marker
line naming how much went missing, so the model narrows its next call instead
of reasoning from a silent cut. Raise it for a tool that legitimately reports
more; lower it for one whose script can spill. A tool that returns a page
dump or a raw probe payload should return a summary instead — the budget is a
backstop, not a licence.

### Permission tier

Shell and HTTP tools obey the skill's `permission.mode`. A `tier: read` tool runs ungated when the skill is in read mode; `tier: edit` or `tier: admin` prompts the user. Data tools have no side effect to gate, so `tier` is ignored. Omitting `tier` defaults to `admin` (the strict default). `tier: destructive` marks a tool that destroys what it acts on (delete, overwrite): it needs what `edit` needs, and a model that calls it is always asked first, whatever was granted (`permission-spec.md` § App actions); the app's own page runs it as it runs an `edit` tool.

### Reuse across kinds

App skills automatically receive a built-in `PageUpdate` data tool — you do not declare it. A skill's `allowed-tools:` may also name an MCP server (`mcp__memory`) or one of its tools (`mcp__memory__memory_search`); a whole-server entry expands to what that server currently advertises.

Tool definitions are parsed once at skill-load time. Editing `tools:` requires a server restart to register; editing scripts pointed to by `cmd:` does not.

## Service skills — retired

`provides:` / `implements:` marked a skill as the backend for a capability the engine defined, so two memory skills would expose identical tool names and users could swap one for the other. Neither field is read by the engine and no skill declares one; the concept's only instance, memory, became an MCP server instead (`mcp-client-spec.md`). A server states its own tools, which is the same swappability without the engine standing in the middle naming things for it.

## Device sync

A skill's UI only exists while its panel is open, so a skill cannot answer a paired phone on its own. Rather than let each phone-integrated app grow a bespoke server module in the engine (the kernel-boundary violation above), a skill **declares** the directory it wants served:

```yaml
sync:
  dir: ~/Music/DJ           # what to serve
  topic: dj                 # publish <topic>/library-changed when it changes
  items: [mp3, m4a, flac]   # extensions that count as a primary item
  subdirs:
    karaoke: .karaoke       # named subdirs the skill may serve from
  companions:               # sidecar files resolved from an item's stem
    - { name: lrc,           exts: [lrc] }
    - { name: cover,         exts: [webp, jpg, png] }
    - { name: karaoke_audio, subdir: karaoke, suffix: " (Karaoke)", exts: [mp3] }
  on-list: bash $SKILL_DIR/scripts/chase.sh   # optional — run in the background on each listing
  share:                    # optional — the owner may share this folder (Share, below)
    lists: { file: library.json, key: playlists, items: files }
```

The engine then serves four generic routes, keyed by skill name — it never learns what the files mean:

| Route | Purpose |
| :---- | :------ |
| `GET /api/skill-sync/{skill}/items` | Every primary file with its size and resolved companions |
| `GET /api/skill-sync/{skill}/file?name=…[&dir=…]` | One file; `dir` must be a declared subdir |
| `GET /api/skill-sync/{skill}/devices` | Paired devices joined with their per-device sync ledger |
| `POST /api/skill-sync/{skill}/have` | A device reports its full inventory, replacing its ledger row |

The files served are the declared folder as the asker's account has it (§ Data per account: the declared `dir` for the home account, its own root's `sync/` for another). The ledger lives at `{skill}.json` in the asker's account's place (`~/.linggen/sync/` for the home account, `storage-spec.md` § Accounts), `/devices` lists only that account's devices, and it tracks only primary items — companions are extras, not coverage. Serving is read-only and plain-name-only: anything path-like is rejected, and subdirs are chosen by parameter, never by a path inside the name. `topic` additionally starts a debounced watcher so devices are pushed to instead of polling.

A download that broke off goes on. Every file answer carries an `ETag` (length and write time); a device that holds the first N bytes asks with `Range: bytes=N-` and that tag in `If-Range`, and gets `206` with the rest, only of that very file. Changed since, or asked without the tag, it gets the whole file with `200`. Both doors (`skill-sync` and `skill-share`) answer from one place, `skill_sync::serve`. On the media channel the same is said as `from` and `tag` (`webrtc-spec.md` § Media channel).

`on-list` is a shell command the engine runs each time a device asks for `/items`, so a skill can bring its folder up to date while none of its pages is open (DJ chases missing lyrics). It never delays the listing: the run starts in the background, at most one per skill — a listing that arrives during a run starts nothing. It runs like a declared edit-tier tool in the skill's working folder (`$SKILL_DIR`, the grant check, a process-group kill after 30 minutes), outside the per-skill tool lock, so it keeps its own lock if it writes. No model is involved.

**Share.** An app that declares `share` lets the owner open this folder to the household (`product-spec.md` principle 9's one exception). Declaring it shares nothing: it offers a switch, off until the owner turns it on at this Mac, and the app's own settings page shows it.

| Route | Purpose |
| :---- | :------ |
| `GET /api/skill-share/{skill}` | `{on, at_this_mac}`: the owner's switch, and whether the asker may move it (admin) |
| `PUT /api/skill-share/{skill}` | `{"on": bool}`, only at this Mac |
| `GET /api/skill-share/{skill}/items` | `{items, lists}`: the rows `/api/skill-sync/{skill}/items` gives the owner, and the app's lists of them |
| `GET /api/skill-share/{skill}/file?name=…[&dir=…]` | One file `items` names: an item or its companion, nothing else in the folder |

The last two answer another account whose group has the app, while the share is on (`permission-spec.md` § What the owner shares of an app); else `403` `not_your_app` or `not_shared`. `lists` is optional: `file` is a JSON file of the app's data (in its data folder, or for the home account beside the app's own files) that holds under `key` an array of `{name, <items>: [file names]}`; only each list's name and those of its items that are in the folder are given. Reading a share runs no `on-list`, writes no ledger and tells the owner's app nothing. A phone in reach is greeted again when a share it may read is turned on or off (`webrtc-spec.md` § Identify).

Ingest (a device writing *into* the Mac) is not covered — that still needs a skill's own server half.

## Cloud

A skill that wants the account behind it — a game played on the Mac and the phone, with a pace — **declares** what linggen.dev keeps for it. The engine does all the talking; a skill bundle never calls out.

```yaml
cloud:
  save: data/state.json   # a file in the skill dir, kept in step across devices
  meter: my-game          # a rolling token window, sized by linggen.dev
```

- **Declaring `cloud` makes the skill need an account.** A turn in a session bound to it — and a page's tool call (below) — is refused with `AUTH_REQUIRED:` when signed out. Only an installed (`~/.linggen/skills/`) skill named `[a-z][a-z0-9-]*` keeps a cloud; a project copy of the same name keeps none.
- **`save`** — one path, or a list (`save: [data/state.json, data/worlds]`, files and folders) kept as one bundle. Pulled at a turn's edges and when the page syncs; after each model call a change made here is only **pushed**, never pulled. The site versions it. One side moved: it is taken whole. Both moved: the copy further on by `further` wins (without one, the account's), a tie goes to the account's, and the loser is never destroyed — each file it had is copied to `<file>.conflict-<unix secs>` beside the save (the account's copy too, when this machine's wins). Ledger: `~/.linggen/sync/cloud-{skill}.json`. Every path must stay inside the skill directory. The site keeps at most 64 KB per save.
- **A save is its account's** (`product-spec.md` design principle 9). The home account's save is the app's existing files with the ledger above; another account's, of an app that declares `data: per-account`, is the files under its own root with its ledger in that root's `cloud/` (§ Data per account, `storage-spec.md` § Accounts). The ledger and the facts name their `account`; one naming another account counts as none, and one naming none is the home account's, at its existing place only. **This Mac syncs a save with linggen.dev only for the account it is signed in to**, with its own sign-in, checked again at each call: signing another account in pulls that account's saves into its own root under its own ledger and leaves the home account's files and ledger as they are; signing the home account back in finds them as it left them. Any other account's save — a phone of another account using the app through this Mac — is never synced from here; that phone syncs its own save with the account's copy itself. Whose save a use reaches is decided once (`cloud_save::target`, from the reach `account::data` gives).
- **`further`** — which copy is further on, when both moved: `{file, by: [...]}`, one JSON file of the save compared entry by entry, the first difference deciding. `{count: k}` the longer list; `{rank: k, order: {file, list, key}}` the later place in a list from a JSON file of the skill (only when both are in it); `{number: k, within: [keys]}` the larger (not a number = -1), only where the `within` keys are equal; `{time: k}` the later RFC 3339 instant (only when both read). `newest: n` on one `number` entry (never with `within`): the largest value the installed skill plays — a side past it was written by a newer build and wins before any entry is read, so an older build never writes over it; otherwise the entry stands in its place. A side without the file never wins. `rise: true` marks a milestone entry (below). The engine cannot bring a save to the skill's version, so order first what reads the same at every version: a save only migrated first must never beat one further on in play (2026-11-12 — Lingjing now orders `done_scenes`, then `version` with `newest`, then the ladder; the phone compares the copies as they are too, since 2026-11-21, and the shared cases `lingjing/tests/further-cases.json` hold both readers to one answer). A phone that plays the same save ships the same declaration and decides by it, so every route picks the same winner. A shape the engine cannot read only warns.
- **`ignore`** — top-level keys of `further.file` that are not progress: stamped by reading or by the clock, never by play (`ignore: [updated, last_seen]`). Needs a readable `further`; otherwise it only warns and the save is compared raw. The ledger's hash of the save, and every "do the two copies agree", are taken over the file with these keys removed and its JSON read in canonical form (key order and spacing do not count); other files are hashed as they are. So a stamp alone is no move (nothing is pushed for it), and **both moved** with the same progress on each side only settles the ledger — no winner, no copy. A conflict copy is written only for a file that differs from the winner in more than ignored keys, and each file keeps its newest 5 `<file>.conflict-<digits>` copies (older ones of exactly that name in that folder are deleted when a new one is written). Without `ignore` everything is compared byte for byte, as before. A ledger written before `ignore` holds the raw hash: it proves the save unmoved only while the files still hash to it that way (then it is rewritten); otherwise the save counts as moved once and goes through `further` — harmless. `further` itself still reads the original files, `updated` and all. A phone that plays the same save ships the same list (`further.ignore` in its bundle) and applies the same rules to its own copies. Keys a play earns or `further` decides by (but its last `time` tie-break) never belong here.
- **Subscribers only** — linggen.dev keeps a save for a subscribed account (a trial counts) and answers any other 402 `{error: 'not_subscribed', kept, updated_at}`; a lapsed copy is kept and comes back on resubscribing. The engine then plays local-only, quietly: a refusal is believed 15 min per sign-in (no edge, push or page asks before), and the ledger is left as it was. The facts — `{cloud: on|off|lapsed|unknown, kept_at, synced_at, rose_local_at}` (`lapsed`: not subscribed now, a copy kept — it may predate the gate, so it never means the person once subscribed; `rose_local_at`: the first move up a `rise` entry while local-only) — go to the page on `GET /api/skill-cloud/{skill}` and the sync's answer (`save`), and to the skill's tool commands as `LINGGEN_CLOUD_SAVE` (JSON) — each the asker's own account's, and only for a save this Mac syncs (above). Facts only: the page or the agent says them. State: `~/.linggen/sync/cloud-{skill}.state.json` for the home account, beside the ledger in an own root's `cloud/` for another.
- **`skip`** — file or folder names left on the device at any depth (`skip: [art]`): never pushed, never written or removed by a pull. Keeps pictures out of the 64 KB save.
- **Save lock** — every writer of the save (the engine's pull, the skill's own scripts) holds `<first save path>.lock`: created exclusively (O_CREAT|O_EXCL) holding the writer's pid, retried every 25 ms for up to 5 s, and removed and retaken when older than 10 s. Files named `*.lock`, `*.tmp`, `*.conflict-*` are never part of a save.
- **Page event** — when a pull replaces the save, the skill's page hears `{type: 'linggen-skill-event', event: 'save_changed', payload: {skill, version, conflicts}}` from its embedded chat, and reads again.
- **`meter`** — checked before every model call and fed each call's tokens after it, whatever model answered — the prompt not served from the provider's cache, plus the output (`TokenUsage::metered`): a pace counts what the user did, not the cached world. A spent window refuses the call with `BUDGET_EMPTY: refill_at=<unix secs>`, and the chat says when it frees up. Around each call rather than each turn, because an AskUser-driven sitting is one long turn. linggen.dev unreachable → the call goes ahead: a meter is a pace, not a lock.
- The page reads `GET /api/skill-cloud/{skill}` (signed in, the meter's reading) and calls `POST /api/skill-cloud/{skill}/sync` on open and after a change it made itself. Both answer for the asker's own account (403 `not_your_app` when it does not reach the app): `signed_in`, the meter and the save's facts only when this Mac is signed in to that account; otherwise `{signed_in: false, meter: null, save: null}`, and the sync is refused 401 — the same whether this Mac is signed in or not.
- **A paired device** (a phone that plays the same game on its own) reads and writes its own account's save over the WebRTC channel only: `GET /api/skill-save/{skill}` → `{fingerprint, body, rest_s}` (the bundle above) and `PUT /api/skill-save/{skill}` `{base, body, over_changes}` → `{done: saved | stale | in_play}` (`account/cloud_save/peer.rs`). Only a peer that names an account the relay has vouched for (`permission-spec.md` § A paired device's standing follows its account) is answered (403 `unverified`, `not-identified`), and it reaches that account's save as the account reaches the app: the home account's existing files, another account's own root (403 `not_your_app` for an app that account does not reach). A write lands only on its base fingerprint (`stale` otherwise, with the save as it is now); `over_changes` (the device won a conflict) keeps each replaced file as `<file>.conflict-<unix secs>` and waits until the save's progress has stood still 10 min (`in_play`; `rest_s` is measured from the last write that changed the progress fingerprint — a page stamping only `ignore` keys does not hold it off — `account/cloud_save/rest.rs`; the device tries again once that rest is due). A landed write sends the page `save_changed` with any copies; the account's copy is left to the edges above (the protocol carries no cloud version, so the Mac's cloud ledger is not refreshed — the next edge finds the two sides of the same progress and settles it with no copy, see `ignore`). The device keeps the ledger and decides (linggen-mobile doc/lingjing-phone.md § Step 3).

## Product

`product: cfo` names the Linggen Cloud product a skill's turns bill to: the engine sends it as `X-Linggen-App` on every Linggen Cloud call in a session bound to the skill. Absent, turns bill the account's shared `linggen` bucket. linggen.dev accepts only products it knows (an unknown one is refused with 400 `unknown_app`), so declare one only when the site sells it. Unlike `cloud`, it needs no sign-in of its own.

## Closing question

A skill whose rules always know what the user must choose next — a game's scene, a riddle — can make sure a turn never ends without that choice on screen.

```yaml
closing-ask: true
```

- Each of the skill's tools may return JSON with a top-level `ask`: `{header, question, options: [{label, …}]}` (2–6 options; extra fields on an option are the skill's own). The latest one is the turn's closing question; any AskUser clears it.
- The model is still told to AskUser it. When the model ends its turn on words alone, the **engine** asks it — a real AskUser call in the transcript, the same widget, the same answer path — and the loop goes on with the answer as the tool result. Labels only reach the widget.
- Asked at most once. Unanswered (skipped, timed out) → the run ends there, with no further model call.

## Queue

A message sent while a session's agent is mid-turn is queued. What happens to the running turn:

- **`steer`** (default) — the turn stops at its next step and the message is taken up next (ordinary chat: the user redirects the agent).
- **`after-turn`** — the turn plays out: its tools, its words, its question. The message runs when the run ends, unless the person presses Steer on it (`session.md` § Message queue).
- Either way, **a message never cancels an open question**: an AskUser (or a permission prompt) stays on screen until it is answered or skipped, and the message waits behind it.
- The rule is the skill's of the place both stand in. A message from another app's page than the running turn's waits for that turn to end, whatever either skill declares (`session.md` § A turn's place).

## Memory scan

`memory-scan: false` says that what is said in the app's turns is practice or play: a sentence said to use a tense is not a fact about the person. The nightly scan then leaves out every row whose place is the app, in whatever session it stands, so a day with a lesson in it is read without the lesson; a chat of the app's own is not read at all. Nothing else changes: the app joins the day.

During a live talk there, her text side's look (`session.md` § Two sides) writes memory only while her voice's own `remember` ask is open (not dropped, and the look serving it not over: that whole look may write); any other look's write is refused ("practice place: not kept"), whatever the model claims (`user_directed` does not pass). Facts are kept after class, by a turn that is not a look, as anywhere: what Ling saves with her memory tools in a typed turn or the after-class turn is kept like any other (decided 2026-12-19, design-lesson-quality § 3). The one place that decides it is `practice_place_refuses` in `engine/tools/memory_mcp.rs`.

An app that is not installed stays out of the scan the same way. The one place that decides what the scan reads is `stays_out` in `crates/linggen-memory/scan/linggen_rows.sh`; the engine reads the same word as `Skill::practice` (exactly `false`, as the script does).

## Data per account

All data follows the account (`product-spec.md` design principle 9). `data: per-account` declares that the app keeps each account's data apart: the Mac's home account keeps the app's existing places (its folder's `data/`, its declared `sync.dir`), and any other account that may use the app has a root of its own (`storage-spec.md` § Accounts). The engine decides whose root a request reaches (`account::data::app_root`); the app reads where its data is from what the engine hands it, and never decides it again.

- **Undeclared, home alone.** An app that declares nothing is the home account's alone: reached at this Mac while the home account is signed in there, or from a device whose verified account is the home account. Every other account, a signed-out phone, and this Mac signed in to another account are refused at each of its doors (`not_your_app`, `permission-spec.md` § An app's data follows the account) and are not shown it.
- **Installed skills only.** A project or compat copy's `data:` is ignored, and that copy is the home account's alone.
- **What is kept per account is `data/`.** A declaring skill is refused at load, with the reason, when its name is not of `[a-z0-9-]` or a `cloud.save` path lies outside `data/`. Any word other than `per-account` is refused like any wrong frontmatter value.
- **Where the data is, the engine tells.** Every command the engine runs for an app — its tools (the model's, the page's door, `AppTool`, a quest stamp, a notice's facts, `sync.on-list`, a mission's `run-if`), a `bash` app's entry (`RunApp`, `/name --web`), and a page's shell command at the app's place (`/api/bash`) — is given, in its environment:

  | Variable | Home account | Another account |
  |---|---|---|
  | `LINGGEN_APP_DATA` | the app's folder's `data/` | `accounts/{folder}/apps/{skill}/data/` |
  | `LINGGEN_QUESTS_DIR` | `quests/` | `accounts/{folder}/quests/` |
  | `LINGGEN_SYNC_DIR` | its declared `sync.dir` | `accounts/{folder}/apps/{skill}/sync/` |

  `LINGGEN_SYNC_DIR` is set only for an app that declares `sync`. An account's folders are made, empty, at its first use; nothing of the home account's is copied in. The command's working folder and the app's shipped files (its pages, `config.json`, `state/`) are the same for every account. An app reads and writes its data only where these say; an app that reads none of them keeps working for the home account alone.
- **The page's data files follow the asker.** `GET /apps/{skill}/data/…` serves the asking account's own data folder: the home account's in the app's folder, another account's in its own root. The app's other files are shared — but what lies in its folder and is the home account's own (every file an update keeps as the person's, § What an update keeps: `config.json`, `state/`, a `keep` path) is served to the home account alone. A picture drawn in the app (`GenerateImage`, drawn by Linggen Cloud's `qwen-image-3.0` for a subscriber, $0.03 a picture: `models.md`) is kept under the drawing account's `data/pictures/`.
- **The cloud save is the account's** (§ Cloud): another account's save is the files under its own root, with its own ledger; it is synced with linggen.dev only while this Mac is signed in to that account, and its commands are told `LINGGEN_CLOUD_SAVE` exactly then.
- **What an agent reads of the app is the account's.** A skill's `place.<agent>.absent_until` flag and its `world-line` file are read in the app's folder as the account the session, turn or reader carries has it — the existing folder for the home account, the own root for another; an account that does not reach the app keeps the agent away and shows no line.

## Quests

A paired phone tells the Mac that a kind of thing happened, and when (`doc/phone-facts-design.md`). A skill takes the kinds it cares about:

```yaml
quests:
  stamp: bash scripts/quest.sh stamp {id} {at}   # the one writer of quests/<app>.json
  facts:                                          # phone fact kind → quest id
    photos-clean: shifu-clear
```

- The engine runs `stamp` in the skill's working folder (edit tier, within the skill's grant, one call per skill at a time, 10 s timeout). It fills `{id}` (`[a-z0-9-]`) and `{at}` (`YYYY-MM-DDTHH:MM:SSZ`) as quoted words, only after checking both.
- The writer must never move `done_at` back, and must exit 0 once the file holds the stamp or a later one. Any other exit is a failure, and the engine tries again when the phone next connects.
- The engine names no app: a kind stamps whatever declares it.

## Notices

A skill may declare the lines Yinyue may tell a closed phone, pushed by the
Mac (`notices:`, a list of `{line, tier, prompt, after?, facts?}`). When the
skill's `after` mission ends well the engine runs `facts`; what it prints
(`{key, facts, route?, until?}`) is queued, and at the line's time, if the
phone has not told it, she writes it from the skill's `prompt` and the Mac
seals and pushes it. Code may also raise one with `POST /api/push/notice`.
Wire, timing and dedupe: [phone-push-spec.md](phone-push-spec.md).

## Offers

A skill may declare what Yinyue offers when the resident raises a problem
(`offers:`, problem key → up to three of `{tool: <one of its tools>, args?}`
or `{open: <a view of its page>}`). The person taps the offer; it runs as a
page button would. An entry naming no declared tool, or a page the skill does
not have, is logged and left out. See
[perception-spec.md](perception-spec.md) §5.

The same keys serve the skill's own app moments: a moment that names a key
(`POST /api/yinyue/event {…, offers: "<key>"}`) lets her line carry that key's
`open` entries as buttons — its `tool` entries are never offered from a moment
(`lingjing`: `offers: { lingtian-ripe: [{open: lingtian}] }`, posted by its ripe
mission). Declare one only to open a certain view: a moment that names none
already offers the app's page.

## Place

An agent's soul is the same everywhere (`doc/persona-design.md`). A skill's sessions seat the agents it declares (`members: [ling, yinyue]`, the lead first; absent → the lead agent alone — `doc/session.md`). For the lead, the SKILL.md body already is its place. `place:` is for the other members at the skill's table, keyed by agent id:

```yaml
members: [ling, yinyue]
place:
  yinyue:
    text: At the player's side, on the road with them.
    withhold: [Look, Resolve, Move]
    absent_until: {file: data/state.json, path: companion.joined}
```

- **Text** (a plain string, or `text:`). When that agent sits at the skill's table as a member who isn't its lead, the engine puts the text under `## Where you are`, after the soul and voice, in place of the engine's member block (`agents/places/member.md`) — and the SKILL.md body is the lead's, never hers. A member with no entry gets the member block. An entry for the lead is ignored — its place is the SKILL.md.
- **`withhold`** — the skill's own tools that agent never calls, however it reaches them: not registered for it at the table, not offered through `AppTool` anywhere (a game's story moves are its storyteller's). It names only the skill's own tools a model is offered; any other name refuses the skill at load. Everything else the agent's turn holds is unchanged (`session.md` § The app's tools and hers). Absent: nothing withheld.
- **`absent_until`** — the agent isn't in the skill's sessions until the value at `path` (dot-separated keys) in the skill's JSON `file` (relative to the skill folder) is set: present and not `null`, `false`, `0`, `""`, `[]` or `{}`. Read on every check; unreadable counts as unset. `session_file: "data/saves/{{session.save}}/state.json"` is the file a session bound to those session params reads instead (§ Session parameters) — used when the session holds every value it names, `file` otherwise; a path that climbs out of the skill folder reads as unset. Checks with no session (an app moment naming only the skill, `AppTool`'s list for another app) read `file`. While absent:
  - a message addressed to it in the skill's chat runs no turn and keeps nothing: `/api/chat` answers `{"status": "absent", "agent_id", "session_id"}`, and the embedded chat posts `linggen-skill-event` `agent_absent {agent, text}` to the page, which says its own line;
  - an app moment for it naming the skill's chat (or the skill as `app`) is refused (`409 absent`) and never queued;
  - the avatar's box, while a stage in that chat holds it, talks on its own thread instead.
- A skill that declares no gate for an agent follows the machine: an agent that appears only once met (`met_when`, `agent-spec.md`) is not at that skill's table before it is met. A skill's own `absent_until` stays authoritative at its own table.
- An entry with any other key, or a value of the wrong type, is logged and keeps that agent away — a gate written wrong never lets its agent in early; the rest of the skill still loads.
- The engine names no app and no agent: it matches the speaking agent's id against the keys.

## Session parameters

A session of a skill can be bound, when it is made, to values the skill declares — a game's save, a ledger's account. The engine never knows what a value means; it keeps it with the session and hands it to the skill's own commands.

```yaml
session-params:
  save:
    pattern: "[a-z0-9][a-z0-9_-]{0,31}"   # the whole value must match
    description: A scratch save under data/saves/<name>/.
```

- **Declare.** Each name is `[a-z][a-z0-9_]{0,31}`. `pattern` is anchored by the engine; without one a value is a plain word (`[A-Za-z0-9][A-Za-z0-9_.-]{0,63}` — no `/`). Whatever the pattern, a value is never empty, never over 128 bytes, never opens with `-`, and holds no control character. A bad name or a pattern that doesn't compile is logged and dropped: nothing can be bound to it.
- **Bind.** `POST /api/sessions` with `skill` and `params: {save: "test"}` (`createSession(title, skill, params)` in `/shared/api.js`; `mount(el, {params})` in the chat bridge — every New chat in that mounted chat carries the same values, and its session list shows only sessions bound exactly so). An undeclared name or a refused value: 400 with the reason. One session, one value per name, set once — a different save is a different session. The value is kept in the session record and survives restore. `GET /api/skill-sessions` lists each session's `params`; a page resumes only a session bound as it is now (`pickResumable(boundTo(list, {save}))` — `boundTo(list)` keeps the unbound ones).
- **Read in a command.** `{{session.<name>}}` in a tool's `cmd` is the session's value as one quoted word — the model's calls, the companion's `AppTool` from that session, and the page door with `?session=`. Without a value it is `''`, like a missing arg — so a script given an empty value does what it always did: `--save={{session.save}}` arrives as `--save=` and means the main save. The value is checked against the declaration again before every run; a value it now refuses fails the call and nothing runs. A session's values belong to its own skill: another skill's tools called in it see none. A `{{session.<name>}}` the skill doesn't declare stays literal and is named in the log at load.
- **Read in a gate.** `place.<agent>.absent_until` may name `session_file:` — the state file a bound session reads instead of `file` (§ Place).
- No `params`: the session runs the skill exactly as before.

## Senses

A skill never goes online itself. What it may know of the person's real world, the engine reads for it — a **sense** the skill declares:

```yaml
senses: [weather]
```

- **`weather`** — the current weather where the person is, from Open-Meteo (keyless: geocoding + forecast), read at most every 30 minutes; a place is tried at most once per 5 minutes, a failed read included. A reading belongs to the place it was read at (by coordinates, not name). The place finds itself: with no city typed, the engine asks linggen.dev `/api/geo` (Cloudflare's view of the IP; no OS location permission, nothing stored) and looks again every 6 hours (a failed lookup waits 10 minutes). A typed city wins and is kept; clearing it goes back to automatic. Off means nothing is fetched at all, the lookup included.
  - Every tool command of a declaring skill (the model's calls and its page's `/api/skills/{skill}/tools/{tool}` alike) gets `LINGGEN_WEATHER`: `{kind, code, temp_c, is_day, city, at}`, `kind` one of `clear · cloudy · fog · rain · snow · storm`, plus when known `wind_kmh`, `gust_kmh`, `wind_dir` (degrees it blows from), `latitude` and `country_code` (ISO). Wind is never a kind. Absent while off, unset or not read yet. Never waits: a stale reading is handed over while a new one is fetched behind.
  - `GET /api/senses/weather` → `{city, auto, off, reading}` (`city.auto` / `auto`: found by IP, no city typed). `PUT /api/senses/weather` with `{city: "Harbin", lang?}` types the city (404 `not-found` when no place has that name), `{city: null}` clears it back to automatic, `{off: true|false}` switches it. Kept in `~/.linggen/senses/weather.json`.
  - The engine also serves `/shared/sky.js`, the weather painter: the main web UI draws the falling weather over itself with it (`overlay: true` — particles only, no tint, clicks pass through; off in Settings → General → Weather), and its top bar shows the reading. A skill page may opt in (`import { mountSky } from '/shared/sky.js'`), as an overlay or as a sky background; pages that don't are untouched.
- **`user_words`** — the person's own last messages in the session, as typed, so a script that keeps a quote can check it was really said instead of trusting the model's copy. Every tool command the model calls in a session gets `LINGGEN_USER_WORDS`: a JSON array of strings, newest last, at most 8, each cut at 500 characters; hidden rows and tool observations left out. Never handed to a skill that does not declare it; a page's own tool call has no session, so none.
- An unknown sense is logged and ignored. The engine names no app: every sense is general, and any skill may declare it.

## World line

An installed skill may give its app one line in the world block every session
a person is in is given (`perception-spec.md` §2):

```yaml
world-line:
  file: data/world.json
  fields: [notes, pinned_title]
```

- `file` — a `.json` file inside the skill's folder (a plain relative path; a
  link that leads out of the folder gives no line). The skill's own code keeps
  it current; the engine only reads it, at most 16 KB.
- `fields` — 1 to 6 top-level keys of it (`[a-z0-9_]`, each once), in the order
  the line shows them. A string is shown as written, a number or boolean as
  JSON prints it; anything else is left out.
- The line: `notes-demo: notes 12 · pinned title Garden plan · 5m ago` — the
  name, each field as `label value` (`_` read as a space), the file's age.
  48 characters a value, 160 a line; at most 8 app lines (the most recently
  changed stay); a file older than 7 days gives no line.
- The engine never interprets a value. A comparison the agent should see is
  the skill's to write (`hrv: "27 ms · usual 35"`). Nothing private belongs in
  it: every agent in every person's session reads it.
- A bad declaration, or one in a project or compat copy, is logged once and
  ignored; the skill still loads.

## App skills

A skill with an `app:` section is a runnable app — invoking it opens a UI.

| Kind | Model involvement | Example |
| :--- | :---------------- | :------ |
| **Standalone** | None — pure frontend | `arcade-game` (Snake, Pong, Tetris) |
| **Interactive** | App UI talks to the agent via the session API | `lingjing`, `apple-shifu` |

Three launcher types: `web` (static files in an embedded panel), `bash` (run a script, stream output), `url` (external URL).

`title` is the name the launcher shows (`title: CFO`, `title: Apple Shifu`); without it the launcher shows the skill's `name`. The engine keeps no table of app names.

**Open is said by the window.** `RunApp` sends the launch with an id, and the window that opens the page answers `POST /api/apps/launched {launch}`; only then is Ling told the page is open. With no answer in 4 seconds (no window is open, or the browser refused a new tab it was not clicked for) she is told it did not come up and says so (`skill/launch.rs`, `Shown`).

`list: false` keeps a `web` app out of the desktop app's tab bar while leaving it installed and runnable — what a skill that isn't finished declares about itself. A launch (`RunApp`, `POST /api/apps/launch`) does not bring it up there; the person's own click on its skill card opens it in a tab. Defaults to true.

`settings` names a `web` app's settings page inside the skill (`settings: scripts/settings.html`). It appears under Settings → Apps even with `list: false`. Without a valid file inside the skill, the app still runs but has no settings page.

`allow` names the device features the app's page may ask for — `camera` and `microphone` (`allow: [camera]`, `allow: [microphone]`). The launcher frames a declaring app with `allow="camera"` (or `microphone`) and the engine serves its pages with `Permissions-Policy: camera=(self)`; a feature not declared gets `'none'` / `()`. In Linggen.app the shell grants a capture request only to the engine's own origin and only for a page under a declaring app; macOS asks the user once. A new feature name needs the Mac shell's usage text and entitlement first.

`assets` names the skill's asset-pack manifest, a JSON file inside the skill (`assets: assets.json`) listing heavy files (`path`, `sha256`, `size`, `pack`, `order`) the install may leave out. A listed file the skill's folder lacks is fetched in the background by its hash into the shared store (`~/.linggen/assets/sha256/`) and served at the same `/apps/<skill>/<path>`; until it is there that address answers 404 as for any missing file. Absent → nothing changes. `GET /api/assets/<skill>` reads what is wanted, held and failing per pack. `doc/asset-pack-spec.md`.

Interactive apps are **session-bound** — every message in the session activates the skill (tool restrictions, prompt injection). The app talks to the agent through the same WebRTC surface as the main UI; no custom endpoints needed.

### Page helpers (`/shared/*`)

The engine serves the helpers every skill page uses, one copy per engine:

| Helper | What it is |
| :--- | :--- |
| `/shared/channel.js` | The page's data path. Every engine call — `/api/*`, a `POST` to `/apps/<skill>/capability/*` — rides a WebRTC data channel; plain HTTP carries only the page's own files. Loading it routes the page's `fetch` for those paths, so `fetch('/api/…')` in skill code works unchanged. |
| `/shared/api.js` | Sessions, models, skill cloud, sign-in (`fetchModels`, `createSession(title, skill, params?)`, `listSkillSessions`, `boundTo`, `pickResumable`, …) over that channel. |
| `/shared/chat-bridge.js` | Mounts the chat panel (`/embed` iframe) and beats presence (over the channel; skipped while it is down). `mount(el, {params})` binds a new session (§ Session parameters) and hands the values to the chat (`/embed?params=`): its New chat makes sessions bound the same way, and its session list shows only those. `chat.send(text, {heard})` sends a line as the person's; `heard: true` says the page heard it spoken (its microphone, `/shared/hold-to-talk.js`): the saved row carries the row's `heard` mark and nothing else changes — for a person's line only, ignored for any other sender, kept the same when the line waited behind a running turn (`queue: after-turn`). The history views tell a page which rows were heard, and the chat draws a small mic on them; a line shown live from the engine's `message` event (one that waited in the queue, or landed in the day's session) carries no mark until the thread is read again. `chat.addMessage(role, text, {images, from})` shows a local turn with pictures (data: URLs or base64) as thumbnails and labelled as `from` (an agent id, e.g. `yinyue`) — for a turn the engine never sees. A turn the page posts through `/api/chat` into the mounted session is drawn by the engine's own `message` event, pictures included: don't also `addMessage` it. `onSkillEvent('asking', {waiting, permission})` says a question of the page's place waits in the chat: a page that hides its chat shows it then (`permission-spec.md` § Asking for permission). |
| `/shared/app-mode.js` | App-shell chrome (§ App-mode). |
| `/shared/hold-to-talk.js` | Hold to talk, one file: `createHoldToTalk(deps)` (press → record → hear → send), `newSpeechContext()` (the microphone's recorder) and the WAV encoder. The page owns the microphone (`app.allow: [microphone]`, § above) and passes the line on as `chat.send(text, {heard: true})`; Yinyue's avatar in the main UI is this same file, bundled as `@linggen/hold-to-talk`. The Mac must be able to hear (`GET /api/stt`). `deps.language` names the clip's language (a code, or `'auto'` for a learner: the model is told nothing); `deps.knock: false` keeps a hold from starting the model's download — the page asks `talk.status()` (read only; the engine's `next`: `never`, `download`, `working`, `downloading`, `retry`) and calls `talk.start()` only from the person's yes. |
| `/shared/page-press.js` | `standForPresses(app, {button: async args => ({done, said})})`: the page's buttons Ling may press (§ A button of the page). |
| `/shared/speak-aloud.js` | Read a line aloud in the engine's voice: `createSpeakAloud({fetch, newAudioContext})` with `say(text)` (clause by clause, `POST /api/tts`), `stop()` (a press of the microphone cuts her off), `prime()` (inside a click: the page lets sound run) and `status()` (`GET /api/tts`: `{speaks, natural}`, read only, starts nothing). The page decides when a line is read; the file only reads it. Yinyue's avatar has its own player (`ui/src/lib/eventHandlers/yinyue.ts`), tied to the pet store: two users, both stay. |

`api.js` and `chat-bridge.js` load `channel.js` themselves. A page that loads neither, but calls the engine, loads it first — as a classic script in `<head>` when an inline script calls the API while the page parses: `<script src="/shared/channel.js"></script>`.

Which channel a page uses, nearest first: remotely (linggen.dev) the connect page's tunnel worker, which already answers every request over its channel; framed by the engine's UI (the launcher) or by a skill page (its settings overlay), the frame above's channel; standing alone, its own — a hidden `/?channel=1` frame that opens one peer. A call made before the channel is open waits for it (20 s, then `NotConnectedError`); nothing falls back to HTTP. Byte replies (audio, images) arrive whole. A request body is text or JSON — the channel carries no `Blob` or `FormData`. `doc/webrtc-spec.md` § Skill pages.

**Addressing someone else in the app's chat.** A message that opens `@name`
(an agent's id or a declared alias — `@银月 …`) goes to that agent in the same
session, a member of its table; with no mention it goes to the session's
default responder. A member who isn't the lead holds what its turn holds
(`session.md` § Several members at one table), less the skill's own tools the
place withholds from it (`place.<agent>.withhold`). A page's own ask box sends its text into the
chat as `@银月 …` through the chat bridge. An app moment for her can carry
`session` (and `converse`) so her turn runs at this table —
`doc/agent-spec.md` § App moments — an app tells her, she speaks when it has gone quiet.

Every app skill receives a built-in `PageUpdate` data tool — the agent calls it whenever state the user should see changes, and the iframe re-renders. Each app defines its own page layout schema in its SKILL.md.

### App-mode (`?app_mode=1`)

When a skill page is open as an app tab in Linggen (`ui/src/apps/AppTabs.tsx`), the launcher appends `?app_mode=1` to the URL and drives shell-level UI affordances via `window.postMessage`. The same files run without `app_mode` and behave identically.

A page that wants this loads `/shared/app-mode.js` (one file, never a copy of its own), which:

1. No-ops if `URLSearchParams(location.search).get("app_mode") !== "1"`.
2. Listens on `window.message` and handles:
   - `{ type: "linggen:show-settings" }` → overlay `settings.html` over the page.
   - `{ type: "linggen:hide-settings" }` → hide the overlay.
   - `{ type: "linggen:view", view }` → land on one of the page's views, while it is up. A launch naming a view (a tapped offer's `open`) loads a page not up yet at `?view=<view>`; one already up in the desktop app's tabs is told by this message and never reloaded (`ui/src/lib/appView.mts`). In a browser, a tap in the app's own chat on a place of this same app reaches the page the same way: the chat bridge (`/shared/chat-bridge.js`) posts the message to the page's own window. So a page accepts it from the window around it or from itself, same origin only. What a view means is the page's own; an unknown view is ignored.

The shell never reaches into skill DOM; it only posts these messages.

The page may tell the host one thing back, by `window.parent.postMessage(msg, location.origin)` (same origin only):

- `{ type: "linggen:companion", companion: "hidden" | "shown" }` — whether the app's companion body (the desktop corner's 3D figure) may show while this page is open. A page whose story has no place for her yet says `hidden`. The launcher honours it only while that page is the active tab; switching tabs, the page reloading or navigating away, or `shown` brings her back. Default is `shown`, so a page that never says it changes nothing. Say it on every change. Her voice is untouched; only the body steps aside (`doc/agent-spec.md` § Surfaces).

### Persisted UI prefs (`<skill>:ui`)

App skills persist UI selections (active tab, selected playlist, time range, toggles) client-side so the user lands where they left off. Convention:

- One versioned localStorage blob per skill, key `<skill>:ui`, e.g. `{ "v": 1, "collection": {...}, "shuffle": true }`. All skills share the daemon origin — the key prefix is the namespace.
- Copy the standard helper into the skill's JS:

```js
const UI_KEY = '<skill>:ui';
const loadUi = () => { try { return JSON.parse(localStorage.getItem(UI_KEY)) || {}; } catch { return {}; } };
const saveUi = (patch) => { try { localStorage.setItem(UI_KEY, JSON.stringify({ ...loadUi(), ...patch, v: 1 })); } catch { /* ignore */ } };
```

- Write on change, merge into state at boot, and **validate restored values against live data** (a saved playlist may be deleted; a saved month may fall outside the imported range) — fall back to defaults, never render a dangling selection.
- UI prefs only — data lives in the skill's `data/` files. localStorage is per-browser and clearable; the page must render correctly from an empty blob.
- The desktop app's tab bar keeps its own blob (`linggen:launcher`, currently `{ v, active }`; `active: null` is the chat home) to reopen the last tab used. References: `dj/scripts/dj.js`, `cfo/scripts/cfo.js`, `ui/src/apps/AppTabs.tsx`.

## Install

Skills can declare an `install` field pointing to a script that runs once when the skill is installed. Used to seed directories, fetch binaries via `requires:`, or perform any other one-time setup.

```yaml
install: scripts/install.sh
```

Scripts run with `$SKILL_DIR` set to the skill directory and must be **idempotent**. The same hook runs on every install path — `ling init`, the WebUI Install button, `ling skills install`, and auto-install on first startup. On Linux neither `ling init` nor a first startup brings any skill (`cli.md` § init).

Missions ship in the skill's `missions/` folder and the engine runs them in place — no install-time copy, no `mission:` frontmatter field. A skill's mission gets that skill's tools. See "Skill missions" in `mission-spec.md`.

## Permissions

Skills can declare a `permission` request to ask for elevated access at activation. The user is prompted before the skill runs. **Each path declares its own mode** — there is no top-level default. A skill can ask for `read` on one path and `write` on another in a single block.

```yaml
permission:
  paths:
    - { path: ~/.linggen/skills/pulse, mode: edit }
    - { path: /tmp,                    mode: read }
  warning: "Pulse writes session JSON inside its own data dir; reads /tmp."
```

`mode` is `read`, `edit` (alias `write`), or `admin`. On approval, each `(path, mode)` pair is added to the session's grants — the cwd is not silently broadened. The block is the reach of the skill's own tools and of those its `allowed-tools` names; at an app's place Ling's other tools have of it the app's folder only. See `permission-spec.md` § At an app's place.

### Runtime grants for user-configured paths

For paths the user configures **after install** (e.g., a workspace dir set in the skill's settings page), the skill reuses the existing permission endpoint:

```
PATCH /api/sessions/permission
  { "session_id": "...", "path": "/abs/path", "mode": "read|edit|admin" }
```

Same endpoint the consent prompt calls when the user clicks "Switch this folder to {mode}". No new engine surface needed. Effects are session-scoped — skills wanting cross-session persistence store grants in their own data dir and replay the PATCH on iframe load. See `permission-spec.md` for the full contract.

For runtime context (briefs, voice samples, identity), the existing patterns suffice: engine auto-includes `~/.linggen/memory/{identity,style}.md` in system prompts; SKILL.md instructs the agent to `Read` skill-scoped reference files like `references/brief.md`. No separate "system prompt extension" API is needed.

## Skill tools

Beyond the built-ins and any MCP server it names, a skill can register its own:

- **Command tools** — execute a shell command with template substitution. Same gating as `Bash`.
- **Data tools** — pass structured data from the agent to the app UI (no shell, no side effects). The engine emits a `content_block` event; the app iframe receives it and re-renders. Enables real-time structured updates without text-tag parsing.

Skill tools are available only while the skill is active (transient invocation or session-bound).

## Activation modes

| Mode | Trigger | Scope |
| :--- | :------ | :---- |
| **Transient** | `/skill-name` in chat | Single invocation, then restored |
| **Session-bound** | Session created with `skill:` field | Each turn whose place is the skill — today every turn of the session (`session.md` § A turn's place) |

Session-bound, the skill's tools stand beside Ling's own in the owner's talk at an ordinary app: `allowed-tools` adds there and takes nothing away, and `[]` adds nothing. Every other turn at the skill's place — the companion, a mission, a subagent, a one-off, a person or device with limits, a model without native tools — holds `intersection(agent.tools, skill.allowed-tools)` and the skill's own tools. When that is empty, tool-related prompt sections (schemas, delegation, plan mode) are skipped — the agent runs as a pure conversational skill. `session.md` § The app's tools and hers decides which.

## Discovery

Loaded at startup and on file change (live reload).

| Priority | Path | Scope |
| :------- | :--- | :---- |
| 1 | `.linggen/skills/<name>/SKILL.md` | Project (highest) |
| 2 | `~/.linggen/skills/` | Global personal |
| 3 | `~/.claude/skills/`, `~/.codex/skills/` | Cross-tool compat |

All skill descriptions are included in agent context so the model knows what's available.

## Invocation

- **User** — type `/skill-name [args]` in chat.
- **Model** — invokes based on description match.

`disable-model-invocation: true` makes a skill user-only; `user-invocable: false` makes it model-only.

## Trigger symbols

Parsed from user input only (never from model output):

- `/` — built-in commands and skill invocation.
- `@` — file mentions.
- Custom triggers declared in frontmatter.

Matching order: system triggers → user-defined triggers → pass-through.

## Cross-tool compatibility

Same skill directory works in Linggen, Claude Code, and Codex. Linggen-specific fields (`trigger`, `app`, `provides`, `implements`) are ignored by other tools; everything else is shared. Skills installed under `~/.claude/skills/` or `~/.codex/skills/` are discovered by all three tools automatically.
