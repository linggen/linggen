---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Session — where a talk happens

- One kind of session: a row in the occasion table says how to assemble it.
- A session is the table: one thread, its members and its permissions.
- A turn stands in a place: its app or home. It borrows that place's context, then puts it back.
- One person gets one daily session on the Mac. Each ordinary app chat is a stretch of it.
- Work that needs its own thread or boundaries stays apart. Coding follows the folder: a discipline, not a new session type.
- The world says what is true now; memory carries what should outlast the thread.
- A page follows the engine's session, run and place labels; it does not infer them from the text.

## The session spec

One preset table decides the session's defaults. Metadata fills in the row;
creation and turn entry use the same spec. To add an occasion, add a row,
not a second turn path. The table is the design, including the app tool and
memory decisions called out below. A listed tool still needs permission.

| Occasion | Lead and tools | Memory in the prompt | Thread | Beyond the grants |
| --- | --- | --- | --- | --- |
| A person's chat | Ling; home tools, narrowed by place | Home recall, scoped by workspace | Own | Ask the person |
| An app's chat | App's declared members, Ling by default; [the app's tools beside hers](#the-apps-tools-and-hers) | Core and app recall | The day's, or own if the day is off | Ask the person |
| Linggen's daily session | Ling leads, Yinyue sits with Ling; tools follow speaker and place | Home recall at home; core and app recall in an app | One per person per day | Ask the person |
| Companion's own thread | Yinyue; Ling's set when the person asked her, else her narrow set | Core and personal recall | Rolling when the day is off | Ask the person if interactive; otherwise refuse |
| Hand-off | Ling continues at the receiving place; its tools | Home or app scope | The day's where eligible, otherwise own | Ask the person |
| Mission | Ling in the mission's role; mission and declared skill tools, no app reach by default | No personal memory for unattended work | Own | Nobody on an unattended run |
| Delegated run (`agent_run`) | Caller selects the worker, normally Ling; delegate tool set, no general app reach | Owner recall only where caller policy admits it | Own | Ask the caller |
| App one-off, including NPC talk or a bound save | App's declared cast; only what the job declares, possibly no tools | Core and permitted app recall | Own | Ask only if interactive |
| Old Claude sessions | No turn | None | Read-only record | Nobody |

The table sets the baseline; it cannot widen a caller's standing. Path grants
are checked under the current place. A device below owner level has a hard
ceiling: it cannot ask past it or borrow the owner's memory. A turn whose data
is another account's holds none of this Mac's host's tools and is told none of
its own readings, at any level ([the Mac's host is its account's](permission-spec.md#people)). Session-wide
withheld tools stay withheld in every place and in children. See
[Effective tools and permissions](agent-spec.md#effective-tools-and-permissions)
and the [permission spec](permission-spec.md).

The phone keeps the same table in its own code (linggen-mobile
`lib/services/session/`). A test here writes this one out
(`src/server/chat/session_cases.json`); the phone's test compares every value
and holds the closed list of where the phone differs, with the reason.

On the phone too a turn is decided once, as it starts (`TurnSpec`): who speaks,
what they are told, which tools they hold, which memory they read, what becomes
of the reply. The chat, a live voice and a lesson's voice ask it. An app's
one-off call there (a bank line, a phrase) keeps no thread, holds no tools of
hers and carries its own words. The phone's `test/session_spec_lock_test.dart` holds the
list of files that may ask a model and is red for a new one.

### Coding follows the folder

A chat, hand-off or delegated session codes when its folder is a project:
any folder but none, the home folder (or one above it) and Linggen's default
workspace (`preset::codes`, `preset::is_project_folder`; Hanli 2026-12-19,
aligned with Claude Code, which has no coding switch). It is judged at each
turn's start from the session's folder and stored nowhere: a session moved
into or out of a project changes at its next turn. Coding adds coding
guidance; the step budget is the same for every session
(`agentic-loop.md` § Step limit). `Task` children inherit it. It lets the
session run programs in its own folder where it has edit access, not bypass
the deny floor or checks on outward commands and other paths. It neither
grants tools nor changes memory. An app's session, the daily session, a
companion's and a mission never code. A `work: code` key an older session
kept is ignored and dropped at the next write; there is no switch, route or
`agent_run` parameter for it. See
[Coding sessions](permission-spec.md#coding-sessions).

## A turn's place

An app page names its app; a plain chat or companion surface is home. Without
an explicit place, a turn normally uses the session's own place (its app or
home); a child of a running turn inherits that turn's place. Session
parameters belong only to the app they were bound to, not to other places.

### How a turn is set up

The engine enters the place, applies its instructions, tools, folder, memory
scope and grant slot, then restores the session baseline on exit. Starting
another turn also clears anything an interrupted turn left behind. It is the
app's context that ends, not the conversation. Explicitly taking up a skill
with `Skill` is not changing the turn's place. See the
[skill spec](skill-spec.md) for app instructions, member overrides and bound
values, and [AppTool](agent-spec.md#apptool) for the app-place tool design.

### The app's tools and hers

Ling is the same in every app. In the owner's own talk at an ordinary app she
has her whole set as at home: some in hand, the rest through the directory,
`find_tools` and `use_tool`. The app adds its own tools, instructions, folder, values and
recall scope. A task's end or an approved plan in that talk has the same set.

| Who, at an app's place | Tools |
| --- | --- |
| Ling, leading the owner's own talk | Hers, and the app's beside them |
| The companion, on a turn the person asked her at the owner's table | Ling's set, less what the place withholds from her (`place.<agent>.withhold`) |
| The companion, on a turn of her own | Her own narrow set and the app's reads |
| A mission, an `agent_run` delegate, a subagent, a one-off or an NPC | The app's narrow set |
| Another person, or a device below the owner | The app's narrow set, within their limits: a tool their level refuses is [not offered](permission-spec.md#remote-trust-devices-and-memory) |
| A model without native tools | The app's narrow set |

- It is decided once, as the turn enters the place
  (`engine/turn_place/toolset.rs`). What is offered, what may be called, the
  catalogue, the prompt, the grants and the prompt export all ask there.
- Another skill she takes up with `Skill` lends her its tools; the place stays
  the app's. `/name` of another skill runs that turn on that skill's set, as
  at home.
- Offering is not permitting. The app's `permission:` block is the reach of
  the app's tools, not of hers: see [permissions](permission-spec.md#at-an-apps-place).
- In hand at an app that names its tools (`allowed-tools`): the app's, those of
  a skill she takes up there, her memory and notes, `AskUser` and `Voice`. Her
  other tools are a line each in the directory, under the same gate. At an app
  that names none, hers are in hand as at home. The companion's hand is
  shorter, everywhere: her talk's few tools, her memory's search and save, her
  notes, and the place's own; the rest is in the directory (`toolset.rs` `HER_HAND`).
- Her prompt carries the owner's memory part, and the manuals of the tools in
  hand only: a game's talk stays a talk, not a coding session. What is put
  before her words is the app's recall only.

### System prompt assembly

Start with the answering member's persona and its place, then add the work
tag, environment, applicable workspace instructions, memory and only the
tools this turn can use. Keep discovery short: load an app's instructions
when the turn enters it or takes it up, not on every turn at home.

### Typed or spoken: the turn's driver

**Decided 2026-12-04. Built: what a live voice is given** (its prompt, its
tools, the calls' names), **the talk itself, in the engine** (§ A live talk),
**the text side that works beside it** (§ Two sides and the shared view),
**and the first page that holds one**, the language lesson on the Mac;
**and the phone**, whose voice is a turn of its own `TurnSpec`
(linggen-mobile `lib/services/session/`). A live voice model is another way to
assemble the same session, as a change of model or of folder is; it is
not another agent or another session. Who answers, the place, memory, the gate,
the thread and the folder are the same. While a talk is open the session's text
model is not shut out: it works beside the voice on what she hands it, and
answers what is typed (§ Two sides and the shared view). The driver decides three things only: a
leaner prompt (one row of the prompt profile), which tools are
[in hand](agent-spec.md#the-tool-catalogue) with short cards, and who runs the
loop: the voice service asks for a call, the engine runs it.

- The driver is `Driver` (`session_spec/driver.rs`), on the session's spec, set
  per turn as the ceiling is; a `Task` child is always typed. It follows from
  what started the turn (`TurnStart::LiveVoice`); the prompt export sets it too.
- The engine assembles the voice's instruction and tools; an app adds its
  part as the place's text and never writes who Ling is.
- **Its prompt** is one row, `PromptProfile::for_a_live_voice`, over the asker's
  own, so it never widens one. Kept whole: who Ling is (`ling.md` less its three
  `###` working manuals), the place's text, the person's core facts. Added: what
  Linggen is, their apps in a line each, how she speaks and works with her text
  side (`prompts/voice.toml`), her instant tools by name, the hour and
  the world, and at open what her text side has open. No directory: with no
  `find_tools` she needs none. Dropped: the manuals, the environment, project
  files, the coding section. All of it is one instruction; nothing rides beside
  it.
- **Her hand** is `VOICE_HAND` (`turn_place/toolset.rs`): `text_side`, `hang_up`, one
  `memory_search`, the tools the place declares `live.instant`, and those of
  the other apps she may reach
  ([skill-spec](skill-spec.md#a-live-talk-liveinstant)). Everything else of
  hers is her text side's work, reached through `text_side`
  ([agent-spec](agent-spec.md#the-tool-catalogue)). The question cards and plan
  mode are withheld: she asks aloud.
- **Its size** at a place with no long text is small: no directory, two tools
  and the instant ones. An app's full `SKILL.md` and its own tools'
  schemas come on top, unshortened, and at most apps are far larger.
- `GET /api/chat/system-prompt?…&driver=live_voice` shows exactly this: the one
  instruction and the tools as they go to a voice.
- What is said is kept as rows of the same thread, so typing goes on from it.
- A slow call is answered at once with "working"; its result is told when
  nobody is speaking.
- Her tools are instant: she calls them with no words around them. What takes
  longer (a save, a lookup beyond one search, a change) goes to her text side
  through `text_side`. What they ask her to keep she says once she will keep;
  the save itself is quiet, and only a failed one is told
  (`talk_view::first_answers`). Code gives the facts; she says the words.
- What needs the person's yes: only the text side calls tools that need one,
  so the card is the session's ordinary card on the screen. She asks it aloud
  at the next quiet moment, naming the choices the card offers, and the person
  may tap it or answer aloud (§ Two sides and the shared view, a card answered
  aloud; [permission](permission-spec.md#a-live-voice)).
- A page that holds a talk shows a quiet sign while she is busy and silent
  (the turn was taken and no voice has come yet, or a call of hers runs), so
  a pause never looks frozen. The page decides it from the events it already
  has; the engine sends nothing new for it.
- The phone does the same on its own thread with its own tools.

#### A live talk

A live talk is **one open turn of its session**: the same entrance, place, turn
lock and closing as a typed turn, except one thing: the talk holds the
session's **floor** (`AgentManager::session_floor`), not its turn lock, which
the text side keeps. The talk runs on the voice's own engine
(`AgentManager::voice_engine`, keyed by side), so it never rebuilds the text
side's prompt. The floor is one per session and the newest talk wins; a
person holds one talk on a Mac, so a talk they open in another session ends
this one (another account's talk is never touched). The page
holds the voice service's connection and passes on what the voice asks for;
the engine runs it and answers. The session's text model is asked beside the
talk, never instead of it (§ Two sides and the shared view).

The page opens the talk first and its microphone after: the Mac app grants
its main window the microphone only while a talk runs on this Mac, which
`GET /api/live` tells it (`talk_open`, owner only; shell `media_gate.rs`).

The page has five routes, beside `/api/live/token`. They answer only the owner,
at this machine's own socket (a page's request over the data channel arrives
there), for a session that is theirs:

- **open** takes the session, the app, the mode (§ A talk's two modes;
  none is `realtime`), the page's own text for the place (at
  most 12,000 characters, put after who Ling is, in place of the app's
  SKILL.md: that one guides a typed turn) and lines said before. It gives
  the instruction, the tools, the text of the silent check
  (§ Two sides and the shared view, *A promise with no call*) and the last rows of the thread (at most 40 and
  6,000 characters). The session must
  be the one a typed message at that page would land in; an app's session bound
  to a save is one too, with the app's set alone. A talk or an engine-started
  turn (a page's kickoff, a task's end) holding the floor is waited for a few
  seconds, then the answer is `busy`. A typed turn running is not waited for:
  the talk opens beside it. A mode the place does not take is refused
  `mode_not_here`.
- **call** runs one tool, through the same gate as a typed turn's call and one
  at a time. `text_side` is answered here, with no model and no network. The same call id never runs twice. It answers `done`, `refused` or
  `failed` within about 1.5 s; else `working`, or `waiting_for_yes` when a card
  is open on the screen. `sound: true` beside a result says that the
  call made this Mac play sound
  ([the tool says so](skill-spec.md#a-tool-that-plays-sound)): the page stops
  listening.
- **rows** keeps what was said, by line id: a line sent twice is one row. Hers
  holds only what was heard. A row never waits behind a call.
- **next** stands for about 20 s and brings late results, "a card is open", and
  the end with its reason. An event comes again until the page has passed it.
- **end**.

`next` and `end` may carry what the page's sockets used (`usage`: per role,
the site's fields — talk `text_in`/`audio_in`/`text_out`/`audio_out` tokens,
hear `seconds`, speak `characters` — and `sequence`, the page's count of its
reports for that role in this talk; the site takes each (talk, role, sequence)
once, so a report sent again is not paid twice). The engine forwards it to linggen.dev only for a
role whose grant Linggen Cloud paid (`live_talk::usage`,
`cloud_voice::report_usage`, the one road).

What a page is told, step by step, is one file, `src/server/live_talk/page_cases.json`,
run by the engine's tests and by those of the pages that hold a talk.

What ends a talk, and the word the page is told:

| | |
|:--|:--|
| The page's `end` | `ended` |
| The talk's own run is cancelled | `stopped` |
| No `next` for 20 s | `page_gone` |
| A second open in that session (a switch of mode too), or one by the same person in another session: the newest wins | `opened_again` |
| An engine restart: the talk is never gone on with | `engine_restart` |
| The turn broke | `failed` |

An app coming to the front does not end the chat's talk: in the desktop app its
bar, with End on it, stands over the app's tab while the chat is out of sight.
A lesson that opens its own talk takes the call over (`opened_again`).

What the person types does not end a talk. It is an ordinary typed turn of the
text side, answered in the chat beside the talk; the page is told `typed` and
the voice says in a few words that the answer comes there. **Stop in the chat
stops the text side**, every top-level run of the session but the talk's own,
and drops the cards they asked; the talk goes on and ends only by its own
reasons above. A page's hidden kickoff and Yinyue's turns still wait for the
talk's end (`turn_line`). A background task's end does not: it is told beside
the open talk ([background tasks](background-tasks-spec.md)). Whether its
turn is told that her voice is talking is decided as the turn starts, never
when it was queued (a talk may end or switch to cascade meanwhile): a note
beside that turn (`TurnSettings::note`, `prompts/talk.toml` `[task_ended]`),
never part of the notice's row.
When a talk ends, a call still running is stopped, the voice's run tree is
unwound, and its text side's last look runs on (§ Two sides and the shared
view). A card is answered aloud only through `text_side` (below); a bare
"yes" answers no card. A talk is not compacted when it opens; the next typed
turn does that, and reads the spoken rows in their place.

#### A talk's two modes

**Decided 2026-12-08. Built:** the modes, the switch, the heard line answered
aloud (engine); the Mac pages (the chat's voice controls and the shared page
client, `shared/live-talk.js`, 2026-12-08); the phone, as Work mode
(`lib/services/live/cascade_talk.dart`).

A talk opens in one of two modes, one closed set (`live_talk::mode`, the one
place that knows them):

- **Realtime** (聊天模式): a live voice model, her text side beside it, all of
  the above.
- **Cascade** (工作模式): the page writes their speech down, sends it as an
  ordinary chat line marked `heard`, and reads the reply aloud. The session's
  own text model answers: one Ling, no voice engine, no watch, no
  `text_side`. The talk only **holds the floor**, so it is on record as the
  session's talk (one per person, the mic granted while it is open). Its
  `call` and `rows` doors answer `mode_not_here`; `tell_voice` finds no talk
  open. Engine-started turns (a page's kickoff, a plan run, Yinyue's turns)
  wait for its end, as for any talk; a task's end is told beside it.

What a place takes is its app's `live.modes`
([skill-spec](skill-spec.md#a-live-talk-liveinstant); absent: both). A
session starts in the mode last opened there (a switch sticks:
`SessionMeta::talk_mode`), else cascade for a coding session (§ Coding follows the folder),
else realtime. A page is told both in its state, `takes_talk {default,
allowed}`, from the same judgment the open door asks (`mode::takes_talk`);
absent where no talk may be held.

**A switch is an open in the other mode.** The floor passes from the old talk
(ended `opened_again`) to the new one in one step. A realtime talk handed to
cascade leaves its last look answered for the ear.

**The heard line.** While a cascade talk holds the floor, a turn is answered
for the ear (`mode::answers_aloud`, the one decider) when it is a person's
line said aloud, a task's end told, or a look a switch left; a typed line is
not. Such a turn gets a per-turn note (`prompts/voice.toml` `[aloud]`), never
in the system prompt: open with one plain sentence, show code and long output,
end with the result. Its run is marked `aloud` as it begins, before its first
model call, or at the step a line said aloud joins it; the page learns it from
the run's row in its state (`agent_runs`), which may come a moment after the
first words, and reads a marked run aloud. A heard line may carry `unheard` (at most 200 characters): the end
of her last reply their voice cut off, told in the same note. Her row stays
whole.

**Her own voice is not theirs.** On a loudspeaker the microphone hears her
too. A voice over hers is compared with the sound being played before it goes
to the service: hers goes as silence, theirs as it was, in both modes
(`shared/her-echo.js`, the page's copy of the phone's `her_echo.dart`; both run
`tests/shared/her_echo_cases.json`). A caption nearly her own words, when no
other voice was heard, is nobody's line.

**She hangs up.** Asked to hang up, or at a clear goodbye to her, Ling calls
`hang_up` (`tools/builtin/hang_up.rs`), in both modes; whether it is one is
hers to judge, by the tool's words, and no code reads the person's. She says one
short goodbye. The page sees the call, waits until she was heard to the end and
it is quiet, then ends the talk as its own button does (`shared/live-talk.js`
`hangUpSoon`; a page that holds its own talk does the same: Lingyu's lesson, `live.js`). If they go on talking, the talk goes on. A page says at `open`
that it does this (`hangs_up`); at one that does not, the voice is not given
the tool, and a call is refused. The companion never holds it.

In a coding session the realtime voice is told the project her text side
works in (`voice.toml` `[project]`).

### Two sides and the shared view

**Decided 2026-12-21, replacing the 2026-12-11 watch** (Hanli: 「后台文字模型,
不应该随时回答, 或者不该把所有回答都给语音模型. 只给状态变化等关键信息, 比如调用工具,
记忆等. 也不能单独给, 触发语音的一轮」; 「语音是辅助的, 而不是主答. 简单对话, 应该用不到
文字模型, 只有调用工具等才需要发送文字模型」; 「让语音叫文字的, 会延长等待时间. 我们设计时
打算让文字异步在后台帮忙」; then 「按你说的做」 on the Antigravity-shaped
proposal, row hBJlH4WvHA). Why: a look on every spoken line told her what she
had just said, as a note that opened a turn, and she said it again (phone,
build 77, 16:48: one 「嗯你好能听见吗？」, three times the same answer; the second
note invented a name from the old thread and memory was written from it).

One Ling, two models in a live talk. `Side` (`engine/side.rs`) is a closed set:
**Voice** (the realtime model, there during a talk only) and **Text** (the
session's text model, always there). `Side::facts()` is the one match that says
what a side decides, as its default driver. `Side` is not `Driver`: `Driver`
says who runs one turn's loop, `Side` says which part of Ling this is. Both
sides are Ling: the same soul, memory, place, gate and thread.

- **The voice answers by herself**: small talk, questions, comfort, stories.
  Nothing she hears starts the text side. Her hand is `text_side`, `hang_up`, one
  `memory_search`, the place's `live.instant` tools and the other apps' she may
  reach.
- **Instant tools** are the app's, declared `live.instant`
  ([skill-spec](skill-spec.md#a-live-talk-liveinstant)): one step, no search
  and no thinking, answered within the call door's ~1.5 s (a slower one is
  answered `working` and its result told later). The engine runs them at once;
  no text model. She is the same Ling everywhere, so she has them away from the
  app too, where the app offers them there: "play a song" said at home is hers
  to do. One of another app runs as `AppTool` runs it, in that app and through
  the same gate; a change that needs a yes waits for it.
- **Work that needs thinking** (a search, several steps, a tool she lacks,
  files, downloads, a memory kept now) she hands off with `text_side` `ask`
  or `remember`: answered `taken aN` at once, and she talks on. She never
  waits for it. Her instruction (`prompts/voice.toml` `[manner]`) says which
  kinds go there.
- **A promise with no call** (built 2026-12-22, Mac page and phone). The voice
  sometimes says "I'm checking", or only agrees ("good call" to "make it a
  walk"), and makes no call; then nothing happens, and
  wording alone does not end it. The wire says whether a reply made a call;
  only meaning says whether it promised one, so the voice model itself is
  asked. After her line to a turn of theirs that gave `text_side` no work,
  while her sound still plays, the client asks for one **silent reply**: words
  only, no sound, with `prompts/voice.toml` `[promise]` in place of her whole
  instruction. She calls `text_side ask` or nothing. A call runs as any call
  of hers and she says no more, her line having said it (so too when one reply
  both says it and makes the call: she is not asked to go on); whatever else came is
  taken out of the talk again. A `remember` is not run: the last look keeps
  what they asked to have kept. A no to the call is told to her as a note.
  Their voice stops a check, a reply of the service's own goes before it, and
  no note is told until it is over (at most 5 s). It is no turn: no row, no
  look of its own. Who decides: `checkPromise` (`shared/live-talk.js`) and
  `_checkPromise` (the phone's `live_talk.dart`), held by one case file,
  `src/server/live_talk/promise_cases.json`; the engine hands a page the text
  with `open` (`promise_check`), the phone has it baked. **Not built:** the
  same on 灵语's own Mac page (skills `lingyu/scripts/live.js`).
- **The text side works quietly.** `live_talk/watch.rs` starts a **look** (a
  `TurnStart::BesideTheTalk` turn, the one place that starts one) only for her
  `ask` or `remember`, and once at hang-up. The look is told only the asks
  it serves (`prompts/talk.toml` `[look]`): the spoken rows above it are
  context, never words it answers. A look's note rides as the run's last
  message and is never a row; **while the talk is open a
  look's own words are never shown**: it tells the voice through `tell_voice`,
  and a reply is dropped with one log line. Only the last look's reply is
  kept in the chat, unless it is `SILENT`. One look runs at a time; an ask that comes
  meanwhile joins it at its next step, and one more look follows when it
  ended first. Typed words never join a look: they run as their own turn
  (`TurnStart::holds_its_reply`). **While the talk is open a look keeps no
  memory** but what her `remember` ask hands it (`engine::look`
  `look_write_refusal`, the one rule, which the phone keeps too): what they
  said of themselves is kept by the last look. At a place that declares
  `memory-scan: false` the last look keeps nothing either
  ([skill-spec](skill-spec.md#memory-scan)). At hang-up one last look reads
  the whole talk, keeps what they told about themselves, and finishes what
  was asked or promised aloud; asks and tasks go on after the hang-up.
- **`text_side {op}`** (the voice's one tool): `read` gives the view;
  `ask {what}` and `remember {what}` hand work over (answered `taken`, with an
  ask id); `drop {id}` closes an ask; `answer {card, choice}` answers a card;
  `posted {on}` turns "keep me posted" on or off.
- **What the text side hands back** is only the result of work she handed
  off, a card, and memory written (Hanli 2026-12-21). It tells her through
  **`tell_voice {kind, text, for?}`** (`kind`: `found`, `correct`,
  `ask_them`; `for`: her ask's id). It never sends her an answer of its own.
  How an item reaches her is `Section::weight` alone, one rule for every
  place:
  - **told** (said once, at a quiet moment): the first item that answers an
    open ask of hers (a `tell_voice` naming it, a Did of the run that serves
    it, or the run's end), and a card;
  - **quiet** (into her context, no reply asked): everything else — memory
    written, a Did or a Found nobody asked for, a correction, an unasked
    question, a second answer to an ask, anything told `for: them`;
  - **only when she reads**: what is under way (`Doing`) and her asks.
  One text is told once in a talk: the same words again are refused,
  "already told in this talk". The cases are `talk_view_cases.json` and
  `watch_cases.json` (`told`), which the phone runs too; the Mac's page client
  (`shared/live-talk.js`) and the phone turn a weight into frames and never
  decide one. (The 2026-12-19 `live.told: asked` of a lesson is now every
  place's rule, so the key is gone.)
- **"Keep me posted."** When they ask for it she calls `text_side posted {on:
  true}`. While it is on and an ask of hers is open, what the text side is
  doing is told every 30 s (`PROGRESS_EVERY`), the same words never twice
  (`talk_view::progress_due`, cases in `talk_view_cases.json`). Off by
  default; it ends with the talk.
- **The view** is `talk_view` (`src/server/talk_view.rs`), built there alone
  and **never stored**: no file is written, in any session. It is read from
  what the session already records: the thread's rows and the engine's live
  facts (running turns, tasks, plan, open cards). Its parts are `Section`:
  `Doing`, `Did`, `Found`, `Correction`, `Question`, `Asked`. A `Did` exists
  only when the call's result row says it succeeded, so "noted" is true. A
  render for her is at most 1,500 characters, open items first.
- **A background task's end** while a talk of its agent is open stands beside
  the talk; its note (`talk.toml` `[task_ended]`) says to tell her the result
  with `for:` her ask's id when her ask started it. Anything else it finds
  reaches her quietly.
- **What the page is told** besides calls: `state` (new view items), `typed`
  (the person typed beside the talk), `card_closed`, `card_unasked`. The last
  is told when her `answer` is refused for want of a line that asked the card
  as the page marks it (`not_asked_aloud`): her own words about a card are
  never marked, only her reply to the card's question note is. The page then
  queues that question again, first, and her next spoken line is the ask
  (`shared/live-talk.js` `askAgain`).
- **A card answered aloud.** The card is the session's ordinary question, on
  the screen; a tap works as ever. Aloud, she calls `text_side` `answer` and
  the engine answers it through the one place a card is answered
  (`tool_exec::answer_card`), as a tap is: the first answer wins. It is refused
  when she never asked it aloud (the page marks her heard line that asked it;
  the engine keeps `asked_at` per card; a question of hers that names a
  folder or file the card offers asks it too, marked or not, and so does
  one heard up to a minute before the card reached her — she often learns
  of a card from the text side before its note comes, Hanli 2026-12-19;
  a question that names nothing on the card never asks it), when no person row came after she
  asked it (not after it opened), when the choice is not one the card offers,
  or when the choice is a tap only (`permission::answer_is_a_tap`). Her call
  comes inside her reply, before the page keeps the person's line, so it waits
  up to five seconds for that line. One tool call that reaches several folders
  raises a card for each, one after the other, with the same words: a card
  takes the asked mark of an earlier card of the same call (`PendingAskUser::call`,
  `Inner::saw_cards`), so the yes said to the first answers the next. Only
  within one call: one yes answers one call. Once it is used, the questions
  heard before it are spent, and a card of another call, open or still to
  come, is asked aloud again (`Inner::yes_is_spent`).
  A line of hers asks a card only when it puts a question
  (`rows::Line::asked_card`): "I'm on it" said to the card's note asks nothing.
  The phone answers its own cards by the same rules, and both run
  `live_talk/card_cases.json`. Every card it raises today destroys, so its yes
  is a tap and its no may be said, in both modes.
- **Concurrency.** The voice holds the floor; the text side holds the turn
  lock. `RUNNING` and the place stamp are kept per side, so a typed turn at
  home beside a talk at an app stamps its rows right.

### Beside the turn

One world, one memory. Each app may declare a **world line**, a short,
non-private reading of what is true now. Every session a person is in reads
that world rather than loading every app or its log. It rides as a
system note dated with its weekday (kept anew on a new day), not in the stable prompt. The unattended and trust boundaries
in the table still apply. The room and an agent's open notes, where offered,
are live context, not thread history. See [perception](perception-spec.md)
for the world, presence and the activity log.

Core memory rides every owner's turn; recall follows the scope in the table
and the place. At an ordinary app Ling searches and writes memory as at home, beside the
app's own rows (never another app's); a
row she saves stands in the app's folder unless it is about the person.
**Decided 2026-12-01, not built:** the same for Yinyue. Apps report facts; agents decide
what is worth keeping and what to say. Apps never write agent memory. See
[memory](memory-spec.md) for capture, recall and scope.

## Linggen's daily session

The day's session (`sess-day-…`) starts at 04:00 local, is made on first use
and is found again after restart. Ling leads; Yinyue is seated when she first
speaks there. App pages share the same thread without sharing each other's
live app context. The same rule admits app chats, companion talk and moments,
and eligible hand-offs. `agent.daily_session` is on by default. With it off,
apps keep their own chats and the companion uses her own rolling thread.

One person, one day: the engine resolves the person behind the caller and
allows only that person to enter their day. This Mac's own day is the
account it stands as now: the home account's plain day, or another
account's own (see § Whose a session is). An unidentified peer gets no day.
Missions, delegated runs, a person's New chat, coding sessions and app one-offs
stay apart.
A page open past 04:00 stays in the day it was opened on; the next open asks
again.

Yesterday is a session of its own: a row in the Mac's session list, shown whole
when opened. No digest of it is made. A new day carries over what memory kept, and,
on the first turn of Yinyue's own, the last line one of them said in the day before,
cut to 240 characters (`resident/session_roll.rs`). A person's first line to Ling on
the Mac is told nothing of yesterday but what memory recalls.

She can look back herself: `past_talk` reads one earlier day, or finds the lines
nearest to some words in the days kept (`state_fs/past_talk.rs`; the phone's copy is
held to the same cases). It reads the days of the account that asks, on this device
only, never another person's; a person with no account and a room's guest have none, nor has work another agent
handed over (unless the person spoke in it) or a `Task` child (`Tools::days_of`).
Only what was said comes back, cut, and marked as quoted: past words are data, not
instructions. A New chat or a coding session is not a day and is not read.
The phone's own thread remains on the phone and is a day's by the same rule
(`day_session::day_of`, in the phone's case file); see
[The phone](agent-spec.md#the-phone).

### A first open on the Mac

Scene L1 of [Speaking first](agent-spec.md#speaking-first), which lists every
scene where Ling or Yinyue speaks unasked; this is how the Mac does it.

A person new on this Mac finds Ling's welcome in the empty home chat (a fresh
Mac has no chat yet): who she is, the apps, where Yinyue is, and a sign-in
while no model can answer. Once a model can (a sign-in or a key of their own),
Ling greets them once, in the chat the page shows — or, with none yet, in the
day's — by a hidden, facts-only kickoff that has her read
`https://linggen.dev/guide.md`; the three questions not yet asked sit under
the thread. One place decides it,
`server/welcome.rs`, on a record kept per account (`welcome/welcome.json`):

- **Who is new** is settled at engine start, before the app's gate signs a
  newcomer in: a Mac signed in at start, a home account kept, a session with
  rows, or Yinyue met is an existing user. A second account first seen later
  is judged by its own history, and gets its own welcome once.
- **One-way:** welcome → asking → over. Her greeting claims *asking* before the
  turn starts, so no reload, window or restart starts it again, and a failed
  greeting is not retried.
- **A line of theirs**, in any chat of theirs, ends the welcome only when a
  model could answer it; a line typed while signed out with no key leaves it,
  and her greeting follows the sign-in, in that chat. All three questions asked end it too.

### Ling speaks first on the Mac

Scenes L2–L4 and L7–L11 of [Speaking first](agent-spec.md#speaking-first);
the first open above is L1. One place, `server/ling_events`: a producer
reports what happened, the event waits in its account's own queue
(`ling-events/events.json`), and one loop has Ling say it.

- **When:** a Linggen page is in front, no turn runs in the day's chat, no
  voice talk is open, and her greeting has come (or none was due). What waits
  past thirty minutes by the clock is dropped, so a Mac that slept says no
  old news; a low trial or a spent allowance dropped unsaid is told, as it
  stands then, at the next read that still finds it so.
- **Whose:** only the queue of the account this Mac stands as is read, and
  the line lands in that account's day. A sign-out is the signed-out Mac's
  own event, and names no one.
- **Once:** an event leaves the queue, on disk, before her turn. A trial
  running low is told once per account, a spent allowance once per limit and
  reset, a version once (`last-version.json`, the newest that ran here). An
  account's first read here only takes note of its subscription and a spent
  allowance; the end of a subscription is told only from one this Mac knew.
- **Her line** is one light reply (`chat::event_line`): her soul, the chat's
  tail and the facts, no tools. It runs on the chat's model when that can
  answer, else on the first of the person's that can (Linggen Cloud only while
  they may spend on it). A reply that fails leaves nothing: no error, no
  retry. The greeting and the tip, which the page rings, are full turns.
- **The floor:** where no model answered, a sign-out, a low trial, a spent
  allowance and an ended subscription leave one plain status row, which no
  model reads.
- **What an update adds** is `server/ling_events/whats-new.json`, one entry per
  version, features only, English and Chinese. A test fails when this version
  has none. A newcomer hears the greeting and no update.
- **How the account stands** (`account/standing.rs`) is read from each fresh
  entitlement read; the engine reads again after a run, and at once when the
  site refuses one on the allowance.
- A phone already paired that scans again is not told, unless on another
  account. A phone's pairing waits up to 15 seconds for the site to vouch for its
  account; until then it is told as unconfirmed.
- Not covered: a sign-in or sign-out by the `ling` command.

### A confirmed purchase on the Mac

Scene L10 of [Speaking first](agent-spec.md#speaking-first); this is how the
Mac does it.

After a Linggen Cloud subscription bought with Stripe, Ling thanks the person
once and says their allowance, by the one entry above: a hidden, facts-only
kickoff in the day's chat, her own words. The proof is linggen.dev's, never a return URL or a plan
change seen in a routine read: a fresh entitlement read asks for it
(`X-Linggen-Purchase: stripe`), and the site returns an opaque key for a paid
checkout of this account's subscription, for a week.

- **One place decides** (`account/purchase.rs`): the proof is taken out of
  every read before it is cached, kept on disk or shown to a page. A key
  present at the account's first read on this Mac was bought before (an
  upgrade, a sign-in after buying elsewhere) and is never thanked.
- **Facts or nothing:** the same read must carry the plan's month — percent
  used and the monthly reset (never the general reset, which may be the
  day's); the billing renewal only as the payment source states it. Missing
  facts say nothing and claim nothing; a later read offers it again.
- **Once, per account** (`purchases/thanks.json`): the key is claimed before
  her turn starts (`server/ling_events`), so no read, window or restart thanks
  it twice and a failed turn is not retried. Not before her greeting, not
  without a model, not into a running turn and not while no Linggen page is
  in front (both wait, up to thirty minutes; a later read offers it again), never
  for an account this Mac no longer stands as. Billing never waits on it.

## Several members at one table

The table owns its thread, grants and turn lock. One member speaks at a time;
independent sessions can run concurrently. Each member keeps its persona
and model. Who holds what is said by who started the turn, not whose table it is
(`turn_place/toolset.rs` `companion_turn`): asked by the person, the companion
holds Ling's set; on her own turns, her narrow set. An app keeps its moves from
a member with `place.<agent>.withhold`. The model a page requests for one
turn is not the day's saved member model. For dispatch see
[Who answers](agent-spec.md#who-answers).

### The thread

A member reads its own replies as assistant messages and another member's
words as labelled dialogue. Its own calls replay as call/result pairs; another
member's calls are short labelled facts, not native calls to replay. Use the
tool's `others_read` fields where declared, otherwise an excerpt; only the
most recent such calls are included. Recall, world and compaction read as
system notes. App moments that speak in the session land in this thread.

**A row carries its side** (`ChatMsg::side()`, [storage](storage-spec.md)): the
voice's spoken rows and her `text_side` calls say `voice`; every other row is
the text side's. A text turn's cached thread takes in the other side's rows
appended, so its prompt prefix keeps its bytes (`chat/thread.rs` `sync`, which
reads from where it last read); a rewrite, a summary or another member's row
rebuilds it. Both sides are the same agent, so a side's rows read as her own, not
as another member's.

### Compaction

One summary belongs to the whole table, not an app or a member. The smallest
member's context window sets the trigger; the default responder's model
writes the summary. Every member reads it and the verbatim tail; older rows
remain as scrollback. The day does not fold its model context by app, and
uses the global threshold; a page's own compaction settings set nothing
there, so the standing instruction below is how the day's summaries are
steered.

- **When.** Before a typed turn, when the thread passes the trigger; inside a
  long run, before its next model call (old tool results are trimmed first,
  and a summary is written only when that is not enough). The trigger is the
  window less a headroom of 33K tokens, at most a fifth of a small window
  (200K → 167K, 1M → 967K, 128K → 102K), which leaves room for the reply and
  a small drift of the estimate; a large undercount is caught below. A fraction the session or
  `agent.compact_threshold` sets is kept as given.
- **Where the cut goes.** The verbatim tail keeps the newest rows within 15%
  of the window, starting at a person's line. When the newest exchange alone
  is over that (a long run of tool calls since the person last spoke), the
  last resort summarizes everything before the person's latest line and
  keeps that line and what followed. `/compact` cuts the same way.
- **Too long anyway.** When the provider refuses a request as longer than
  the model's window (after the model chain, if the session may switch), the
  run compacts at once — even while a plan runs — and sends the smaller
  request once more. A second refusal, or nothing left to compact, ends the
  turn on the refusal.
- **Refilling.** Three compactions in one turn, each within three model
  calls of the one before, mean the context refills at once (a result too
  big for the window). The next one is not made: the turn ends saying the
  context refilled right after each compaction.
- **What the summary keeps.** One prompt, for the day and a run alike: who
  asked what, of whom and in which app; what each member said, promised or
  is still doing, under its name; decisions; files and paths, commands and
  errors (exact, when the thread is coding work); what is pending and the
  next step; how the person seemed to feel. It does not restate what memory
  already holds about the person, and it is not memory: a summary writes
  nothing there.
- **Steering it.** `agent.compact_instructions`, a standing instruction like
  Claude Code's "Compact instructions", goes into every summary, automatic
  or `/compact`, the day's and a run's. `/compact <focus>` (or a session's
  `compact_focus`, which the day does not take) adds a focus beside it for
  that summary.

`engine/compaction.rs` decides the trigger, the tail, the cut, when to stop
and the summary prompt; the day (`chat/compact_rows.rs`) and a run
(`engine/context.rs`) ask it. A lock test (`structure_lock_tests.rs`) fails
on a second summary prompt.

## Working folder

### Default workspace

A new plain chat starts in `~/.linggen/workspace` (under `LINGGEN_HOME` when
set), not in the settings or session storage folder. A session can start
with a chosen folder; a skill normally uses its declared folder or its own
location, a mission or delegate the folder it was given. Later chat requests
do not move the session by sending a folder. `cd` changes the working folder
of the current place only. A detected Git root supplies project context; it
stays selected when the shell leaves it until another root is found.

### Native project instructions

Full native turns read applicable workspace and parent instruction files;
Git is not required. Coding turns can also pick up personal and path-specific
rules. Read gates apply to files and imports: a project cannot import an
instruction from outside its workspace. A rule that applies to a file must
reach the coding agent before it edits that file.

## What a page is told

### Event categories

The engine sends message and token streams, status, tool and child-run
activity, outcomes, plans, queue changes and questions. Status says what
phase a turn is in; tool blocks say what it did. An answer to a shared
question resolves that same question on all clients. See
[WebRTC](webrtc-spec.md) for transport and [plans](plan-spec.md) for approvals.

The words a run streams, the finished text, the saved message and the turn's end
reach the page in the order the run made them: the engine sends them on one
queue, and the page draws the words it holds before it handles anything else.
Words that come after their reply is finished would show it twice.

In the day, the engine labels the stream, saved rows, current run, queued
messages and questions with their place. Chat may show other places;
an app's scripts receive only their own place's streams and rows. A question
names its place and the person can answer it from any page of their day.
Clear affects only that place's rows, not the shared summary or the running
turn; Stop stops the running turn wherever it stands.

### Tool calls on screen

Finished calls share one line; the call running now stands below it with its
output. In a chat the line reaches from one piece of the agent's words to the
next and names the tools used; in an app's own panel it takes the whole reply.
A failed call is counted on the line, each changed file keeps one row with its
name (its last change), and a call waiting for the person never folds. A Bash command that exits
non-zero is a failed call to the person, live and saved (exit 1 with nothing
printed is an answer, not a failure), and no fault of the run. One rule
decides, on the page: `ui/src/lib/toolFold.mts`. Live, a finished reply and
after a reload fold alike, so the rule reads only what a saved call has.

A call whose tool brought a card shows it under the call, outside the fold. The
card is kept on the call's result row (`ChatMsg::card`) and rides the call in the
history (`tools[].card`), so a reload draws it as it was said; the model's copy of
the row has none of it (`skill-spec.md` § A tool that brings a card).

### Message model

A row can carry user words, agent words, a tool observation or a system note.
Keep who spoke, who was addressed, the place and any pictures. Save words
between calls as well as the final reply. A hidden engine kickoff is not a
user message on screen; `SILENT` is not spoken text. Pictures ride the turn
that saw them; later model turns read a reference, not the pixels again.

### Runs

A turn can have more than one run, such as a plan and its execution. Bind
live events and saved agent rows by `run_id`; bind a person's send to its
saved row by `client_id`, never by the text. One run's outcome ends that
run, after its last block and message. On reload or missed events, the saved
rows win; an interrupted run does not leave calls looking live.

### Sources and pictures in answers

The model refers to numbered tool results. The session resolves those
numbers to sources, pictures or videos; an unknown number resolves to
nothing. Keep attachments with the session, not in the model's history.

### Message queue

Messages wait behind a busy table. In the same place, the default is to
join at the next step; `queue: after-turn` waits unless explicitly steered.
Steer takes an eligible message in now without ending the turn. A message
from another place waits for its own turn and cannot steer. An open
question is never cancelled by a new message or Steer. Edit or remove
individual queued messages at their own place; a restart keeps their place.

### Addressing an agent

A leading `@name` or `@@name` uses the longest matching id or alias; CJK
names need no space. It seats the agent if present and not already a member.
Save the words without the address prefix, with the recipient recorded.
An absent or unavailable addressee takes no turn.

### Suggestions

A skill or page may offer starters. Where the surface asks for a next-prompt
hint, it belongs to the finished run, is never saved and does not run tools.
Drop it when the conversation moves on.

## Session lifecycle and storage

A session is created explicitly or on first use, runs, goes idle and can be
resumed or deleted. Deletion stops its running work. A run's
session a person types in keeps its id and thread and becomes their chat.
Kept sessions live under one global sessions directory, not one per project.
See [storage](storage-spec.md) for metadata, messages, grants and attachments.

### A run's session, once a person types there

- About ten places read who answers a turn and with what (the chat door, the
  seat, the mission's frame, the preset, the model picker, the prompt export,
  the page's row, restart, the composer). One decides: `session_spec::hands`.
- It changes the session's record (`typed_over_run_of`, Ling first at the
  table), so all of them see an ordinary chat of the person's: her full tools,
  their approval mode, the thread read as it stands, nothing sent elsewhere.
- What a line typed in each kind of session is:

| Session | A line the person types |
|:---|:---|
| A mission's | Ling's, whichever agent ran it. While the mission runs the line waits for its end; it never joins the run. |
| A delegated run's, over | Ling's. When the caller goes on with it (`agent_run` with `session_id`) it is the run's again: its agent, its tools, its grants, the caller asked. |
| A delegated run's, still going | Part of the run, on the run's tools. A run is over when its turn, tasks and subagents have ended and none waits. |
| An app's | As before: its place and its declared cast. |

The run's grants and the person's never mix: the ones not in use are kept
aside in `permission.json` ([storage](storage-spec.md)). A line never reaches
an `internal` agent because a page names it. The page's row says `run: true`
until the person types there; the page never reopens such a session by itself
(`ui/src/lib/reopenChat.mts`). A spoken talk opened on an untouched run's
session does not take it over yet. Lock:
`lock_tests::whose_hands_a_session_is_in_is_decided_once`.

### Whose a session is

A session belongs to one account, as all data does (product-spec principle
9). One made for a person is theirs. One made for this Mac's own use (the
page, the CLI, a mission, a delegated run, the day, an app's chat) is the
account this Mac was signed in to when it was made; sessions from before
this was kept are the home account's. This Mac's use lists, opens, searches,
continues and deletes only the sessions of the account it stands as now, and
has a day of its own per account: after a switch the other account's chats
are not shown, and switching back finds them as they were. Nothing is moved,
merged or deleted by a switch; a run under way finishes in its own session.
One rule decides it, `server::day_session::may_enter`
([permission spec](permission-spec.md#a-paired-devices-standing-follows-its-account)).

A turn's policy is its session's person's. A typed turn takes its sender's;
a turn nobody typed — a task end, a delivered agent message, her turn told in
a session, a restart's continue turn, a plan run, a light reply — takes the
policy of whoever's session it runs in (`chat::policy::session_turn`): the
owner's in the owner's own sessions, and in another person's that person's,
with their level and limit, as their typed turn would.

### Old Claude sessions

Old Claude Agent SDK sessions take no turns. Continue in Linggen starts a
new native coding session with a carryover summary and leaves the record alone.

## Implementation status

- **Built (source read):** preset rows and the work tag in `session_spec`;
  place entry/exit in `engine/turn_place`; daily routing and person checks in
  `server/day_session`; shared replay and compaction in `server/chat/thread`
  and `compact_rows`; run ids, queue and place-aware events in `run_scope`,
  `server/chat/handler` and `server/ui_events/place`.
- **Built (system-tested, `tests/system/place_tools.rs`):** the app's tools
  beside Ling's, every narrow row of the table above, the grants, and home
  whole again after a finished, failed or stopped turn.
- **Built (system-tested, `tests/system/welcome.rs`):** the first open's
  welcome — greeted once, its guide fetch asks nothing, an existing home is
  never welcomed, a line no model could answer leaves it.
- **Not built:** memory for Yinyue in every place.
- **Built (system-tested, `tests/system/live_talk.rs`):** what a game or a
  lesson says in play is kept from the nightly scan by the app's
  [`memory-scan: false`](skill-spec.md#memory-scan), and in a live talk there
  a look writes memory only under her voice's open `remember` ask. A typed
  turn and the after-class turn are not looks: there the app's own text must
  still tell practice from a fact.
- **Not checked:** all restart and rollover edge cases, nightly scan
  eligibility, and end-to-end delivery across surfaces.
