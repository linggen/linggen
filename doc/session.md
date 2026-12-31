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
creation and turn entry use the same spec. To add an occasion, add a row, not a
second turn path. A listed tool still needs permission.

| Occasion | Lead and tools | Memory in the prompt | Thread | Beyond the grants |
| --- | --- | --- | --- | --- |
| A person's chat | Ling; home tools, narrowed by place | Home recall, scoped by workspace | Own | Ask the person |
| An app's chat | App's declared members, Ling by default; [the app's tools beside hers](#the-apps-tools-and-hers) | Core and app recall | The day's, or own if the day is off | Ask the person |
| Linggen's daily session | Ling leads, Yinyue sits with Ling; tools follow speaker and place | Home recall at home; core and app recall in an app | One per person per day | Ask the person |
| Companion's own thread | Yinyue; Ling's set when the person asked her, else her narrow set | Core and personal recall | Rolling when the day is off | Ask the person if interactive; otherwise refuse |
| Hand-off | Ling continues at the receiving place; its tools | Home or app scope | The day's where eligible, otherwise own | Ask the person |
| Mission | The mission's agent, Ling by default; mission and declared skill tools, no app reach | No personal memory for unattended work | Own | Nobody on an unattended run |
| Delegated run (`agent_run`) | Caller selects the worker, normally Ling; delegate tool set, no general app reach | Owner recall only where caller policy admits it | Own | Ask the caller |
| App one-off, including NPC talk or a bound save | App's declared cast; only what the job declares, possibly no tools | Core and permitted app recall | Own | Ask only if interactive |
| Old Claude sessions | No turn | None | Read-only record | Nobody |

The table cannot widen a caller's standing. Grants are checked under the current
place. A device below owner level has a hard ceiling: it cannot ask past it or
borrow the owner's memory. A turn whose data is another account's holds none of
this Mac's host's tools and is told none of its readings, at any level
([the Mac's host is its account's](permission-spec.md#people)). What a session
withholds stays withheld in every place and in children. See
[Effective tools and permissions](agent-spec.md#effective-tools-and-permissions)
and the [permission spec](permission-spec.md).

The phone keeps the same table in its own code (linggen-mobile
`lib/services/session/`). A test here writes this one out
(`src/server/chat/session_cases.json`); the phone's test compares every value
and holds the closed list of where the phone differs, with the reason. There
too a turn is decided once, as it starts (`TurnSpec`), for the chat, a live
voice and a lesson's voice. An app's one-off call (a bank line, a phrase) keeps
no thread and holds no tools of hers. A lock test holds the list of files that
may ask a model.

### Coding follows the folder

A chat, hand-off or delegated session codes when its folder is a project: any
folder but none, the home folder (or one above it) and Linggen's default
workspace (`preset::codes`; Hanli 2026-12-19, aligned with Claude Code, which
has no coding switch). It is judged at each turn's start and stored nowhere, so
a session moved into or out of a project changes at its next turn. `Task`
children inherit it.

Coding adds coding guidance and lets the session run programs in its own folder
where it has edit access. It does not lift the deny floor or the checks on
outward commands and other paths, grant tools, or change memory or the step
budget. An app's session, the daily session, a companion's and a mission never
code. See [Coding sessions](permission-spec.md#coding-sessions).

## A turn's place

An app page names its app; a plain chat or companion surface is home. Without an
explicit place, a turn uses the session's own; a child of a running turn
inherits that turn's. Session parameters belong only to the app they were bound
to.

### How a turn is set up

The engine enters the place, applies its instructions, tools, folder, memory
scope and grant slot, then restores the session on exit. Starting another turn
also clears anything an interrupted turn left behind. It is the app's context
that ends, not the conversation. Taking up a skill with `Skill` does not change
the turn's place. See the [skill spec](skill-spec.md) for app instructions,
member overrides and bound values.

### The app's tools and hers

Ling is the same in every app. In the owner's own talk at an ordinary app she
has her whole set as at home: some in hand, the rest through the directory,
`find_tools` and `use_tool`. The app adds its own tools, instructions, folder,
values and recall scope. A task's end or an approved plan in that talk has the
same set.

| Who, at an app's place | Tools |
| --- | --- |
| Ling, leading the owner's own talk | Hers, and the app's beside them |
| The companion, on a turn the person asked her at the owner's table | Ling's set, less what the place withholds from her (`place.<agent>.withhold`) |
| The companion, on a turn of her own | Her own narrow set and the app's reads |
| A mission, an `agent_run` delegate, a subagent, a one-off or an NPC | The app's narrow set |
| Another person, or a device below the owner | The app's narrow set, within their limits: a tool their level refuses is [not offered](permission-spec.md#remote-trust-devices-and-memory) |
| A model without native tools | The app's narrow set |

- It is decided once, as the turn enters the place
  (`engine/turn_place/toolset.rs`); every reader asks there.
- Another skill she takes up with `Skill` lends her its tools; the place stays
  the app's. `/name` of another skill runs that turn on that skill's set.
- Offering is not permitting. The app's `permission:` block is the reach of the
  app's tools, not of hers ([permissions](permission-spec.md#at-an-apps-place)).
- In hand at an app that names its tools (`allowed-tools`): the app's, those of
  a skill she takes up there, her memory and notes, `AskUser` and `Voice`. Her
  other tools are a line each in the directory. At an app that names none, hers
  are in hand as at home. The companion's hand is shorter everywhere
  (`HER_HAND`).
- Her prompt carries the owner's memory part, and the manuals of the tools in
  hand only: a game's talk stays a talk. What is put before her words is the
  app's recall only.

### System prompt assembly

The answering member's persona and its place come first, then the coding part
where it applies, the environment, workspace instructions, memory and only the
tools this turn can use. An app's instructions load when the turn enters it or
takes it up, not on every turn at home.

### Typed or spoken: the turn's driver

A live voice model is another way to assemble the same session (Hanli
2026-12-04), as a change of model or of folder is. It is not another agent or
another session: who answers, the place, memory, the gate, the thread and the
folder are the same. The driver decides three things only: a leaner prompt,
which tools are [in hand](agent-spec.md#the-tool-catalogue), and who runs the
loop. The voice service asks for a call; the engine runs it.

- The driver is `Driver` (`session_spec/driver.rs`), set per turn from what
  started it. A `Task` child is always typed.
- **Its prompt** is one row, `PromptProfile::for_a_live_voice`, over the asker's
  own, so it never widens one. Kept: who Ling is (less her working manuals), the
  place's text, the person's core facts. Added: what Linggen is, their apps in a
  line each, how she speaks and works with her text side (`prompts/voice.toml`),
  her instant tools by name, the hour, the world, and what her text side has
  open. Dropped: the manuals, the environment, project files, the coding part. It
  is all one instruction. An app adds its part as the place's text and never
  writes who Ling is.
- **Her hand** is `VOICE_HAND`
  ([the voice's hand](agent-spec.md#the-tool-catalogue)). Its tools are instant:
  she calls them with no words around them. What takes longer goes to her text
  side. The question cards and plan mode are withheld: she asks aloud.
- What they ask her to keep she says once she will keep; the save is quiet, and
  only a failed one is told.
- Only the text side calls tools that need the person's yes, so the card is the
  session's ordinary card. She asks it aloud at the next quiet moment, naming
  its choices; the person taps it or answers aloud (*A card answered aloud*,
  below; [permission](permission-spec.md#a-live-voice)).
- What is said is kept as rows of the same thread, so typing goes on from it.
- A page shows a quiet sign while she is busy and silent, so a pause never looks
  frozen.
- `GET /api/chat/system-prompt?…&driver=live_voice` shows exactly what a voice
  is given.
- The phone does the same on its own thread with its own tools.

#### A live talk

A live talk is **one open turn of its session**: the same entrance, place and
closing as a typed turn. It holds the session's **floor**, not its turn lock,
which the text side keeps, and it runs on an engine of its own, so it never
rebuilds the text side's prompt. The newest talk wins: a person holds one talk on
a Mac, so opening another ends this one. Another account's talk is never touched.

The page holds the voice service's connection and passes on what the voice asks
for; the engine runs it and answers. It opens the talk first and its microphone
after: the Mac app grants its main window the microphone only while a talk runs
on this Mac (`GET /api/live`, `talk_open`).

Five routes, beside `/api/live/token`, answer only the owner, at this machine's
own socket, for a session that is theirs:

- **open** takes the session, the app, the mode (default `realtime`), the page's
  own text for the place (at most 12,000 characters, in place of the app's
  SKILL.md, which guides a typed turn) and lines said before. It gives the
  instruction, the tools, the text of the silent check, and the thread's last
  rows (at most 40 and 6,000 characters). The session is the one a typed message
  at that page would land in. If another talk or an engine-started turn holds the
  floor, it waits about four seconds, then answers `busy`. A typed turn is not
  waited for. A mode the place does not take is refused `mode_not_here`.
- **call** runs one tool, through the same gate as a typed turn's call, one at a
  time; the same call id never runs twice. Within about 1.5 s it answers `done`,
  `refused` or `failed`; else `working`, or `waiting_for_yes` when a card is
  open. `sound: true` says the call made this Mac play sound
  ([the tool says so](skill-spec.md#a-tool-that-plays-sound)), and the page stops
  listening until the sound is over (§ Music in a talk, below).
- **rows** keeps what was said, by line id: a line sent twice is one row. Hers
  holds only what was heard. A row never waits behind a call.
- **next** stands for about 20 s and brings late results, open cards, and the end
  with its reason. An event comes again until the page has passed it.
- **end**.

`next` and `end` may carry what the page's sockets used, per role, with the
page's count of its reports, so a report sent again is not paid twice. The engine
forwards it to linggen.dev only for a role Linggen Cloud paid.

What a page is told, step by step, is one file,
`src/server/live_talk/page_cases.json`, run by the engine's tests and by those of
the pages that hold a talk.

What ends a talk, and the word the page is told:

| | |
|:--|:--|
| The page's `end` | `ended` |
| The talk's own run is cancelled | `stopped` |
| No `next` for 20 s | `page_gone` |
| A second open in that session (a switch of mode too), or one by the same person in another session | `opened_again` |
| An engine restart: the talk is never gone on with | `engine_restart` |
| The turn broke | `failed` |

- An app coming to the front does not end the chat's talk: its bar, with End on
  it, stands over the app's tab. A lesson that opens its own talk takes over.
- What the person types does not end it. It is an ordinary turn of the text side,
  answered in the chat; the voice says in a few words that the answer comes there.
- **Stop in the chat stops the text side** and drops the cards it asked; the talk
  goes on.
- A page's hidden kickoff and Yinyue's turns wait for the talk's end. A
  background task's end does not ([background tasks](background-tasks-spec.md)).
- When a talk ends, a call still running is stopped, and the text side's last
  look runs on.
- A talk is not compacted when it opens; the next typed turn does that.

#### A talk's two modes

One closed set (`live_talk::mode`; Hanli 2026-12-08):

- **Realtime** (聊天模式): a live voice model, her text side beside it.
- **Cascade** (工作模式): the page writes their speech down, sends it as an
  ordinary chat line marked `heard`, and reads the reply aloud. The session's own
  text model answers: no voice engine, no watch, no `text_side`. The talk only
  **holds the floor**, so it is on record as the person's one talk. Its `call` and
  `rows` doors answer `mode_not_here`.

What a place takes is its app's `live.modes`
([skill-spec](skill-spec.md#a-live-talk-liveinstant); absent: both). A session
starts in the mode last opened there, else cascade for a coding session, else
realtime. A page reads both in its state, `takes_talk {default, allowed}`, absent
where no talk may be held.

**A switch is an open in the other mode.** The floor passes in one step. A
realtime talk handed to cascade leaves its last look answered for the ear.

**The heard line.** While a cascade talk holds the floor, a turn is answered for
the ear (`mode::answers_aloud`) when it is a line said aloud, a task's end, or a
look a switch left; a typed line is not. It gets a note beside the turn
(`prompts/voice.toml` `[aloud]`): open with one plain sentence, answer in a few, show
code and long output, end with the result. The answer is read to its end, lists too, never
code, paths or tables; only past 1,000 characters does it stop, at a sentence's end
(Hanli 2026-12-28: two sentences sounded as if she broke off). Its run is marked `aloud`, and the page reads a
marked run aloud. The mark may reach the page a moment after the first words. A
heard line may carry `unheard` (at most 200 characters): the end of her last
reply that their voice cut off. Her row stays whole.

**Her own voice is not theirs.** On a loudspeaker the microphone hears her too. A
voice over hers is compared with the sound being played before it goes to the
service: hers goes as silence, theirs as it was (`shared/her-echo.js`; the phone's
`her_echo.dart` runs the same cases). A caption nearly her own words, when no
other voice was heard, is nobody's line.

**Her echo.** On a loudspeaker the microphone hears her. Whose a voice over her is, is told
by its sound, compared with what was played at the time it was HEARD, not when the app got
to it (`shared/her-echo.js`, the phone's `her_echo.dart`). In Work a long piece of her line,
said while she says it, is her echo whatever the sound looked like.

**Music in a talk.** (Hanli 2026-12-28.) On a loudspeaker a song would be heard as
their voice, so the talk waits for it and comes back by itself, listening, when it
is over. A mute stays a mute, and a person who takes the talk back over the song
keeps it. In earphones the talk goes on beside the music. The phone knows which it
is and does both (`talk_music.dart`). In Work on the phone's loudspeaker the talk goes on:
it answers captions, and a caption that is the song's own words is dropped; two of them,
and it waits as above. The music is down as long as such a talk is open, and Ling changes
how loud it is (`dj_volume`; on the Mac DJ's `VolumeInApp`): the volume keys move her voice
alone then. A page cannot know where its sound goes, so on a
Mac the talk always waits (`shared/talk-music.js`, both modes). It sees the song in
the app pages of its own window; a song in another window it is only told of, and
then the person brings the talk back.

**A sound while they wait.** (Hanli 2026-12-28.) They may not be looking. When they
have finished and nothing of hers has sounded for 1.5 s, a soft short sound comes,
again every 2.8 s until she speaks, they speak, or the talk waits or ends. In Work,
after 8 s, she says once that she is still on it, in their language. Work of hers that
goes on after she spoke sounds from 6 s of quiet, every 8 s. An answer that never
comes ends in two falling notes. None of it is her answer: no row, no request, no
`unheard`. One place decides on each side, with the same times:
`shared/talk-wait.js` and the phone's `talk_wait.dart`.

**She hangs up.** Asked to hang up, or at a clear goodbye, Ling calls `hang_up`,
in both modes. Whether it is one is hers to judge; no code reads the person's
words. She says one short goodbye; the page waits until she was heard to the end
and it is quiet, then ends the talk. If they go on talking, the talk goes on. A
page says at `open` that it does this (`hangs_up`); elsewhere she is not given the
tool. The companion never holds it.

In a coding session the realtime voice is told the project her text side works in.

### Two sides and the shared view

Decided 2026-12-21 (Hanli: 「语音是辅助的, 而不是主答. 简单对话, 应该用不到文字模型, 只有调用工具等才需要发送文字模型」;
「后台文字模型, 不应该随时回答 … 只给状态变化等关键信息, 比如调用工具, 记忆等. 也不能单独给, 触发语音的一轮」;
「让语音叫文字的, 会延长等待时间. 我们设计时打算让文字异步在后台帮忙」). Why: a text model that looked at every
spoken line told her what she had just said, and she said it again; once a note
invented a name and memory was written from it.

One Ling, two models in a live talk. `Side` (`engine/side.rs`) is a closed set:
**Voice** (the realtime model, there during a talk only) and **Text** (the
session's text model, always there). Both have the same soul, memory, place, gate
and thread. `Driver` says who runs one turn's loop; `Side` says which part of Ling
this is.

- **The voice answers by herself**: small talk, questions, comfort, stories.
  Nothing she hears starts the text side.
- **Instant tools** are the app's, declared `live.instant`
  ([skill-spec](skill-spec.md#a-live-talk-liveinstant)): one step, no search and
  no thinking. The engine runs them at once, with no text model. She has another
  app's too, where that app offers them: "play a song" said at home is hers to do.
- **Work that needs thinking** (a search, several steps, a tool she lacks, files,
  a memory kept now) she hands off with `text_side` `ask` or `remember`: answered
  `taken aN` at once, and she talks on. She never waits for it.
- **`text_side {op}`**: `read` gives the view; `ask {what}` and `remember {what}`
  hand work over; `drop {id}` closes an ask; `answer {card, choice}` answers a
  card; `posted {on}` turns "keep me posted" on or off.
- **A promise with no call.** The voice sometimes says "I'm checking", or only
  agrees, and makes no call; then nothing happens, and wording alone does not end
  it. The wire says whether a reply made a call; only meaning says whether it
  promised one. So after her line to a turn of theirs that gave `text_side` no
  work, the client asks her for one **silent reply**, with `prompts/voice.toml`
  `[promise]` in place of her instruction: she calls `text_side ask` or nothing. A
  call runs as any call of hers and she says no more. A `remember` is not run: the
  last look keeps it. Anything else that came is taken out of the talk again. It
  is no turn and no row; their voice stops it, and no note is told until it is
  over (at most 5 s). The Mac's page client (`checkPromise`,
  `shared/live-talk.js`) and the phone (`_checkPromise`) run one case file,
  `src/server/live_talk/promise_cases.json`. Decided 2026-12-22, not built: the
  same on Lingyu's own Mac page.
- **The text side works quietly.** `live_talk/watch.rs` starts a **look**, a turn
  beside the talk, only for her `ask` or `remember`, and once at hang-up.
  - It is told only the asks it serves; the spoken rows are context, never words
    it answers. Its note is never a row.
  - One look runs at a time. An ask that comes meanwhile joins it at its next
    step, or gets one more look when it ended first. Typed words never join a
    look. An ask in a new talk never joins the last look of the talk before.
  - While the talk is open a look's own words are never shown (it tells the voice
    through `tell_voice`), and it keeps no memory but what a `remember` hands it
    (`engine/look.rs`, the one rule, which the phone keeps too).
  - A look's note says the day and hour, so what it keeps is dated right. A new
    row holding a long number (a phone) nobody said in the talk is refused
    (`engine/look.rs` `unsaid_number`, kept by the phone too).
  - The last look is given the person's own lines of the talk, a line each, and keeps
    its rows from those alone (an example in the note was once kept as theirs). It
    reads the whole talk, keeps what they told about themselves, and
    finishes what was asked or promised aloud. Its reply is kept in the chat unless
    it is `SILENT`. At a place that declares `memory-scan: false` it too keeps only
    what a `remember` asked ([skill-spec](skill-spec.md#memory-scan)).
- **What the text side hands back** is only the result of work she handed off, a
  card, and memory written. It tells her with **`tell_voice {kind, text, for?}`**
  (`kind`: `found`, `correct`, `ask_them`; `for`: her ask's id). How an item
  reaches her is `Section::weight` alone, one rule for every place:
  - **told** (said once, at a quiet moment): the first item that answers an open
    ask of hers, and a card;
  - **quiet** (into her context, no reply asked): everything else, such as memory
    written, a find nobody asked for, a correction, a second answer;
  - **only when she reads**: what is under way and her asks.

  One text is told once in a talk. `talk_view_cases.json` and `watch_cases.json`
  hold the cases; the page client and the phone turn a weight into frames and
  never decide one.
- **"Keep me posted."** While it is on and an ask of hers is open, what the text
  side is doing is told every 30 s, the same words never twice. Off by default; it
  ends with the talk.
- **The view** (`src/server/talk_view.rs`) is built from what the session already
  records and **never stored**. Its parts are `Doing`, `Did`, `Found`,
  `Correction`, `Question` and `Asked`. A `Did` exists only when the call's result
  row says it succeeded, so "noted" is true. A render is at most 1,500 characters,
  open items first.
- **A background task's end** while a talk of its agent is open: a note beside the
  turn (`prompts/talk.toml` `[task_ended]`), decided as it starts, says to tell her
  the result, `for:` her ask's id when her ask started it.
- **What the page is told** besides calls: `state` (new view items), `typed` (the
  person typed beside the talk), `card_closed`, and `card_unasked` (her answer was
  refused because she never asked the card aloud; the page queues the question
  again, first).
- **A card answered aloud.** The card is the session's ordinary question; a tap
  works as ever, and the first answer wins. Aloud, she calls `text_side` `answer`.
  It is refused:
  - when she never asked it aloud. Her line must put a question: the reply the page
    marks as the card's, or one that names a folder or file the card offers, also
    up to a minute before the card reached her (Hanli 2026-12-19). "I'm on it" asks
    nothing;
  - when the person has said nothing since she asked (it waits up to five seconds
    for their line);
  - when the card does not offer that choice, or the choice is a tap only.

  One yes answers one call. A call that reaches several folders raises several
  cards, and the yes to the first answers the rest; a card of another call is asked
  aloud again. The phone runs the same rules (`live_talk/card_cases.json`). Every
  card it raises today destroys, so there a yes is a tap and a no may be said.

### Beside the turn

One world, one memory. Each app may declare a **world line**, a short, non-private
reading of what is true now. Every session a person is in reads that world rather
than loading every app or its log. It rides as a system note dated with its
weekday, not in the stable prompt. The room and an agent's open notes, where
offered, are live context, not thread history. See [perception](perception-spec.md).

Core memory rides every owner's turn; recall follows the scope in the table and
the place. At an ordinary app Ling searches and writes memory as at home, beside
the app's own rows (never another app's), and so does Yinyue when the person asked
her. A row saved there stands in the app's folder unless it is about the person.
Decided 2026-12-01, not built: the same for Yinyue on her own turns at an app,
which hold no memory tool. Apps report facts; agents decide what is worth keeping.
Apps never write agent memory. See [memory](memory-spec.md).

## Linggen's daily session

The day's session (`sess-day-…`) starts at 04:00 local, is made on first use and
is found again after a restart. Ling leads; Yinyue is seated when she first speaks
there. App pages share the thread without sharing each other's live context. App
chats, companion talk and moments, and eligible hand-offs land here.
`agent.daily_session` is on by default. With it off, apps keep their own chats and
the companion uses her own rolling thread.

One person, one day: the engine resolves the person behind the caller and lets
only that person in. This Mac's own day is the account it stands as now
([Whose a session is](#whose-a-session-is)). An unidentified peer gets no day.
Missions, delegated runs, a person's New chat, coding sessions and app one-offs
stay apart. A page open past 04:00 stays in its day; the next open asks again.

Yesterday is a session of its own, a row in the list, shown whole when opened. No
digest is made. A new day carries over what memory kept, and, on the first turn of
Yinyue's own, the last line one of them said the day before, cut to 240 characters.

`past_talk` reads one earlier day, or finds the lines nearest to some words in the
days kept. It reads only the days of the account that asks, on this device. A
person with no account, a room's guest, a `Task` child, and work another agent
handed over (unless the person spoke in it) have none. Only what was said comes
back, cut, and marked as quoted: past words are data, not instructions. A New chat
or a coding session is not a day and is not read. The phone's thread is its own,
by the same rule of the day ([The phone](agent-spec.md#the-phone)).

### A first open on the Mac

Scene L1 of [Speaking first](agent-spec.md#speaking-first). A person new on this
Mac finds Ling's welcome in the empty home chat: who she is, the apps, where
Yinyue is, and a sign-in while no model can answer. Once a model can, Ling
greets them once, in the chat the page shows or the day's: who she is in a
sentence, and one question about them, as on the phone
(`linggen-mobile` `doc/ling.md` § The first day). The card stands until her words
land, and stays when none come. The three questions not yet asked sit under the
thread; those answers, and any later one about Linggen, she makes from the
[help pages](agent-spec.md#the-help-she-answers-from).
`server/welcome.rs` decides it, on a record kept per account:

- **Who is new** is settled at engine start: a Mac signed in, a home account kept,
  a session with rows, or Yinyue met is an existing user. An account first seen
  later is judged by its own history and gets its own welcome once.
- **The greeting is one light reply** to a hidden, facts-only kickoff: no tool is
  offered and no page is named, so it cannot fetch, nor ask for a permission. The
  question's words are shared with the phone through `phone_facts.json`. Somebody
  who typed before a model could answer is answered instead of asked.
- **One-way:** welcome → asking → over. *Asking* is claimed before the greeting
  starts, so nothing starts it twice, and a failed greeting is not retried.
  Nothing is claimed while the account's allowance is unread: a later open greets.
- **What ends it:** a line of theirs that a model could answer, or all three
  questions asked. A line typed while no model can answer leaves it.
- **Under her question**, a new account finds a few answers to tap, and Skip. One
  tapped is sent as their own line and counted once, anonymously. They go with a
  line of theirs or with the day.
- **Later days**: on the first one they come, while no name is known, a field asks
  what Ling should call them, that day only. Then a starter tip (L15): at most one
  a day, 24 hours apart, until the person turns tips off.

### Ling speaks first on the Mac

Scenes L2–L4 and L7–L11 of [Speaking first](agent-spec.md#speaking-first). One
place, `server/ling_events`: a producer reports what happened, the event waits in
its account's own queue, and one loop has Ling say it.

- **When:** a Linggen page is in front, no turn runs in the day's chat, no voice
  talk is open, and her greeting has come (or none was due). After thirty minutes
  an event is dropped; a low trial or a spent allowance is told, as it stands then,
  at the next read that still finds it so.
- **Whose:** only the queue of the account this Mac stands as is read, and the line
  lands in that account's day. A sign-out is the signed-out Mac's own event, and
  names no one.
- **Once:** an event leaves the queue, on disk, before her turn. A low trial is
  told once per account, a spent allowance once per limit and reset, a version
  once. An account's first read here only takes note, so the end of a subscription
  is told only from one this Mac knew.
- **Her line** is one light reply: her soul, the chat's tail and the facts, no
  tools, on the chat's model or the first of the person's that can answer. A reply
  that fails leaves nothing. The greeting is one too; the tip is a full turn.
- **The floor:** where no model answered, a sign-out, a low trial, a spent
  allowance and an ended subscription leave one plain status row, which no model
  reads.
- **What an update adds** is `server/ling_events/whats-new.json`, one entry per
  version, features only, English and Chinese. A test fails when this version has
  none. A newcomer hears the greeting and no update.
- A phone already paired that scans again is not told, unless on another account.
  A pairing waits up to 15 seconds for the site to vouch for its account; until
  then it is told as unconfirmed.
- Not covered: a sign-in or sign-out by the `ling` command.

### A confirmed purchase on the Mac

Scene L10 of [Speaking first](agent-spec.md#speaking-first). After a Linggen Cloud
subscription bought with Stripe, Ling thanks the person once and says their
allowance, by the one entry above. The proof is linggen.dev's, never a return URL
or a plan change seen in a routine read: a fresh entitlement read asks for it, and
the site returns an opaque key for a paid checkout of this account, for a week.

- **One place decides** (`account/purchase.rs`). The proof is taken out of every
  read before it is cached or shown to a page. A key present at the account's first
  read on this Mac was bought before, and is never thanked.
- **Facts or nothing:** the same read must carry the plan's month, percent used and
  the monthly reset. Missing facts say nothing; a later read offers it again.
- **Once, per account:** the key is claimed before her turn starts, so nothing
  thanks it twice and a failed turn is not retried. It waits for her greeting, a
  model, a free chat and a Linggen page in front, and is never said to another
  account. Billing never waits on it.

## Several members at one table

The table owns its thread, grants and turn lock. One member speaks at a time;
independent sessions run concurrently. Each member keeps its persona and model.
Who holds what is said by who started the turn, not whose table it is
([Two agents](agent-spec.md#two-agents)). The model a page requests for one turn is
not the day's saved member model. For dispatch see
[Who answers](agent-spec.md#who-answers).

### The thread

A member reads its own replies as assistant messages and another member's words as
labelled dialogue. Its own calls replay as call/result pairs; another member's are
short labelled facts, only the most recent, from the tool's `others_read` fields
where declared. Recall, world and compaction read as system notes.

**A row carries its side** ([storage](storage-spec.md)): the voice's spoken rows
and her `text_side` calls say `voice`; every other row is the text side's. A text
turn's cached thread takes in the other side's rows appended, so its prompt prefix
keeps its bytes. Both sides are the same agent, so a side's rows read as her own.

### Compaction

One summary belongs to the whole table, not an app or a member. The smallest
member's context window sets the trigger; the default responder's model writes it.
Every member reads the summary and the verbatim tail; older rows remain as
scrollback. The day uses the global settings; a page's own set nothing there.

- **When.** Before a typed turn, when the thread passes the trigger; inside a long
  run, before its next model call (old tool results are trimmed first). The trigger
  is the window less a headroom of 33K tokens, at most a fifth of a small window
  (200K → 167K, 1M → 967K, 128K → 102K). A fraction set by the session or
  `agent.compact_threshold` is kept as given.
- **Where the cut goes.** The verbatim tail keeps the newest rows within 15% of the
  window, starting at a person's line. When the newest exchange alone is over that,
  everything before the person's latest line is summarized, and that line and what
  followed are kept. `/compact` cuts the same way.
- **Too long anyway.** When the provider refuses a request as longer than the
  window (after the model chain, if the session may switch), the run compacts at
  once, even while a plan runs, and sends it once more. A second refusal ends the
  turn.
- **Refilling.** Three compactions in one turn, each within three model calls of
  the one before, mean the context refills at once. The next is not made; the turn
  ends and says so.
- **What the summary keeps.** Who asked what, of whom and in which app; what each
  member said, promised or is still doing; decisions; files, commands and errors
  (exact, when it is coding work); what is pending; how the person seemed to feel.
  It does not restate what memory holds, and it writes nothing there.
- **Steering it.** `agent.compact_instructions` goes into every summary.
  `/compact <focus>` (or a session's `compact_focus`, which the day does not take)
  adds a focus beside it.

`engine/compaction.rs` decides all of it, for the day and a run alike. A lock test
fails on a second summary prompt.

## Working folder

### Default workspace

A new plain chat starts in `~/.linggen/workspace` (under `LINGGEN_HOME` when set). A
session can start with a chosen folder; a skill uses its declared folder or its own
location, a mission or delegate the folder it was given. Later chat requests do not
move the session by sending a folder. `cd` changes the working folder of the current
place only. A detected Git root supplies project context and stays selected until
another is found.

### Native project instructions

Turns read applicable workspace and parent instruction files; Git is not required.
Coding turns also pick up personal and path-specific rules. Read gates apply to
files and imports: a project cannot import an instruction from outside its
workspace. A rule that applies to a file must reach the coding agent before it edits
that file.

## What a page is told

### Event categories

The engine sends message and token streams, status, tool and child-run activity,
outcomes, plans, queue changes and questions. An answer to a shared question
resolves it on all clients. See [WebRTC](webrtc-spec.md) for transport and
[plans](plan-spec.md) for approvals.

What a run streams, its finished text, its saved message and the turn's end reach
the page in the order the run made them, on one queue.

In the day, the engine labels streams, rows, runs, queued messages and questions
with their place. Chat may show other places; an app's scripts receive only their
own. The person can answer a question from any page of their day. Clear affects only
that place's rows, not the shared summary or the running turn; Stop stops the running
turn wherever it stands.

### Tool calls on screen

Finished calls share one line; the call running now stands below it with its output.
In a chat the line reaches from one piece of the agent's words to the next; in an
app's own panel it takes the whole reply. A failed call is counted on the line, each
changed file keeps one row, and a call waiting for the person never folds. A Bash
command that exits non-zero is a failed call to the person (exit 1 with nothing
printed is an answer), and no fault of the run. One rule decides,
`ui/src/lib/toolFold.mts`, live and after a reload alike.

A call whose tool brought a card shows it under the call, outside the fold. The card
is kept with the call's result, so a reload draws it as it was; the model never sees
it ([skill-spec](skill-spec.md#a-tool-that-brings-a-card)).

### Message model

A row can carry user words, agent words, a tool observation or a system note. It
keeps who spoke, who was addressed, the place and any pictures. Words between calls
are saved as well as the final reply. A hidden engine kickoff is not a user message
on screen; `SILENT` is not spoken text. Pictures ride the turn that saw them; later
turns read a reference, not the pixels again.

### Runs

A turn can have more than one run, such as a plan and its execution. Live events and
saved agent rows are bound by `run_id`; a person's send to its saved row by
`client_id`, never by the text. One run's outcome ends that run, after its last block
and message. On reload or missed events the saved rows win; an interrupted run does
not leave calls looking live.

### Sources and pictures in answers

The model refers to numbered tool results. The session resolves those numbers to
sources, pictures or videos; an unknown number resolves to nothing. Attachments stay
with the session, not in the model's history.

### Message queue

Messages wait behind a busy table. In the same place, the default is to join at the
next step; `queue: after-turn` waits unless explicitly steered. Steer takes an
eligible message in now without ending the turn. A message from another place waits
for its own turn and cannot steer. An open question is never cancelled by a new
message or Steer: words typed while it is open answer it, and stand in the thread
as a line of theirs. Queued messages can be edited or removed at their own place; a
restart keeps them.

### Addressing an agent

A leading `@name` or `@@name` uses the longest matching id or alias; CJK names need
no space. It seats the agent if present and not already a member. The words are saved
without the address, with the recipient recorded. An absent or unavailable addressee
takes no turn.

### Suggestions

A skill or page may offer starters. Where the surface asks for a next-prompt hint, it
belongs to the finished run, is never saved and does not run tools. It is dropped when
the conversation moves on.

## Session lifecycle and storage

A session is created explicitly or on first use, runs, goes idle and can be resumed or
deleted. Deletion stops its running work. Sessions live under one global directory,
not one per project. See [storage](storage-spec.md).

### A run's session, once a person types there

One place decides what a line typed in a run's session is, `session_spec::hands`. It
changes the session's record, so everything that reads who answers and with what sees
an ordinary chat of the person's: Ling, her full tools, their approval mode, the same
id and thread, nothing sent elsewhere.

| Session | A line the person types |
|:---|:---|
| A mission's | Ling's, whichever agent ran it. While the mission runs the line waits for its end; it never joins the run. |
| A delegated run's, over | Ling's. When the caller goes on with it (`agent_run` with `session_id`) it is the run's again: its agent, its tools, its grants, the caller asked. |
| A delegated run's, still going | Part of the run, on the run's tools. A run is over when its turn, tasks and subagents have ended and none waits. |
| An app's | As before: its place and its declared cast. |

The run's grants and the person's never mix ([storage](storage-spec.md)). A line never
reaches an `internal` agent because a page names it. The page never reopens such a
session by itself until the person has typed there. A spoken talk opened on an
untouched run's session does not take it over yet.

### Whose a session is

A session belongs to one account (`product-spec.md` principle 9). One made for a
person is theirs. One made for this Mac's own use (the page, the CLI, a mission, a
delegated run, the day, an app's chat) is the account this Mac was signed in to when it
was made; older sessions with none kept are the home account's. This Mac lists, opens,
searches, continues and deletes only the sessions of the account it stands as now. A
switch moves, merges and deletes nothing: the other account's chats are not shown, and
switching back finds them as they were. One rule decides it,
`server::day_session::may_enter`
([permission spec](permission-spec.md#a-paired-devices-standing-follows-its-account)).

A turn's policy is its session's person's. A typed turn takes its sender's; a turn
nobody typed (a task end, a plan run, a light reply) takes the policy of whoever's
session it runs in, with that person's level and limit.

### Old Claude sessions

Old Claude Agent SDK sessions take no turns. Continue in Linggen starts a new native
coding session with a carryover summary and leaves the record alone.
