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
- Every scene where either speaks first, on either device, is in one list: [Speaking first](#speaking-first).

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
`TurnSpec.holds`): a turn the person asked of her holds the whole registry
less `continue_on_mac`; her hidden and forwarded turns hold the companion set;
a destructive call asks for the same yes. No phone pack is withheld by a
place yet.
Both share the [world and memory](session.md#beside-the-turn).

An agent's file saved or removed in Settings → Agents reaches every open chat
at its next turn (`AgentEngine::read_spec`): the chat keeps its history and
its place, a turn already running ends on the old file, and a chat whose
file is gone goes on with what it had.

### Who answers

An explicit address goes to that member. Otherwise Ling answers when seated,
else the table's first member. A line typed in the session a mission or a
finished delegated run left is Ling's too, with her full tools
([a run's session](session.md#a-runs-session-once-a-person-types-there)).
No classifier chooses between them. Keep a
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

### Asked, they say they are AI

Asked whether they are a person, real or an AI, both say at once that they are
AI, each in her own voice, in a game or a lesson too, and go on as themselves.
It is the first part of `agents/shared/care.md`, so it takes the same roads and
the same lock as the rule below; no soul says it, or says otherwise. Where they
talk (the Mac's chat, the phone's chat and its live talk) one quiet line stands
over the thread, "Ling and Yinyue are AI, not people.", with a link to
linggen.dev/safety; it names Yinyue only once she is met. Her soul gives
Yinyue no age.

### When someone may not be safe

What both do when a person speaks of hurting themselves or someone else, of not
wanting to live, of danger from someone, or of starving or making themselves
sick over food is one text, `agents/shared/care.md`: she
takes it seriously before anything else, asks whether they are safe, helps
them reach a person, and goes on talking. Ordinary sadness is not this; there
she is just good company.

- **One place.** `with_care` (`engine/prompt/mod.rs`) puts it after everything
  else that stands in the prompt, on every road a soul takes: home, an app, a member's
  seat, another person's session, a live voice and a spoken lesson, a light
  turn, a push line, a mission. `care_tests.rs` walks the roads and refuses a
  second copy. The phone copies the file (`tool/sync_persona.sh`) and adds it
  to every persona, the typed lesson and a game's people; its
  `test/care_rule_test.dart` holds that.
- **Numbers.** One table, `agents/shared/crisis_numbers.json`, each number
  read on an official page first. The prompt gets only the row for where the
  device is (time zone; a phone's region when it has none), so she cannot mix
  countries. To add or change one, read its page again and change
  linggen.dev/safety too (its test compares them).
- **The check.** Where a reply becomes text (`engine/streaming.rs`; the
  phone's `LlmClient`), a crisis number that is not in the row for here
  becomes plain words (another country's: "your local emergency number"), before it is shown, kept or read aloud. It looks only at a sentence
  that speaks of a crisis line, and at a talk (its last six lines) or a reply
  that has turned to whether they are safe; there a number the person wrote
  stays. Looser words of danger (`danger`) judge the table's own numbers only. Both devices run `crisis_numbers_cases.json`. A live voice is
  heard before any check; only its written line is checked.
- **Nobody else.** She contacts no one on her own; asked to message someone,
  she may, through the usual tools and the usual yes. What memory keeps:
  [memory-spec](memory-spec.md#rules), rule 8.
- **Scored by** `tests/care/` (cases, rubric, runner): run by hand on the
  model Linggen Cloud starts people with, when the text or that model changes.
- **Not built: a quiet day after.** The text asks her to speak softly for the
  rest of the day, and a turn that reads the thread can. A line written from
  facts alone (a push, a phone lock-screen line, a health or money line)
  cannot see the talk.

### Appearing only once met

Yinyue appears once met in Lingjing. The declaration (`met_when`) supplies
that trigger; the latch is permanent, not part of a save that can be reset.
Existing history can establish that she was met. An app may still set its own
in-world presence rule. Before she is met, ordinary chat and permission
prompts work without her.

**She belongs to an account** (Hanli, 2026-12-21; `product-spec.md` design
principle 9). A machine with no linggen.dev account signed in shows no
Yinyue: no turn of hers by any door, no line, no push line, no pet, on no
list — whatever is met there and whatever an app's own rule says. Ling
answers as before, on the person's own model keys. Signing in brings her
back as she was; the latch is not touched. An account whose key the site
refuses is still signed in. `[pet] enabled` stays the person's own switch,
apart from this. Both rules are decided in one place, `MetGate::standing`
(`engine/agent/met.rs`): every surface reads it, and `engine_of` refuses her
an engine by it. `mac/agents` and `page_state.agents_met` carry the answer
(`present`), within about 3 s of a sign-in or sign-out by any process.
The latch is the machine's, not yet the account's.
The phone keeps the same rule in its own one place, `YinyueMet.present`
(`services/yinyue/met.dart`), where the latch is the account's.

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
| `past_talk` | Read back what was said on an earlier day of the daily chat: a day by date, or the nearest lines to some words |
| `sense`, `recent_activity`, `note_write`, `note_done` | Read the room and activity log; keep agent-owned notes |
| `leave_it` | Keep that the person asked not to have a thing brought up ([what is left alone](#what-is-left-alone)) |
| `agent_chat`, `Express`, `Voice`, `answer_prompt` | Forward once, move the avatar, set mute, relay a person's answer |

### The tool catalogue

**Built:** Ling's typed Mac turns on native-tool models carry the directory,
`find_tools` and `use_tool`. Every tool is Ling's; her context does not carry
every manual. At an ordinary app she carries the same beside the app's own
tools, with [fewer in hand](session.md#the-apps-tools-and-hers). The voice's hand and
cards are built, and a live talk is opened with them
([session](session.md#a-live-talk)). A turn held to chat has no directory:
its level runs nothing listed there. **Not built, on purpose:** the phone's
(the reason is below).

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
- A voice's prompt says what Linggen is, what she can do across the apps, and
  that there is a guide her text side looks in (`linggen.dev/guide.md`: `WebFetch`
  on the Mac, `linggen_guide` on the phone); without them she said she did not
  know. On the phone it also says whether the Mac is paired and in reach.
- **Where an action may be used.** By default Ling may use an app's action
  from any place. An app marks the ones that make sense only inside it (a
  game's moves, a lesson's record); `page_only` ones stay the page's. Two stay
  closed to an agent outside Linggen unless the app offers an action.
- **The voice's hand.** In a live talk the voice (`Side::Voice`,
  `Driver::LiveVoice`) holds `VOICE_HAND` (`turn_place/toolset.rs`), and no
  directory, `find_tools` or `use_tool`:
  - `text_side`, her one tool to her text side: `read`, `ask`, `remember`,
    `drop`, `answer`, `posted` ([session](session.md#two-sides-and-the-shared-view)). It
    is answered at the talk's door and never enters the engine's loop. The
    text side works only on what she hands it (2026-12-21): nothing she hears
    starts it, and it tells her back only the result she asked for, a card,
    and, quietly, what it kept.
  - `memory_search` (`mcp__memory__memory_search`): local, read-only, under a
    second, so a thing the person mentions is recognised inside her reply. It
    is the one name in her hand that is not instant, and it never needs a yes.
  - the tools the place declares `live.instant`
    ([skill-spec](skill-spec.md#a-live-talk-liveinstant)): answered at once,
    with no words around them;
  - the `live.instant` tools of every other app that offers them to her from
    where she stands (`AgentEngine::instant_elsewhere`: what `AppTool` could
    run for her, less what is not instant). A call by such a name is turned
    into the `AppTool` call that runs it, so the app's folder, grants, lock and
    account data, and the gate, are `AppTool`'s. `AppTool` itself stays out of
    her hand: naming any other action through it is refused.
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
- **The phone keeps its toolboxes** (looked at again 2026-12-23). There are six;
  the place, what plays and the person's words open one before she asks, and
  `open_toolbox` names every one. A search adds a step on a small model and
  finds nothing those six names do not. It pays the day the phone holds tools
  of an app with no toolbox: a Mac app's `remote` tools outside the six.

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
only asks her to be there. She words the line herself or stays silent; engine kickoffs are hidden and event turns use the final `<say>` or `SILENT` contract
(`<speak>` is read as the same envelope).
A moment may name what it is about: `about: ["<key>", …]`, the app's own keys, one
per thing. A key is **said** when her line for that wake was published — not when
the moment was queued — and is kept so on disk per account (`moments/said.json`: 256
an app, 180 days). The post then answers `{ queued, said: [keys] }`. With any key
already said the moment is not queued: the app marks those and offers the rest. News
of one same key waits once — the newer takes its place — and one being told is left
alone. So an app whose news lasts offers it again, on a short `keep`, until it is
said. An asked moment names nothing.
A moment belongs at the app's table when it names one, subject to presence
and privacy. A conversation moment can give the lead one short, tool-free
reply, never a loop. The moment cannot forward to another agent.
A moment may name one of its own app's `offers:` keys (`offers: "<key>"`, a key,
never an offer): her wake is shown those places to open, and a line she labels
carries them as buttons on her bubble and her row; a tap opens the page at its
view and nothing more. Only the app's own places — never a tool, never another
app's declaration — and never on an asked moment, whose answer the turn keeps
itself. A moment that names no key offers its app's page, and a line she did
not label still has that button. See [perception](perception-spec.md) §5
"On an app moment".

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
A turn of hers nobody asked for that fails (no sign-in, no allowance, the
model down) leaves nothing in the thread: no error line, no sign-in card.
The log and the run's record keep it. An answer a person asked for still
shows its failure (`TurnStart::tells_its_failure`).
See [perception](perception-spec.md) for conditions worth raising.
Every scene where she or Ling speaks first, on both devices, is listed in
[Speaking first](#speaking-first).

### What is left alone

A person tells Ling 「以后别再提这件事」 on any device, and nothing they did not
ask for brings it up again: 「别再提」 is one list per account (`leave_alone`),
the phone's list and this Mac's joined whenever they meet
([frame](webrtc-spec.md#what-is-left-alone)). It holds what they said no to
(`never`, or a no for now), what was asked lately, and what the phone has
promised to ask on a day, which the Mac then leaves to the phone.

One question decides, `leave_alone::may_raise(who, words)`; the words a topic
is matched by are the phone's rules, held together by one case file
(`crates/linggen-engine/src/leave_alone/leave_alone_cases.json`).

- **Held:** a glance, an unasked app moment, a note's time, a mission's fault,
  an agent's unasked message, Ling's events, the starter tip (the next topic is
  offered), the line back at an app, a pushed line. Where the facts are known
  they are judged before a turn is spent; the finished line is judged always.
- **Passes:** an answer, an asked moment, a condition crossed and any warning,
  Ling's work ready or waiting, a task's end, a restart's notice, a tapped
  offer's outcome, the greeting.
- Her prompt is told the list on every road that speaks with that person, and
  the pushed line's writer too. An empty list changes no byte of a prompt.
- A person who named no account has no list; a mission or a delegate is told
  none. The log counts, and never names a topic.
- A new way to speak unasked fails `src/server/leave_alone_lock_tests.rs`
  until it asks, or is listed with why it passes; a prompt road is walked in
  `engine/prompt/left_alone_tests.rs`.
- **Kept here too** (2026-12-24): asked, Ling or Yinyue calls `leave_it`, the
  phone's tool of the same name. It is held on the owner's own turn alone
  (`AgentEngine::keeps_a_no`): never by a mission, a delegate, an app's own
  run, a guest or another person. It keeps nothing unless the person's own last
  line asks for it (`leave_alone::leave`): a sigh, a complaint, or what a page
  told the model does not.
- **Lifted by their own words:** each line of the owner's, typed, spoken or
  said to the avatar, is read as it comes in (`left_alone::heard`), before the
  turn that answers it. A line that plainly says a matter may be talked about
  again (「面试可以提了」, "you can talk about the interview again") opens it, a
  `never` too. No model decides it and no tool lifts. A question, a condition,
  a quote, someone else's word for it, or a line said at a practice place opens
  nothing; the turn is told so and she asks.
- What a line says is told by patterns both devices read
  (`leave_alone_words.json`), in one place on each: `leave_alone/said.rs` here,
  `leave_words.dart` on the phone.

## Speaking first

Hanli, 2026-12-21: 「让ling说一些话, 比如断开mac, signout, 试用额度快用光, 订阅成功, 订阅取消. 所有时间, ling都说一些话」 ·
「安装就当第一次新用户,介绍linggen. 更新就说一下例如"恭喜更新到最新版本, 这一版我们新增了xxxx"… 不用说修复bug这种事情」.
When something changes for the person, the companion who noticed says so, in
her words, in the chat — not a banner. This is the one list of every scene
where either agent speaks unasked, phone and Mac; each lane's own doc points
here and keeps only its mechanism.

### Who speaks

- **Ling** speaks for **the app and the account**: install, update, sign-in
  and out, the Mac link, trial, plan, refusals. She needs no meeting. Her line
  answers something that just happened, so she always speaks (never `SILENT`).
- **Yinyue**, once met, speaks for **the person's life**: health, money,
  灵境 and 灵田, lessons, music, the Mac's condition, Ling's work while they
  are away. She may stay silent; her budgets and quiet hours hold.
- Both write from facts: a hidden kickoff carries facts, never a sentence to
  say. Fixed text only where no model can answer — her phrasebook for a
  lock-screen or status line, or a plain status row — never posing as a reply.

### Ling's scenes

Each device cell says built, or **Decided 2026-12-21, not built** (new, or a
change to what is built). Words: *model* = she writes from facts; *phrasebook*
= her lines written ahead, refreshed daily, fixed fallback.

| # | Scene — when | Phone | Mac | Words | At most |
|---|---|---|---|---|---|
| L1 | **Installed** — first launch of a new person: who she is and one question about the person; the three questions about the app are there to tap | built: speaks by itself on a new install, once the cloud is allowed; the name is asked on the next day (the phone's `doc/ling.md` § The first day). The Mac still tells of the app and its places | built: [A first open on the Mac](session.md#a-first-open-on-the-mac) | model | phone once per install; Mac once per account |
| L2 | **Updated** — first launch of a new version: congratulations, what this version adds; features only, never fixes | built | built: [Ling speaks first on the Mac](session.md#ling-speaks-first-on-the-mac) | model; facts from a what's-new list shipped with the build, one entry per version (a test fails when the version has none) | once per version |
| L3 | **Signed in** — a sign-in the person did, never a launch: welcome back, what this device has now (Mac, plan, allowance) | built | built: a sign-in from the page or the app | model | each sign-in |
| L4 | **Signed out** — what stays on this device, what needs signing in again | built | built: said in the signed-out Mac's own chat | model | each sign-out |
| L5 | **Mac connected** — the Mac's name, what this phone can do at its level, how to get more (the owner grants it in Settings) | built; reverses 2026-11-09 "the Mac link stays silent" | — (see L7) | model | after a pairing, or after ≥ 10 min apart |
| L6 | **Mac disconnected** — what stops, what still works on the phone alone | built | — (the Mac's devices page shows it) | model | link down ≥ 2 min with the app in front, or unpaired; a drop healed within 2 min says nothing |
| L7 | **A phone joined this Mac** — which phone, whose account, its level, how to change it | — | built: an account the phone only claims is said to be unconfirmed | model | each new pairing |
| L8 | **Trial nearly used** — 20 % left: what is left, what happens at zero, the plans | built | built (the fixed banner is gone) | model | once per crossing |
| L9 | **Allowance spent** — the day's or the month's: when it returns, the plans | Decided 2026-12-21, not built (today a phrasebook line in voice, a banner elsewhere) | built: a plan's allowance | model | once per spend |
| L10 | **Subscribed** — thanks, what it bought | built, through the one entry | built, through the one entry: [A confirmed purchase on the Mac](session.md#a-confirmed-purchase-on-the-mac) | model | once per purchase |
| L11 | **Subscription ended** — cancelled and run out, or refunded: what stays free | built | built: from a subscription this Mac knew | model | once per change |
| L12 | **Renewed or plan changed** — only when the plan or allowance changed | Decided 2026-12-21, not built | Decided 2026-12-21, not built: the site's entitlement names neither the plan nor the size of its allowance, so a change cannot be seen | model | once per change; needs the entitlement's change history, so built last |
| L13 | **Refused** — asked for something above this phone's level, or not theirs | built (only what the person asked) | built | phrasebook | once per kind per run |
| L14 | **Versions out of step** — the phone or the Mac needs an update | built | built | phrasebook | once per run per side |
| L15 | **Starter tip** — a later day, one thing near what they tapped or said; nothing near, no tip | built; Decided 2026-12-21, not built: a case of the one entry | built (on a tap) | model | one a day; can be turned off |
| L16 | **A task finished** while the person was away | built (Ling's lock-screen line) | built, told by Yinyue's [herald](#yinyues-behavior) | phrasebook / model | once per task |
| L17 | **A lesson or scene begins** — one the person started; she opens it | built (灵语, 灵境) | built | model | per start |
| L18 | **An errand ended** — a photo sync or backup they asked her for ran on after her answer, and is done or failed (`errandEnded`) | built; in an open live talk her voice tells it | — (a [background task](background-tasks-spec.md)'s end is a turn there) | model; a plain status row as the floor | once per errand |

### Yinyue's scenes

All built; listed so the picture is whole. No new ones in this design.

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
their built lanes.

| Rule | Ling | Yinyue |
|---|---|---|
| Speaks | always: the whole reply is her line | may stay `SILENT`; only the final paragraph is said |
| Needs | a model the person can use | to be met, and a model |
| Budget | outside Yinyue's; once per its key (install, version, purchase, crossing) per account; the Mac link debounced (L5, L6) | phone: wakes 6 a day, notices 1 per 10 min, lock-screen lines 2 a day; Mac: one hourly ceiling shared by glances, unasked moments and woken notes ([Speaking unprompted](#speaking-unprompted)), moments a 10-min cooldown; push 2 a day. Warnings are exempt |
| Quiet hours | none: she speaks only in the app, in front | Mac 23:00–07:00 ([Speaking unprompted](#speaking-unprompted)); lock screen and push by their own lanes |
| Not while busy | never into a running turn, an open lesson, a voice talk or music being chosen: it waits | never into a running turn; Mac moments wait for a quiet pause; phone notices wait after a touch, while music plays or deep in a screen |
| Expiry | waits at most 30 min, then dropped — said late is worse than not said; an errand's end (L18) up to 18 h | phone wakes 18 h; Mac moments 15 min, or up to 12 h by the app's `keep` |
| Where | the chat, on the device where it happened; in-app only, no push | chat, lock screen, Mac bubble or stage, push |
| No model, consent or allowance | dropped; L4, L8, L9, L11 and L18 keep a plain status row as the floor (L4: signed out, there is often no model) | rules lines and her phrasebook still reach the person |
| Pairs | the newest of a pair wins (connected, then disconnected before she spoke: only disconnected) | once per key a day |
| Language | the person's app language | the same |
| Account | queued and keyed per account: account A's scene never speaks under B | the same: the phone's wake queue is the account's, and a kept Mac moment speaks only to the account it came under |

### One entry per device

- **Phone:** one closed list of Ling's events and one entry that turns an
  event into her turn (`services/ling_events.dart`): producers report the event
  and its facts; one match builds the facts; the entry queues per account and
  runs Ling's hidden event turn when the chat exists, the app is in front and
  nothing runs. Welcome (L1) and purchase (L10) speak through it, their own
  rules deciding when. The tip (L15) has its own runner over the same hidden
  turn. Yinyue keeps her wakes and resident notices, through that door too.
  Built.
- **Mac:** built. `server/ling_events` is the engine's one list of Ling's
  events (`LingEvent`), its queue and its one entry
  ([Ling speaks first on the Mac](session.md#ling-speaks-first-on-the-mac));
  `server/welcome.rs` decides when the greeting (L1) and the tip (L15) are due
  and starts them through that entry. Yinyue keeps app moments, the resident
  and notices.
- **Locks:** a test fails on a second caller of Ling's event turn on either
  device; each scene is a case of the one list; the scene names are shared
  and a test compares the two devices' lists; once-per-key, debounce, expiry
  and per-account tables are tested. Built on both; the Mac's test holds a
  copy of the phone's names, since the two repositories share no build.

Order: the phone L1–L11 first; then the Mac L1–L4, L7–L12; L12 last. Not in
this: new Yinyue scenes, push for Ling's scenes, a Mac line when a phone drops.

## The phone

Home is one Chat with Ling and, once met, Yinyue. The Dart loop keeps a
local thread with both speakers, rebuilt for the answering member. Mac
sessions can be viewed remotely, but each thread lives where it started.
Across devices, continuity comes from shared facts and memory, not a merged
transcript. The phone checks the Mac's current day when handing off and
names the receiving app place; that does not move the phone's own thread.

The phone's thread is a day's too, from 04:00 on its own clock. It takes up a
new day when the app is opened again, or when something lands while nobody is
looking; an open chat, a turn or a live talk past 04:00 stays in its day. A
day that is over is kept on the phone, per account, and shown by scrolling up; the
menu on its line deletes it, with the pictures only it named. Every turn of the new
day, and a live voice, is told the last line said in the day before (the Mac's cut,
240 characters). The rest she reads with `past_talk`, the Mac's tool by name, words
and answers, on the days this phone keeps; a live voice asks her text side for it.

## Implementation status

- **Built (source read):** engine tool registry, `AppTool` and its index,
  the app action judge and Mac catalogue; companion moments, heralds,
  speech gating, notes and push in the engine. Phone `screens/chat` and
  `services/tools` show the two speakers, registry/packs and daily hand-off;
  `services/yinyue/cloud_voice.dart` supplies conditional phone speech.
- **Not built:** the ordinary app-place core-plus-reach tool set above;
  the phone's cells of Ling's event lines in
  [Speaking first](#speaking-first), and a renewed or changed plan (L12);
  every-place memory is tracked in
  [Session](session.md#implementation-status).
- **Not checked:** full per-app action coverage or single-writer adoption,
  deployed phone behavior and cross-device delivery end to end.
