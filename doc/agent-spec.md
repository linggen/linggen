---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Agent — who is there and what they can do

- One Ling and one Yinyue on every device. A device is where a turn runs, not who answers.
- Ling does the work. Yinyue is the companion: she talks, notices, does what the person asks of her when it is quick, and leaves long work to Ling.
- A turn carries only the tools it needs. A short app index lets Ling reach further without loading every app.
- The same action runs through one writer on its owning device, whether called by a button or a tool.
- Yinyue chooses her own words from facts. She need not speak, and she never approves for the person.
- The phone runs the same design in its own code: one Chat and a registry of tool packs, not a synced Mac thread.

## Two agents

Ling runs tasks, operates apps and owns results and safety. Skills give Ling
specialized behavior without making a new identity. Yinyue is a peer,
not a manager or another worker. Both have one tool set and one gate: on a
turn the person asked her, at the owner's own table, she holds Ling's set
(less the question cards and `Task`, and less what an app withholds from her);
what needs the person's yes still asks them, with the same card. Her soul
splits the work: quick things she does, long work goes to Ling by
`agent_chat`. On a turn of her own (a herald, an app moment, a glance) she
holds a narrow set that reads, remembers and speaks: she never starts work.
One place decides which turn it is (`turn_place/toolset.rs`
`companion_turn`). The phone's loop does the same (linggen-mobile
`ChatMember.holds`): a turn the person asked of her holds the whole registry
less `continue_on_mac`; her hidden and forwarded turns hold the companion set;
a destructive call asks for the same yes. No phone pack is withheld by a
place yet.
Both share the [world and memory](session.md#beside-the-turn).

### Who answers

An explicit address goes to that member. Otherwise Ling answers when seated,
else the table's first member. No classifier chooses between them. Keep a
visible, removable `@Yinyue` address when the conversation is with her; clearing
it returns the next message to the default responder. A companion moment can
wake her without waking Ling. See [Addressing an agent](session.md#addressing-an-agent)
and [The thread](session.md#the-thread).

### `agent_chat` — inter-agent messaging

An explicit forward hands words to the other agent in a separate turn, not a
second answer in the current one. The recipient cannot forward again. Ling
can pass companion talk to Yinyue; she can pass work to Ling. This is a
local conversation, never the way to call a tool or hand work across devices.

### Persona

One soul per agent, used on both devices. Ling is calm, capable and honest;
plain chat needs no imposed writing style. Yinyue is 银月, the proud fox
妖王: dry, teasing and brief, direct when something hurts. A place says
what is true here and what each can do; it does not change who they are.
See [persona design](persona-design.md) for the soul and place rules.

### Appearing only once met

Yinyue appears once met in Lingjing. The declaration (`met_when`) supplies
that trigger; the latch is permanent, not part of a save that can be reset.
Existing history can establish that she was met. An app may still set its own
in-world presence rule. Before she is met, ordinary chat and permission
prompts work without her.

## Tools

### Two-tier model

Built-ins provide engine capabilities that need shared state or a common
safety gate. Skills declare domain tools without adding engine code. MCP
adds external capabilities through its own catalogue, including the memory
store; see the [skill spec](skill-spec.md) and [MCP spec](mcp-spec.md).

### Built-in tools

| Tools | Purpose |
| --- | --- |
| `Read`, `Glob`, `Grep` | Read files, find paths, search text |
| `Write`, `Edit`, `Bash` | Change files and run shell commands |
| `Task`, `SendMessage`, `TaskList`, `TaskOutput`, `TaskStop` | Delegate, contact a running child or parent, inspect and stop background work |
| `Skill`, `RunApp`, `AppTool` | Take up instructions, launch an app, reach a declared action |
| `WebSearch`, `WebFetch`, `ImageSearch`, `VideoSearch`, `GenerateImage` | Find sources, show real media or draw new pictures (`GenerateImage`: Linggen Cloud's `qwen-image-3.0`, subscribers only, $0.03 a picture — `models.md` § Linggen Cloud) |
| `browser_open`, `browser_read`, `browser_act` | Navigate, inspect and act in the controlled browser; same catalogue as MCP |
| `AskUser`, `EnterPlanMode`, `ExitPlanMode`, `UpdatePlan` | Ask a structured question and manage plan or progress state |
| `sense`, `recent_activity`, `note_write`, `note_done` | Read the room and activity log; keep agent-owned notes |
| `agent_chat`, `Express`, `Voice`, `answer_prompt` | Forward once, move the avatar, set mute, relay a person's answer |
| `lock_paths`, `unlock_paths` | Internal file locks, not model-facing |

### The tool catalogue

**Built:** Ling's typed Mac turns on native-tool models carry the directory,
`find_tools` and `use_tool`. Every tool is Ling's; her context does not carry
every manual. At an ordinary app she carries the same beside the app's own
tools, with [fewer in hand](session.md#the-apps-tools-and-hers). The voice's hand and
cards are built, and a live talk is opened with them
([session](session.md#a-live-talk)). **Not built:** the phone's catalogue.

One catalogue lists built-in tools, app actions, skills and MCP tools. An
entry has a name, a folder, one line, its full use, its class and where it may
be used. Every list, search and call reads it. It replaces `AppTool`, the app
index and the skills listing; it is not a fifth way beside them.

| Level | What the turn carries | Size |
| --- | --- | --- |
| In hand | The few tools most turns need, ready to call | Fixed: one declared list per driver (typed, live voice) |
| Directory | Folders, each with its tools' names while they fit, then a count and a few examples | Has a ceiling |
| Full use | Description and arguments, or a skill's instructions | Read when needed |

- **`find_tools`**: with nothing, the directory; with a folder, its tools;
  with words, a search by meaning; with a name, that entry's full use.
- The search asks the model memory keeps loaded (`memory_host/meaning.rs`), in
  any language. The entries are learned in the background; until then the words
  decide. There is always a nearest entry, so the answer says it may not fit.
- **`use_tool`**: runs one by name. The gate judges the named tool, never
  the wrapper; a call with missing arguments is answered with its arguments.
- A listed name called directly, without `use_tool`, is the same call: models
  do it, and the gate sees no difference.
- A live voice holds `VOICE_HAND` only (**The voice's hand**, below): no
  directory, `find_tools` or `use_tool`; the rest is her text side's. Who has
  what in hand is one function, `AgentEngine::in_hand` (`turn_place/toolset.rs`);
  the shorter names a voice calls are mapped in `catalogue/cards.rs`. Measured
  when a voice still held tools of its own: with the long descriptions a voice
  model often did not look things up; with nothing in hand it missed plain
  needs; with `RunApp` in hand it opened the music app instead of playing. So
  opening an app is an entry in the app's own folder.
- A voice's prompt says in a few lines what Linggen is and where its guide is
  (`linggen.dev/guide.md`, read with `WebFetch`); without them she said she did
  not know.
- **Where an action may be used.** By default Ling may use an app's action
  from any place. An app marks the ones that make sense only inside it (a
  game's moves, a lesson's record); `page_only` ones stay the page's. Two stay
  closed to an agent outside Linggen unless the app offers an action.
- **The voice's hand.** In a live talk the voice (`Side::Voice`,
  `Driver::LiveVoice`) holds `VOICE_HAND` (`turn_place/toolset.rs`), and no
  directory, `find_tools` or `use_tool`:
  - `text_side`, her one tool to her text side: `read`, `ask`, `remember`,
    `drop`, `answer` ([session](session.md#two-sides-and-the-shared-view)). It
    is answered at the talk's door and never enters the engine's loop.
  - `memory_search` (`mcp__memory__memory_search`): local, read-only, under a
    second, so a thing the person mentions is recognised inside her reply. It
    is the one name in her hand that is not instant, and it never needs a yes.
  - the tools the place declares `live.instant`
    ([skill-spec](skill-spec.md#a-live-talk-liveinstant)): answered at once,
    with no words around them.
  Everything else (saving, a lookup beyond one search, a change) is her text
  side's work, which holds her whole set at the place plus `tell_voice`, its
  word to her. `tell_voice` is in hand wherever a talk may open
  (`takes_a_live_talk`), so the text side's tool cards do not change at open
  and hang-up. A lock test holds that every name in `VOICE_HAND` other than
  `memory_search` is instant and none needs a yes.
- An ordinary app place adds its tools to Ling's; it does not replace them.
  So does the companion's when the person asked her. Missions, delegates,
  one-offs, her own turns and people with limits keep narrow sets:
  [The app's tools and hers](session.md#the-apps-tools-and-hers).
- Keep it thin: a directory and two tools, no ranking or recommendation. The
  search uses memory's embedding.
- The phone's toolboxes already find before they load; they join the
  catalogue later.

### Effective tools and permissions

Offering a tool and permitting a call are separate decisions. The effective
set comes from the [occasion](session.md#the-session-spec), the speaker and
place, less restrictions and withheld tools. A wildcard does not grant
authority or include listed-only tools such as `Express` and the note tools.
A capability the machine cannot run is omitted; the prompt can say why.
Dispatch checks the call, not just what was offered. Follow the session's
path grants and the caller's ceiling; see [permissions](permission-spec.md).

`AskUser` pauses the run for the person's answer; cancellation releases it.
Only pure workspace reads may reuse a cached result. Actions and reads of
live state run each time.

### Call deadlines

Built-in calls have a wall-clock backstop (usually 300 s; file searches 60 s).
On expiry the turn gets a timeout error and can continue. Tools waiting on
a person, child or shell use their own wait policies; declared app commands
can set their own time limit. A foreground shell that outlasts its wait
moves to a background task when the session can keep it; otherwise it stops.

### File and shell safety

Check the actual target path, not just the working folder. Absolute paths
can be valid; grants, protected-read rules and the caller's standing still
apply. Read before changing an existing file; read it again if it changed.
Shell checks classify the command and identifiable paths, with a deny floor
and one-time asks for outward actions. They are **not** a filesystem sandbox.
See [permissions](permission-spec.md) for exceptions and coding rules.

## App actions

### One writer per mutation (Mac)

Declare one typed tool per verb, with arguments that match that verb. A
button and an agent call the same app writer. The page can show a proposal
but does not apply a different version of the mutation. On the phone both
call the same app service. See [Custom tools](skill-spec.md#custom-tools).

### Tiers and confirms

`read` looks, `edit` changes, `destructive` needs a human yes; the Mac also
has `admin`. Classify the actual effect, including a remote mutation. An
agent's destructive call needs a one-time confirm on the executing side;
an OS confirmation counts, so do not ask twice. A person's tap is not an
agent decision: the app owns confirmation for its button, and the route
still checks access. Yinyue, asked by the person, calls an app as Ling does and her
destructive call asks the person with the same card; on a turn of her own she
only reads. An offer she carries runs only on the person's tap. See
[App actions](permission-spec.md#app-actions).

### AppTool

Home stays light. Where `AppTool` is offered, **Apps you can reach** is one
line per reachable app: what it is and which verbs it offers. `AppTool`
lists an app's declared actions or runs one as a typed call. The gate judges
the named action, not the wrapper. Only apps the person may use are listed.
App schemas do not all load at
home, and app instructions load only when taken up. See
[Reach](skill-spec.md#reach-offered-anywhere) and the [MCP app tool](mcp-spec.md#the-app-tool).

At an ordinary app Ling reaches the other apps as she does at home, through
[the tool catalogue](#the-tool-catalogue). A turn held to the app's set
(`allowed-tools`) is not offered the reach tool there. An app withholds its
own moves from a member with `place.<agent>.withhold`, however reached.

### The symmetry rule

The side that owns the data or OS capability runs the action. The other
side calls that tool with typed arguments, not a message to another agent.
Ordinary shared data changes on its local copy and travels by the app's
sync lane. Use cross-device calls for actions that need the other device.
Show where the action ran and what it returned; never claim it ran on an
unreachable device.

A judgment-shaped job needing the Mac is Ling continuing her own task in
the receiving app's chat ([the day's session](session.md#linggens-daily-session)
when eligible). If the Mac is unreachable, Ling says so and stops: no
queued hand-off and no waking the Mac.

### Tool names and packs

Cross-device app tools use `<app>_<verb>`, with underscores. An explicit
pairing of equivalent phone and Mac verbs exposes one tool with `where`
when the Mac is reachable; distinct actions remain distinct. Never infer
an equivalent from its name and never fall back to the local copy after
a remote call fails.

The phone's `ToolRegistry` serves both local turns and inbound typed calls;
handlers live behind app services, not screens. Each turn gets common and
agent tools plus selected app packs. Deterministic signals such as the last
app screen guide selection, and `open_toolbox` discovers and loads another
pack on demand. Catalogues (`mac/tools`, `phone/tools`) describe callable
actions without sending the handlers.

## Delegation (fork)

`Task` gives a helper a separate context and token budget under the parent
turn's place and restrictions. Independent helpers can run in parallel.
Their results return to the parent, not the whole working thread. Depth is
bounded and cancellation cascades. `SendMessage` addresses a running child
or its parent, not another device. A background task's end can open a turn;
a delegated job is not finished until its own background work has ended.
See [background tasks](background-tasks-spec.md). A helper runs on the
model its `Task` call names (`model`); else on the model its agent file
declares; else on the parent's. A named model never gives way to another:
one this asker may not run is refused before the helper starts, with the
list it may name — the same check `agent_run`'s `model` passes
(`model_choice::named`). An external `agent_run`
is instead a kept session that asks its caller through [MCP](mcp-spec.md#agents-agent_run-agent_status-agent_permit-agent_end).

## Mission system (scheduler)

A mission starts scheduled work under its own instructions, grants and
thread. An unattended run records what could not run instead of widening
access or waiting for an absent person. See [missions](mission-spec.md)
for scheduling and run history. Yinyue may tell the person what went wrong;
reporting a mission is not running it.

## Yinyue's behavior

### Surfaces

One companion appears in desktop pet or in-page stage, menubar, chat and
phone. Her words and expression cues come from the same turn; one presenting
surface carries them, not several voices at once. A stage attached to a
chat can address her at that table. See
[the day's session](session.md#linggens-daily-session) for where her turns run.

### Heard or read — her voice only where she can't be seen

On the Mac, if the person can see the line where it lands, show text;
otherwise the active stage may speak it. Asked aloud, answer aloud even at
the page. Mute is absolute and local to the device; it leaves the words
visible. On the phone her chat has cloud voice when enabled and available,
not a local fallback. An app's own live-voice lesson uses a separate,
short-lived session credential; it does not own the provider credential.

### Herald — what she tells of Ling's work, decided in one place

A reply is ready, a run waits for the person, or a run failed: one herald
rule decides whether to tell it. Tell only while the person is away; not
for her own turns, another person's work or an external delegate. A notice
is a stage cue, not a second chat reply. Mark the item when it was told aloud;
combine waits from the same turn and suppress stale waits and failure storms.
She is the courier, never the
approver: the person answers the original card, or speaks an exact available
option for her to relay. Her own failures do not wake her again.

An unattended mission fault is separate: keep the recorded facts for when
the person is back, outside quiet hours. She may put them in her own words
or stay silent; a clean or cancelled run is not news. A completed run whose only failures are known refusals and which did not hit its limit does not wake her; unkept failures remain unknown.

### App moments — an app tells her, she speaks when it has gone quiet

An app reports a fact, not the sentence she should say. Ordinary moments wait
for a quiet pause; big moments settle sooner. A moment visibly happening now
can be timely; an explicitly asked moment needs an answer, not a cooldown.
Discard stale moments: after 15 minutes, or after the `keep` its app gave (at
most 12 hours) for a fact still true later, so it waits for the person to come
back. A moment kept past the default 15 minutes survives an engine restart:
it waits on disk for the account it came under, and only that account hears
it. A `news` moment is something the person has not seen (a crop ripened
while they were away): she is asked to tell it, where a moment they watched
only asks her to be there. She words the line herself or stays silent; engine kickoffs are hidden and event turns use the final `<say>` or `SILENT` contract.
A moment belongs at the app's table when it names one, subject to presence
and privacy. A conversation moment can give the lead one short, tool-free
reply, never a loop. The moment cannot forward to another agent.

### Notices

Skill-declared **notices** to a closed phone are separate from live heralds
and app moments. A mission or app supplies facts, Yinyue writes one line,
and the Mac sends it sealed for that phone. See [phone push](phone-push-spec.md)
for timing, eligibility and deduplication.

### Notes — her own, in front of her next time

Open notes belong to the agent who wrote them and ride beside that agent's
turn where note tools are offered. `note_write` creates or revises;
`note_done` closes. Keep at most eight short open notes. Only Yinyue can
set a look-again time; it wakes her once, waits through quiet or busy time,
and gives her only room, activity and note tools. Notes are not a second
shared memory store.

### Speaking unprompted

Silence is the default. Glances, unasked app moments and woken notes obey
quiet hours (default 23:00–07:00 local) and a rolling hourly ceiling (default
six). The app in use may get its moment during quiet hours, not over the
ceiling. Mission faults wait for presence and quiet hours but do not spend
that ceiling. Replies, asked moments and live work notices have their own
gates. An unprompted glance speaks or makes an offer; it does not act.
See [perception](perception-spec.md) for conditions worth raising.

## The phone

Home is one Chat with Ling and, once met, Yinyue. The Dart loop keeps a
local thread with both speakers, rebuilt for the answering member. Mac
sessions can be viewed remotely, but each thread lives where it started.
Across devices, continuity comes from shared facts and memory, not a merged
transcript. The phone checks the Mac's current day when handing off and
names the receiving app place; that does not move the phone's own thread.

## Implementation status

- **Built (source read):** engine tool registry, `AppTool` and its index,
  the app action judge and Mac catalogue; companion moments, heralds,
  speech gating, notes and push in the engine. Phone `screens/chat` and
  `services/tools` show the two speakers, registry/packs and daily hand-off;
  `services/yinyue/cloud_voice.dart` supplies conditional phone speech.
- **Not built:** the ordinary app-place core-plus-reach tool set above;
  every-place memory is tracked in
  [Session](session.md#implementation-status).
- **Not checked:** full per-app action coverage or single-writer adoption,
  deployed phone behavior and cross-device delivery end to end.
