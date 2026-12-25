---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Perception — what every agent knows without being told

> **How to keep this spec**
> - It records WHAT an agent (Ling or Yinyue) perceives — no history, no code, no function signatures. When Yinyue speaks unprompted lives in `agent-spec.md` § Speaking unprompted.
> - Detail lives where it executes; point there, do not copy it.
> - A change in behaviour updates the matching line here in the same commit.
> - A claim you cannot find in the code does not belong here.

What Ling and Yinyue know about the world they live in without being told: what is
true here, what just changed, who did it. Engine:
`crates/linggen-engine/src/perception/`; phone: `lib/services/perception/`.

## 1. The parts

| | Answers | Costs | Lives |
|---|---|---|---|
| **Room** | Who is here, what is running | Every turn of a session holding `sense` | Built per request, never kept |
| **World** | What is true now | Every turn a person is in | Built when a turn starts, kept in the thread |
| **Doorbell** | Has anything happened | Every turn, three lines | Derived from the log |
| **Log** | What changed, who did it | Only when read | Files on the device |

State is small and current, so it rides every turn. History is large, so it never
rides a turn uninvited: an agent whose context fills with its own event stream
remembers your clicks and forgets you. The doorbell bridges them.

## 2. The world — what is true now

A `# World` block of live readings, built when a turn starts and kept in the thread
right after the turn's words, never in the system prompt, so the cached prefix holds
(`session.md` § Beside the turn). It says when it was read. A turn whose readings
equal the last block's keeps no new one.

Every line is a **reading**, measured now from the source the UI shows, never a
claim or suggestion. The one exception is the Mac's disk, read afresh, because
Shifu's scan can be days old.

**Who gets it.** Sessions a person is in, made by `user`, `skill` or `agent`,
whatever their tools. Not a mission, an external session, a `Task` child or a room
consumer.

**The Mac's block**, in order: this Mac's disk and paired devices; which Linggen page
is in front and since when (no other program is ever named); one line per app; the
phone's lines under its name and age (§ 6); the doorbell (§ 4).

**The Mac's own readings are its account's.** Its disk, its devices, the page in
front, presence and the coding tools' activity are told only to a reader whose data
is this Mac's account's (`permission-spec.md` § The Mac's host is its account's).
Another account's turn gets its own app lines, its own other device and its own
doorbell. A lock holds it (`server::host_lock`).

**Budget.** At most 1,600 characters. Over it, app lines go first (oldest reading
first), then the phone's lines as one group; the machine, the front line and the
doorbell stay. No line is cut.

**The phone's block** says the date and the days around it too: a model told no date
makes one up.

### One line per app, declared by the skill

The engine names no app. A skill declares a small JSON file in its folder and which
fields make its line (`skill-spec.md` § World line), and the engine renders
`notes-demo: notes 12 · pinned title Garden plan · 5m ago`. Values are copied as
text; the engine never compares, rounds or adds. A skill that wants "against the
usual" writes both numbers.

Limits: 6 fields; 48 characters a value; 160 a line; 8 app lines, the most recently
changed. A file over 16 KB, a path out of the skill's folder, or a reading older than
7 days gives no line. A bad declaration is logged once and ignored.

### The room — presence, work, tempo

A snapshot with no model in it, the `# Right now` block, put after the cached prefix
of each request for any session that holds `sense`. The `sense` tool returns the same
and is rarely needed: a call costs a whole round trip, so what a tool can answer
without seeing the model's output belongs in the prompt.

- **presence**: `typing` / `present_reading` / `away` (page hidden, or no input for
  2 minutes), with the ages of the last input and beat.
- **work**: other sessions' runs, active and today. **tempo**: the local time and part of day.

**The presence beat.** Every page that shows Linggen posts **only recency, focus and
typing**, every 4 s or so, never keystroke content; an app's page adds its `app`. Each
page load is its own surface (`engine/agent/presence.rs`). The person is **present if
any surface beating within 60 s shows recent activity**; a surface silent 5 minutes is
forgotten. A turn typed anywhere, the phone included, counts as a beat, but says
nothing of which page is in front.

**Busy elsewhere** sits beside the three states and never changes them:
- the Mac's own idle counter: any input in any program, with no keys and no program
  name. It tells away from the Mac from working in another program;
