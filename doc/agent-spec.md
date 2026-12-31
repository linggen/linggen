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
- A turn carries only the tools it needs. A short directory lets Ling reach the rest.
- The same action runs through one writer on its owning device, whether a button or a tool calls it.
- Yinyue chooses her own words from facts. She need not speak, and she never approves for the person.
- The phone runs the same design in its own code: one Chat and a registry of tool packs, not a synced Mac thread.
- Every scene where either speaks first, on either device, is in one list: [Speaking first](#speaking-first).

## Two agents

Ling runs tasks, operates apps and owns results and safety. Skills give her
specialized behavior without making a new identity. Yinyue is a peer, not a
manager or another worker. Both have one tool set and one gate:

- **Asked by the person**, at the owner's own table, Yinyue holds Ling's set,
  less the question cards, plan mode and `Task`, and less what an app withholds
  from her. What needs the person's yes still asks them, with the same card.
  Quick things she does; long work goes to Ling by `agent_chat`.
- **On a turn of her own** (a herald, an app moment, a glance) she holds a
  narrow set that reads, remembers and speaks. She never starts work.

One place decides which turn it is (`turn_place/toolset.rs` `companion_turn`).
The phone does the same in `TurnSpec`; a turn asked of her there holds the
whole registry less `continue_on_mac`. No phone app withholds a tool from her
yet. Both agents share the [world and memory](session.md#beside-the-turn).

An agent's file saved or removed in Settings → Agents reaches every open chat
at its next turn. The chat keeps its history and place; a chat whose file is
gone goes on with what it had.

### Who answers

An explicit address goes to that member. Otherwise Ling answers when seated,
else the table's first member. A line typed in the session of a mission, or of
a delegated run that is over, is Ling's too
([a run's session](session.md#a-runs-session-once-a-person-types-there)). No
classifier chooses. A visible, removable `@Yinyue` stays while the conversation
is with her. A companion moment can wake her without waking Ling. See
[Addressing an agent](session.md#addressing-an-agent) and
[The thread](session.md#the-thread).

### `agent_chat` — inter-agent messaging

Hands words to the other agent, who answers in a separate turn and cannot
forward again. Ling passes companion talk to Yinyue; Yinyue passes work to Ling.
It is a local conversation, never the way to call a tool or to reach another
device.

### Persona

One soul per agent, on both devices. Ling is calm, capable and honest; plain
chat needs no imposed style. Yinyue is 银月, the proud fox 妖王: dry, teasing and
brief, direct when something hurts. A place says what is true here and what each
can do; it does not change who they are. See [persona design](persona-design.md).

### Asked, they say they are AI

Asked whether they are a person, real or an AI, both say at once that they are
AI, each in her own voice, in a game or a lesson too, and go on as themselves.
It is the first part of `agents/shared/care.md`, held by the lock below. Where
they talk, one quiet line stands over the thread, "Ling and Yinyue are AI, not
people.", with a link to linggen.dev/safety; it names Yinyue only once she is
met. Her soul gives Yinyue no age.

### When someone may not be safe

One text, `agents/shared/care.md`, says what both do when a person speaks of
hurting themselves or someone else, of not wanting to live, of danger from
someone, or of starving or making themselves sick over food. She takes it
seriously before anything else, asks whether they are safe, helps them reach a
person, and goes on talking. Ordinary sadness is not this; there she is just
good company.

- **One place.** `with_care` (`engine/prompt/mod.rs`) puts it last in the
  prompt, on every road a soul takes: home, an app, another person's session, a
  live voice, a lesson, a light turn, a push line, a mission. `care_tests.rs`
  walks the roads and refuses a second copy. The phone copies the file
  (`tool/sync_persona.sh`) and holds it with `test/care_rule_test.dart`.
- **Before the save.** The reminder beside each message has memory come first;
  `agents/shared/care-turn.md` stands before it (`turn_reminder`), so such words are
  answered at once, with no tool and no note, and a tired or sad day is not taken
  for them.
- **Numbers.** One table, `agents/shared/crisis_numbers.json`, each number read
  on an official page first. The prompt gets only the row for where the device
  is, so she cannot mix countries. To change one, read its page again and change
  linggen.dev/safety too (its test compares them).
- **The check.** Where a reply becomes text (`engine/streaming.rs`; the phone's
  `LlmClient`), a crisis number that is not in the row for here becomes plain
  words before it is shown, kept or read aloud. It looks only where the talk or
  the sentence is about someone's safety, and a number the person wrote stays.
  Both devices run `crisis_numbers_cases.json`. A live voice is heard before any
  check; only its written line is checked.
- **Nobody else.** She contacts no one on her own; asked to message someone, she
  may, through the usual tools and the usual yes. What memory keeps:
  [memory-spec](memory-spec.md#rules), rule 8.
- **Scored by** `tests/care/`, run by hand on the model Linggen Cloud starts
  people with, when the text or that model changes.
- **Not built: a quiet day after.** The text asks her to speak softly for the
  rest of the day. A line written from facts alone (a push, a lock-screen line)
  cannot see the talk.

### Appearing only once met

Yinyue appears once met in Lingjing (`met_when`). The latch is permanent, not
part of a save that can be reset, and history can establish it. An app may set
its own in-world rule. Before she is met, chat and permission prompts work
without her.

**She belongs to an account** (Hanli, 2026-12-21; `product-spec.md` design
principle 9). A machine with no linggen.dev account signed in shows no Yinyue:
no turn, line, push or pet, whatever was met there. Ling answers as before, on
the person's own model keys. Signing in brings her back as she was. An account
whose key the site refuses is still signed in. `[pet] enabled` is the person's
own switch, apart from this. One place decides both rules, `MetGate::standing`
(`engine/agent/met.rs`); every surface reads it. The Mac's latch is the
machine's, not yet the account's. The phone keeps the rule in
`services/yinyue/met.dart`, where the latch is the account's.

## Tools

### Two-tier model

Built-ins are what needs shared state or a common safety gate. Skills declare
domain tools without adding engine code. MCP adds external tools and serves the
memory store. See the [skill spec](skill-spec.md) and [MCP spec](mcp-spec.md).

### Built-in tools

| Tools | Purpose |
| --- | --- |
| `Read`, `Glob`, `Grep` | Read files, find paths, search text |
| `Write`, `Edit`, `Bash` | Change files and run shell commands |
| `Task`, `SendMessage`, `TaskList`, `TaskOutput`, `TaskStop` | Delegate, contact a running child or parent, inspect and stop background work |
| `find_tools`, `use_tool` | Look in [the catalogue](#the-tool-catalogue) and run an entry |
| `Skill`, `RunApp`, `AppTool` | Take up instructions, launch an app, reach a declared action |
| `WebSearch`, `WebFetch`, `ImageSearch`, `VideoSearch`, `GenerateImage` | Find sources, show real media, draw a new picture ([subscribers only](models.md#default-linggen-cloud)) |
| `browser_open`, `browser_read`, `browser_act` | Work in the controlled browser; the same catalogue as MCP |
| `AskUser`, `EnterPlanMode`, `ExitPlanMode`, `UpdatePlan` | Ask a structured question; manage a plan or progress |
| `past_talk` | Read an earlier day of the daily chat, by date or by the nearest lines to some words |
| `sense`, `recent_activity`, `note_write`, `note_done` | Read the room and the activity log; keep the agent's own notes |
| `agent_chat`, `Express`, `Voice`, `answer_prompt` | Forward once, move the avatar, set mute, relay a person's answer |
| `text_side`, `tell_voice`, `hang_up` | The two sides of [a live talk](session.md#two-sides-and-the-shared-view), and its end |

### The tool catalogue

One catalogue lists built-in tools, app actions, skills and MCP tools. An entry
has a name, a folder, one line, its full use, its class and where it may be
used. Every list, search and call reads it. Every tool is Ling's, but her
context does not carry every manual:

| Level | What the turn carries |
| --- | --- |
| In hand | The tools most turns need, ready to call |
| Directory | Folders, each with its tools' names while they fit, then a count and a few examples |
| Full use | Description and arguments, or a skill's instructions, read when needed |

Ling's typed turns on native-tool models carry it, and so do Yinyue's when the
person asked her. At an ordinary app the app's tools stand beside it, with
[fewer in hand](session.md#the-apps-tools-and-hers). A turn held to chat has no
directory. Missions, delegates, one-offs, Yinyue's own turns and people with
limits keep narrow sets.

- **`find_tools`**: with nothing, the directory; with a folder, its tools; with
  words, a search by meaning in any language; with a name, that entry's full
  use. The search uses memory's own model; until it has learned the entries the
  words decide. There is always a nearest entry, so the answer says it may not
  fit.
- **`use_tool`**: runs one by name. The gate judges the named tool, never the
  wrapper. A call with missing arguments is answered with its arguments. A
  listed name called directly is the same call.
- **Where an action may be used.** By default Ling may use an app's action from
  any place. An app marks the ones that make sense only inside it (a game's
  moves, a lesson's record); `page_only` ones stay the page's. An agent
  outside Linggen reaches only what an app offers `anywhere`.
- Keep it thin: a directory and two tools, no ranking or recommendation.
- Who has what in hand is one function, `AgentEngine::in_hand`
  (`turn_place/toolset.rs`).

**The voice's hand.** In a live talk the voice holds `VOICE_HAND`
(`turn_place/toolset.rs`) and no directory. Given long descriptions a voice
model often did not look things up, and with nothing in hand it missed plain
needs. It holds:

- `text_side`, its one road to her text side
  ([session](session.md#two-sides-and-the-shared-view)), answered at the talk's
  door;
- `hang_up`, which ends the talk;
- one `memory_search`, local, read-only and quick, so a thing the person
  mentions is recognised inside her reply;
- the tools the place declares `live.instant`, and those of every other app that
  offers them to her from where she stands
  ([skill-spec](skill-spec.md#a-live-talk-liveinstant)). A call by such a name
  runs as `AppTool` would run it, under the same gate.

Everything else is her text side's work, which holds her whole set at the place
and `tell_voice`, its word to her. A lock test holds that nothing in the voice's
hand needs a yes. Her prompt says what Linggen is, what she can do across the
apps, and that her text side can look in the guide ([the help
pages](#the-help-she-answers-from)); on the phone it also says whether the Mac
is in reach.

**The phone keeps its toolboxes** (Decided 2026-12-23). There are six: the
place, what plays and the person's words open one before she asks, and
`open_toolbox` names every one. A search would add a step on a small model and
find nothing those names do not. It pays the day the phone holds tools of an app
with no toolbox.

### The help she answers from

What Linggen can do, how to set it up, where a thing is and what it costs are
written once: the help pages of linggen.dev (linggensite `src/content/help/`).
The site's build writes each as a short plain text too, `/docs/help/<id>.md` and
`/docs/help/zh/<id>.md`, with one index, `/docs/help/index.md`.

- Asked about Linggen she reads the index, then the one page the question is
  about, in the person's language. On the Mac that is `WebFetch`
  (`agents/places/mac-chat-typed.md`, `desktop-pet.md`); the phone's `linggen_guide`
  takes a page name.
- A live voice reads nothing itself: it asks its text side, which reads and tells
  it, so a talk never waits on a page.
- What she can open or do herself, she does instead of describing it.
- Pages say which version a thing came with. She knows her own: the Mac's is in
  the environment block, the phone's comes with the tool's answer.
- A companion not met yet is nowhere in her prompt ([above](#appearing-only-once-met)).
  A message that names one gets a note beside the turn: read who that is first.
- Not reachable: she says so, and guesses no button, price or feature.
- The addresses are in released apps and never move. A test here
  (`server/welcome.rs`) and one on the site hold the list. `/guide.md` stays
  whole for the versions that read only that.

### Effective tools and permissions

Offering a tool and permitting a call are separate decisions. The effective set
comes from the [occasion](session.md#the-session-spec), the speaker and the
place, less restrictions and withheld tools. A wildcard does not grant authority
or include listed-only tools such as `Express` and the note tools. A capability
the machine cannot run is left out. Dispatch checks the call, not just what was
offered. See [permissions](permission-spec.md).

`AskUser` pauses the run for the person's answer; cancellation releases it. Only
pure workspace reads may reuse a cached result.

### Call deadlines

Built-in calls have a backstop, 300 s for most and 60 s for file searches. On
expiry the turn gets a timeout error and can continue. Tools that wait on a
person, a child or a shell have their own rules; an app's command can set its
own limit. A foreground shell that outlasts its wait
[moves to the background](background-tasks-spec.md#moved-at-the-foreground-limit).

### File and shell safety

Check the actual target path, not just the working folder. Grants,
protected-read rules and the caller's standing apply to absolute paths too. Read
before changing an existing file; read it again if it changed. Shell checks
classify the command and its paths, with a deny floor and one-time asks for
outward actions. They are **not** a filesystem sandbox. See
[permissions](permission-spec.md).

## App actions

### One writer per mutation (Mac)

Declare one typed tool per verb. A button and an agent call the same app writer;
the page can show a proposal but does not apply a different version of the
change. On the phone both call the same app service. See
[Custom tools](skill-spec.md#custom-tools).

### Tiers and confirms

`read` looks, `edit` changes, `destructive` needs a human yes; the Mac also has
`admin`. Classify the actual effect, a remote one included. An agent's
destructive call needs a one-time confirm on the executing side; an OS
confirmation counts, so do not ask twice. A person's tap is not an agent's
decision: the app owns the confirmation of its button, and the route still
checks access. Yinyue, asked by the person, calls an app as Ling does; on a turn
of her own she only reads, and an offer she carries runs only on the person's
tap. See [App actions](permission-spec.md#app-actions).

### A button of an open page

What only the page can do (begin a lesson with its microphone and sound) is
declared as `press:`; the page does it, and its word is what Ling is told
([skill-spec](skill-spec.md#a-button-of-the-page-press)).

### AppTool

`AppTool` lists an app's declared actions or runs one as a typed call; the gate
judges the named action. A turn with the catalogue reaches the same actions as
entries of it. A turn without one gets **Apps you can reach**: a line per app,
what it is and which verbs it offers. Only apps the person may use are listed,
and an app's instructions load only when taken up. A turn held to an app's own
set is not offered the reach tool there. An app withholds its own moves from a
member with `place.<agent>.withhold`, however reached. See
[Reach](skill-spec.md#reach-offered-anywhere) and the
[MCP app tool](mcp-spec.md#the-app-tool).

### The symmetry rule

The side that owns the data or OS capability runs the action. The other side
calls that tool with typed arguments, not a message to another agent. Ordinary
shared data changes on its local copy and travels by the app's sync lane. Show
where the action ran and what it returned; never claim it ran on a device that
cannot be reached.

A judgment-shaped job that needs the Mac is Ling continuing her own task in the
receiving app's chat ([the day's session](session.md#linggens-daily-session)
when eligible). If the Mac is unreachable, she says so and stops: no queued
hand-off and no waking the Mac.

### Tool names and packs

Cross-device app tools are named `<app>_<verb>`. An explicit pairing of
equivalent phone and Mac verbs shows one tool with `where` when the Mac is
reachable. Never infer an equivalent from its name, and never fall back to the
local copy after a remote call fails.

The phone's `ToolRegistry` serves its own turns and typed calls from the Mac.
Its handlers live behind app services, not screens. Each side tells the other
what it can run (`mac/tools`, `phone/tools`).

## Delegation (fork)

`Task` gives a helper its own context and token budget under the parent turn's
place and restrictions. Independent helpers can run in parallel; each returns
its result, not its whole thread. Depth is bounded, and cancellation reaches
every child. A delegated job is not finished until its own background work has
ended ([background tasks](background-tasks-spec.md)). `SendMessage` addresses a
running child or its parent, not another device.

A helper runs on the model its `Task` call names, else its agent file's, else
the parent's. A model the asker may not run is refused before the helper starts,
with the list it may name. An external `agent_run` is instead a kept session
that asks its caller through
[MCP](mcp-spec.md#agents-agent_run-agent_status-agent_permit-agent_end).

## Mission system (scheduler)

A mission starts scheduled work under its own instructions, grants and thread.
An unattended run records what could not run instead of widening access or
waiting for an absent person. See [missions](mission-spec.md).

## Yinyue's behavior

### Surfaces

One companion appears in the desktop pet or in-page stage, menubar, chat and
phone. Her words and expression cues come from the same turn, and one surface
carries them. A stage attached to a chat can address her at that table. See
[the day's session](session.md#linggens-daily-session) for where her turns run.

### Heard or read — her voice only where she can't be seen

On the Mac, a line the person can see where it lands is text; otherwise the
active stage may speak it. Asked aloud, answer aloud even at the page. Mute is
absolute and local to the device; the words stay visible. On the phone her chat
has the cloud voice when enabled and available, with no local fallback. An app's
own live lesson uses a separate, short-lived credential.

### Herald — what she tells of Ling's work, decided in one place

One rule decides whether to tell that a reply is ready, a run waits for the
person, or a run failed. She tells only while the person is away, and never of
her own turns, another person's work or an external delegate. A notice is a cue
for her stage, not a second chat reply. Waits from one turn are told together,
stale waits and repeated failures are not told. She is the courier, never the
approver: the person answers the original card, or says one of its options for
her to relay. Her own failures do not wake her again.

An unattended mission's fault is separate: it is kept until the person is back,
outside quiet hours, and she may tell it or stay silent. A clean or cancelled
run is not news, nor is a completed run whose only failures are known refusals.

### App moments — an app tells her, she speaks when it has gone quiet

An app reports a fact, not the sentence she should say. She words the line
herself or stays silent: the kickoff is hidden, and her turn ends in `<say>` or
`SILENT` (§ Speaking unprompted).

- **When.** An ordinary moment waits for a quiet pause (90 s) and a 10-minute
  cooldown; a big one settles in seconds, with a shorter cooldown. An asked
  moment needs an answer, not a cooldown.
- **How long it lasts.** 15 minutes, or the `keep` its app gave (at most 12
  hours) for a fact still true later. A kept one survives a restart, on disk for
  the account it came under; only that account hears it.
- **`news`** is something the person has not seen (a crop ripened while they
  were away): she is asked to tell it. A moment they watched only asks her to be
  there.
- **Said once.** A moment may name what it is about, `about: ["<key>", …]`, the
  app's own keys. A key counts as **said** when her line was published, and is
  kept per account (256 an app, 180 days). A moment with a key already said is
  not queued; the post answers `{ queued, said: [keys] }`, so the app marks those
  and offers the rest again until said. A newer moment of the same key replaces
  the waiting one. An asked moment names nothing.
- **Offers.** A moment may name one of its app's `offers:` keys. Her line then
  carries those places as buttons, and a tap opens the page at its view and
  nothing more. Only the app's own places, never a tool, and never on an asked
  moment. A moment that names no key offers its app's page.
- **Where.** At the app's table when it names one, subject to presence and
  privacy. A conversation moment can give the lead one short, tool-free reply,
  never a loop.

See [perception](perception-spec.md) §5 "On an app moment".

### Notices

Skill-declared **notices** go to a closed phone. A mission or app supplies
facts, Yinyue writes one line, and the Mac sends it sealed for that phone. See
[phone push](phone-push-spec.md).

### Notes — her own, in front of her next time

An agent's open notes ride beside its turns where note tools are offered.
`note_write` creates or revises; `note_done` closes; at most eight are open.
Only Yinyue can set a look-again time. It wakes her once, waits through quiet or
busy time, and gives her only room, activity and note tools. Notes are not a
second memory store.

### Speaking unprompted

Silence is the default. Glances, unasked app moments and woken notes obey quiet
hours (default 23:00–07:00 local) and a rolling hourly ceiling (default six).
The app in use may get its moment during quiet hours, not over the ceiling.
Mission faults wait for presence and quiet hours but do not spend that ceiling.
Replies, asked moments and live work notices have their own gates. A glance
speaks or makes an offer; it does not act.

Only the line in her one `<say>…</say>` is said. When such a turn ends in bare
text, which may be her line or her thinking, she is asked once more, in the same
turn, to put the line in the tags or answer `SILENT`; that reply is the last, and
a tool it calls does not run. Anything else, an empty reply included, is silence.

A turn of hers nobody asked for that fails leaves nothing in the thread, only in
the log and the run's record. Only a missing sign-in, which the person can mend,
is handed to her next unprompted turn on her own thread. An answer a person asked for still shows its
failure. See [perception](perception-spec.md) for conditions worth raising.

## Speaking first

Hanli, 2026-12-21: 「让ling说一些话, 比如断开mac, signout, 试用额度快用光, 订阅成功, 订阅取消. 所有时间, ling都说一些话」 ·
「安装就当第一次新用户,介绍linggen. 更新就说一下例如"恭喜更新到最新版本, 这一版我们新增了xxxx"… 不用说修复bug这种事情」.
When something changes for the person, the companion who noticed says so, in
her words, in the chat, not in a banner. This is the one list of every scene
where either agent speaks unasked, phone and Mac; each lane's own doc keeps only
its mechanism.

### Who speaks

- **Ling** speaks for **the app and the account**: install, update, sign-in and
  out, the Mac link, trial, plan, refusals. She needs no meeting. Her line
  answers something that just happened, so she always speaks. Until Yinyue is
  met, Ling also keeps the person's life in mind and asks after it (Hanli,
  2026-12-23): a new person is never without someone who remembers.
- **Yinyue**, once met, speaks for **the person's life**: health, money, 灵境
  and 灵田, lessons, music, the Mac's condition, Ling's work while they are away.
  She may stay silent; her budgets and quiet hours hold.
- Both write from facts: a hidden kickoff carries facts, never a sentence to say.
  Fixed text only where no model can answer (her phrasebook for a lock-screen or
  status line, or a plain status row), never posing as a reply.

### Ling's scenes

*Model*: she writes from facts. *Phrasebook*: her lines written ahead, refreshed
daily, with a fixed fallback.

| # | Scene — when | Phone | Mac | Words | At most |
|---|---|---|---|---|---|
| L1 | **Installed** — first launch of a new person: who she is and one question about the person; the three questions about the app are there to tap | built: by itself, once the cloud is allowed; the name is asked the next day (the phone's `doc/ling.md`) | built: [A first open on the Mac](session.md#a-first-open-on-the-mac) | model | phone once per install, and once per new account on a phone already used; Mac once per account |
| L2 | **Updated** — first launch of a new version: what it adds; features only, never fixes | built | built: [Ling speaks first on the Mac](session.md#ling-speaks-first-on-the-mac) | model; facts from a what's-new list shipped with the build (a test fails when the version has none) | once per version |
| L3 | **Signed in** — a sign-in the person did, never a launch: what this device has now; a new person hears L1 instead | built | built: from the page or the app | model | each sign-in |
| L4 | **Signed out** — what stays on this device, what needs signing in again | built | built: in the signed-out Mac's own chat | model | each sign-out |
| L5 | **Mac connected** — the Mac's name, what this phone can do at its level, how to get more | built | — (see L7) | model | after a pairing, or after ≥ 10 min apart |
| L6 | **Mac disconnected** — what stops, what still works on the phone alone | built | — | model | link down ≥ 2 min with the app in front, or unpaired |
| L7 | **A phone joined this Mac** — which phone, whose account, its level, how to change it | — | built: an account the phone only claims is said to be unconfirmed | model | each new pairing |
| L8 | **Trial nearly used** — 20 % left: what is left, what happens at zero, the plans | built | built | model | once per crossing |
| L9 | **Allowance spent** — the day's or the month's: when it returns, the plans | Decided 2026-12-21, not built (a phrasebook line in voice, a banner elsewhere) | built: a plan's allowance | model | once per spend |
| L10 | **Subscribed** — thanks, what it bought | built | built: [A confirmed purchase on the Mac](session.md#a-confirmed-purchase-on-the-mac) | model | once per purchase |
| L11 | **Subscription ended** — run out or refunded: what stays free | built | built: from a subscription this Mac knew | model | once per change |
| L12 | **Renewed or plan changed** — only when the plan or allowance changed | Decided 2026-12-21, not built | Decided 2026-12-21, not built: the site's entitlement names neither the plan nor the size of its allowance | model | once per change |
| L13 | **Refused** — asked for something above this phone's level, or not theirs | built (only what the person asked) | built | phrasebook | once per kind per run |
| L14 | **Versions out of step** — the phone or the Mac needs an update | built | built | phrasebook | once per run per side |
| L15 | **Starter tip** — a later day, one thing near what they tapped or said; nothing near, no tip | built, by its own runner; Decided 2026-12-21, not built: a case of the one entry | built (on a tap) | model | one a day; can be turned off |
| L16 | **A task finished** while the person was away | built (Ling's lock-screen line) | built, told by Yinyue's [herald](#yinyues-behavior) | phrasebook / model | once per task |
| L17 | **A lesson or scene begins** — one the person started; she opens it | built (灵语, 灵境) | built | model | per start |
| L18 | **An errand ended** — a photo sync or backup they asked her for ran on after her answer, and is done or failed | built; in an open live talk her voice tells it | — (a [background task](background-tasks-spec.md)'s end is a turn there) | model; a plain status row as the floor | once per errand |

### Yinyue's scenes

All built.

| # | Scene | Where | Lane |
|---|---|---|---|
| Y1 | Her first words, when found in 灵境 | phone chat | her debut |
| Y2 | The morning line (every app's overnight notes); a line after 3 or 7 days away | phone lock screen → thread | the morning line |
| Y3 | Health: morning line, debrief, nutrition, Sunday letter, a warning, "could not look", a screen that moved | phone chat + lock screen | rules first, then a wake |
| Y4 | Money: statement, results, a market moment, a budget crossed, a 5 % move, the weekly brief | phone chat + lock screen; Mac push | CFO lines and notices |
| Y5 | 灵田 ripe; 灵境 fights, results, news | phone chat; Mac bubble | [app moments](#yinyues-behavior) |
| Y6 | A lesson reminder | phone lock screen | 灵语 reminder |
| Y7 | Something happened under the person: photo backup, music synced or failed, the Mac ran a phone tool, cloud save, storage low | phone peek line + offer buttons | resident notices |
| Y8 | A glance — one small unprompted line | Mac bubble | resident glance |
| Y9 | The Mac's condition (disk), a look-again note, missions failed, chats left after a restart, pulse replies | Mac bubble or thread | resident, notes, mission faults |
| Y10 | Ling's work while the person is away: a reply ready, a run waiting, a run failed | Mac stage | herald |
| Y11 | A line to a closed phone, from the Mac | phone push | [notices](phone-push-spec.md) |

The phone's lanes are in linggen-mobile `doc/yinyue.md`; the Mac's in
[Yinyue's behavior](#yinyues-behavior).

### One rule set, two speakers

Ling's column is her event lines (L1–L12, L15, L18). L13, L14, L16 and L17 keep
their own lanes.

| Rule | Ling | Yinyue |
|---|---|---|
| Speaks | always: the whole reply is her line | may stay `SILENT`; only the final paragraph is said |
| Needs | a model the person can use | to be met, and a model |
| Budget | outside Yinyue's; once per its key (install, version, purchase, crossing) per account | phone: wakes 6 a day, notices 1 per 10 min, lock-screen lines 2 a day; Mac: the hourly ceiling and cooldowns above; push 2 a day. Warnings are exempt |
| Quiet hours | none: she speaks only in the app, in front | Mac 23:00–07:00; lock screen and push by their own lanes |
| Not while busy | never into a running turn, an open lesson, a voice talk or music being chosen: it waits | never into a running turn; Mac moments wait for a quiet pause; phone notices wait after a touch, while music plays or deep in a screen |
| Expiry | waits at most 30 min, then dropped: said late is worse than not said; an errand's end (L18) up to 18 h | phone wakes 18 h; Mac moments 15 min, or up to 12 h by the app's `keep` |
| Where | the chat, on the device where it happened; no push | chat, lock screen, Mac bubble or stage, push |
| No model, consent or allowance | no allowance: dropped; no yes to the cloud: waits its time for one, or for another model; L4, L8, L9, L11 and L18 keep a plain status row as the floor | rules lines and her phrasebook still reach the person |
| Pairs | the newest of a pair wins (connected, then disconnected before she spoke: only disconnected) | once per key a day |
| Language | the person's app language | the same |
| Account | queued and keyed per account: account A's scene never speaks under B | the same |

### One entry per device

- **Phone:** `services/ling_events.dart` is one closed list of Ling's events and
  the one entry that turns an event into her hidden turn. Producers report the
  event and its facts. Welcome (L1) and purchase (L10) speak through it, their
  own rules deciding when. The tip (L15) has its own runner over the same turn.
- **Mac:** `server/ling_events` is the same for the engine
  ([Ling speaks first on the Mac](session.md#ling-speaks-first-on-the-mac));
  `server/welcome.rs` decides when L1 and L15 are due.
- **Locks:** a test on each device fails on a second caller of Ling's event
  turn. The Mac's test holds a copy of the phone's scene names, since the two
  repositories share no build.

## The phone

Home is one Chat with Ling and, once met, Yinyue. The Dart loop keeps a local
thread with both speakers, rebuilt for the member who answers. Mac sessions can
be viewed remotely, but each thread lives where it started: across devices,
continuity comes from shared facts and memory, not a merged transcript.

The phone's thread is a day's too, from 04:00 on its own clock. It takes up a new
day when the app is opened again, or when something lands while nobody is
looking; an open chat, a turn or a live talk past 04:00 stays in its day. A day
that is over is kept per account and shown by scrolling up; the menu on its line
deletes it, with the pictures only it named. Every turn of the new day, and a
live voice, is told the last line said in the day before, cut at 240 characters.
The rest she reads with `past_talk`, on the days this phone keeps; a live voice
asks her text side for it.