- the person's turns in coding tools over the last 30 minutes, time and host only,
  never the prompt (the plugin's recall hook says so).

Not told apart: the phone alone, and long quiet reading (over 2 minutes with no input).

## 3. The activity log — what changed

Append-only JSONL, one file per day, local; one record shape on both machines:

```json
{"at":"2026-08-07T11:06:14Z","by":"user","device":"iphone-15-pro","app":"dj",
 "verb":"delete","object":"三天三夜.mp3","detail":{"also_on_mac":true}}
```

`by` is the actor: `user`, `yinyue`, `ling` or `system`. `device` absent = the host
whose file it is. `object` is in the person's terms (a title, not a path).
`detail.seconds` is a duration, summed by totals. `verb` comes from a closed set: the
engine owns `pair`, `connect`, `disconnect`, `restart`, `used`, `fault` and `hold`;
every other is declared by the writing skill (`activity-verbs`) and refused at the
door otherwise.

**What counts:** a change to the world, not a glance at it: a song deleted, a
statement imported, a device paired, the route to the Mac lost. Not scrolling, opening
a tab, or play and pause (that is state; listening history would be DJ's feature).
Test: would anyone ever want it explained?

**Conditions vs transitions.** "No Mac right now" is state (it stops a sync offer);
"lost the Mac at 11:03, back at 11:14" is a log entry. Both are needed.

**When the recorder stops.** A dead host cannot write a departure. A `restart` is
recorded at startup **only when the previous run left a device connected**; no row is
invented for the missing end.

### Stretches of use

One `used` record says how long a Linggen page was in front while the person was
active. It names the app, never what was on it; time in other programs is not
counted. A stretch ends when another page comes to front, after 5 minutes with no input,
or when nothing is heard for a minute (the Mac slept). Under a minute is dropped;
pieces are at most an hour. The open stretch is saved every 30 s, and the next start
closes it where last saved. The usage digest takes from here a day's bucket of time
per app, never a record.

### Where it lives, how long

- Mac: `~/.linggen/activity/` for the home account; every other account keeps its own
  log in its own place (`storage-spec.md` § Accounts). What the Mac records itself is the
  signed-in account's; a phone's arrival is the phone's account's. Files, not a
  database, until a question needs joins or ranked search.
- Kept **400 days** on the Mac, **three days** on the phone (per account there too).
- Designed, not built: clearing the log from Settings, and a monthly rollup.
- **Never memory.** No entry is copied into memory; the dream may read the
  log as evidence and write the *pattern*, never the event.

### Reading it

`recent_activity` (and `GET /api/activity` for a page) is the one door. Filters: time
span, `app`, `verb`, `text`, `limit` (20 by default, 200 at most, 16 KB of rows);
`totals: true` counts and sums per app and verb (the model reads a total, never adds).
Filters and totals cover this machine's log; a plain call also carries the other
device's latest lines.

### Who writes it

The engine records what it owns (devices, stretches, faults, holds). Everything else is the
app's own act: the phone's services write directly; anything on the Mac posts
`POST /api/activity` as its skill. An app's own history (the Media pane's backup log)
stays its own, and posts one line here.

## 4. The doorbell

Three lines in the world block, derived from the log:

```
6 things happened since you last looked
most recent: you deleted 三天三夜 · 3m ago
call recent_activity to see more
```

The whole always-on cost of history. The third line names the door, and only to a
session that holds it. "Since you last looked" is per session; with no reader it is
left out rather than guessed. It shows changes, not durations, of the last three
days only. A turn that hands her a mission fault leaves out the `most recent` line when
that is the fault itself.

## 5. Conditions — what may be worth raising

Perception notices; it does not speak. Whether and when Yinyue raises a condition is
decided in [agent-spec.md § Speaking unprompted](agent-spec.md#speaking-unprompted).
Perception gives her better things to consider, not permission to interrupt more.

A **condition** declares what it watches, its **level** (an integer; higher is worse) and,
required, its **remedy**: the offers the person may tap, or none with the reason.

- `storage-filling` on the Mac: room for two days or less at the last two weeks' rate
  (2 days → 1, 1 day → 2, none → 3). The phone's `storage` is the same question there, and
  goes by free space too.
- `old-plugin` on the Mac: a host that called a retired Linggen door in the last two
  days; the remedy is that host's update command.

Each is a licence to interrupt, so the next is added only after living with these.
**Trends**: a condition about slope needs yesterday, so the machine keeps one free-space
sample a day, 14 days on the Mac and 30 on the phone.

**Rules, each earned:**

1. **Said once.** Raised again only when materially worse, or when it went away (absent
   for a day of readings) and came back. Time passing is no reason.
2. **Never dropped.** A problem not yet said is due at every moment her gates allow. The
   record starts when a line is **published**, never when she is merely asked; silence, a
   failed run or no page defers, not dismisses. She chooses when and in what words,
   never whether; only news may be judged out.
3. **Every noticing carries what can be done, or why nothing can.** A problem nothing
   here can fix is still said, with the reason and where to act.
4. **No false promise.** What a turn can do is told to it as a fact of that turn: a quiet
   glance speaks and offers; it never acts, sends, or hands to another agent, so she
   cannot say "I've asked Ling" from it.

**Where it is told.** Only where her line is drawn: on the Mac, with Linggen's main page
in front (an app's page draws none of it); on the phone, with the app in the foreground. Notices of Ling's work are different: told only while the person is away
(`agent-spec.md` § Herald).

**One record per problem, kept by the device it is about** (`perception::told`,
`TellLedger` on the phone): the one place that decides "already told". She is shown
where each stands: `not told yet`, `worse than when told 2d ago`, `already told 3h ago,
no worse since`. The mark is the mechanism, not a sentence asking her not to repeat
herself. The answer lives there too: `not_now` quiets a problem 7 days unless it
worsens; `declined` until it is worse; `done` and `failed` quiet nothing. News waved off
is quiet 6 hours.

### Offers and the tap

An **offer** is a declared tool to run or a place to open. A skill declares offers per
problem key (`skill-spec.md`); the engine names no app. She words the line and each
label; no sentence the person reads comes from code, but for the page's own "Open <app>".

- **Her words and the buttons are kept apart**: the offers sit beside the row's text,
  written by her row's one writer (`structure_lock_tests.rs`), and no surface shows a marker.
- **The bubble** carries the buttons and "Not now". A problem whose offers she labelled
  none of is put off on the phone; on the Mac it is said without buttons.
- **A chat row** on the Mac shows only the places to open: a tool must not run from a row
  read days later. A tap there opens, records nothing and starts no turn. The phone's view of a
  Mac session draws none.
- **The tap is the person's button.** A tool above `read` asks once more. The answer is
  kept on the record, and she says what came of it from the facts, in a turn that cannot act.

**On an app moment** (agent-spec § App moments) an app may name one of its own offer keys:
its own declarations only, places only, never a tool. **The way there is not left to her**
(Hanli 2026-12-24: 「其他消息如果有app的, 也给一个链接」): a moment that names none, from an
app with a page, offers that page, unless it is told in the app's own chat; and a line
she labelled nothing on still opens it. A moment is no condition: no problem, no "Not
now", no record. On the phone her wake carries a page the same way.

## 6. Two machines, one view

Each host writes its own log and computes its own state; nothing is synced; merging
happens at read time. Each publishes what it measured **about itself** on a retained
`perception` topic and shows the other's with its age. Published, not requested, because
iOS suspends the app within seconds. A host never repeats the other's lines, nor its own
doorbell count. An unreachable host contributes nothing: its absence is a state line,
its departure a log entry.

- **What crosses**: its own readings, its latest event, and its last 12 events, which only
  `recent_activity` shows. The Mac looks once a minute and sends only a change, or to a
  newly arrived device; the phone fetches the kept value on connect.
- **Problems cross with their record.** The phone publishes its `problems`, each with
  where it stands; the Mac raises one only when not told or worse, and publishes back that it
  said so, which the phone files. No `problems` field (an older build) is unknown, never "none".
- **What crosses is cleaned by the reader**: count, length and control characters are
  bounded again, since the wire is not this machine's door.
- Designed, not built: a copy of the other's finished days, whole and read-only, so that a
  question about a span reads both.

## 7. Nothing leaves the device

The log is local, always. Product analytics is a separate system (names only); perception
adds nothing to it but the time buckets of § 3. The world block leaves only inside the
prompt of the model the person already chose; the engine logs none of its content. What
crosses (§ 6) goes between the person's own devices.

## Open / next

- **Noticing a crossing while nobody is there**: the Mac looks at conditions on her ambient
  glance, the phone when the app comes to front. Right for a companion, wrong the day a
  condition must act rather than speak.
