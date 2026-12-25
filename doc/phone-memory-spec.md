---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Phone Memory

What Yinyue remembers on the phone, how it stays short, and how it meets the
Mac's memory when there is one. One logic for a phone-only user and a paired
one: the Mac, when present, is a better judge, not a different design.

## Rules

1. **Only Yinyue writes.** She is the app. DJ, CFO, Health and Shifu are her
   senses and hands; they expose facts through tools and the activity log, and
   she decides what is worth keeping. One writer, one voice.
2. **Two kinds of note.** A lasting fact an app acts on is tagged with that app
   and stays. A note of the person's own life has no app and is kept a year; after
   two weeks it leaves the prompt and is found when a question calls for it.
   What the apps do lives in the activity log (three days), never in memory.
3. **Note much, silently.** What to note is the engine's `NOTE_RULE`
   (`memory-spec.md` § "By day: what is noted"), said beside each typed turn. A note
   its Mac has made a fact of is said once, by the fact. Making facts on a phone
   with no Mac: decided 2026-12-23, not built.
4. **A Mac row changes from the phone only by the person's hand.** On the memory page, or
   by their tap on her card: asked in the chat to correct or forget something, she calls
   `memory_change`, and the tap makes it their act. By herself she never edits, promotes
   or deletes one, and never one on a Mac of another account.
5. **Every row names its person.** The Mac stamps the account from the pairing
   record; the phone never claims one.

## Tiers on the phone

- **About them** — the core tier: name, language, place, family, what they asked not
  to have brought up. A preference the Mac holds under no project reads here too.
- **App facts** — long-term rows, one block per app: `yinyue`, `dj`, `cfo`, `photos`,
  `shifu`, `health`. On the Mac an app's rows are those filed under its skill folder,
  so nothing new is invented.
- **Life facts from the Mac** — what the Mac knows of the person under no app's name.
  Kept to be found (§ Recall), never in the prompt.

All other rows ride in every prompt at home, About them first, then one block per app.
At an app the other apps' rows stay out.

## Recall

Hanli: 「问题是到时候能recall出来才对」. The Mac's rules are `memory-spec.md` § "It must
come back"; this is what they mean on the phone.

- **With the Mac**, what comes back by itself is the Mac's own judgement, within 1.5
  seconds: a reply never waits on memory. The phone names no score unless the person
  changed that setting on the Mac. At an app it asks for that app's rows only.
- **Without it**, the phone judges its life facts itself. It has no embeddings, so it
  goes by words, and a fact's keywords and uses join a question to it, across
  languages too. The bars are the Mac's, 0.5 and 0.7, on a scale of its own: a
  question that names a keyword or a use whole is over 0.5; words only shared count by
  how rare they are, and one alone never passes. A score chosen on the Mac does not
  apply here. At an app nothing comes unasked: its rows are in the prompt.
- **Her own search** has no bar, offline too, and says when no Mac answered.
- **A line shows its dates**: when it was told, and when it happened if that is
  another day.
- **One copy**: the uses and the empty words are the engine's files, and
  `recall_cases.json`, written by the engine's tests, holds the phone to the same
  bars and kinds of row.

## Cap

1000 rows. When an add would cross it, the ten oldest long-term rows go, oldest by last
touch, the phone's own before the Mac's copies (those return with the next pull). Core is
never evicted. For a phone-only user an evicted row is gone, the accepted price of a cap.
Notes of a life have their year and stand outside it, 5000 at most; so do life facts from
the Mac.

## The nightly pass

One judgement a night, on the model Yinyue uses, on the app's one background wake.
Housekeeping only: merge near-duplicates, lift a fact about the person into About them,
drop a row a newer one contradicts. A line the person edited is kept word for word, a
note of their life stays as told, and an answer that would empty the store is refused.

Then, if a Mac is reachable: push, reap, pull, in that order, so a note taken offline
reaches the Mac before the phone asks what it knows, and a delete made while the Mac was
away reaches it before the pull could undo it.

The rules of the pass ship inside the app, since a phone-only user has no Mac to serve
them. They are the Mac's dream without its short-term step: change one, change the other.

## With a Mac

**Up.** A note goes up as short-term and the Mac's dream decides whether it lasts. One
kept as core (who they are, or what they asked for) goes up as core. The store refuses
exact duplicates; near ones are the dream's job, never a search before every note. The Mac's
row id comes back and stays on the phone's copy.

**Down.** The pull brings what this account's phone can use: the core tier; preferences
under no project; long-term facts and preferences filed under a phone app; facts
about the person with no app; and the ids of rows still short-term, which tell "not judged
yet" from "dropped". Only facts and preferences come: built, fixed, learned and
decision rows are notes about work (a developer's phone once filled with them). An app's scope survives the dream, so "I like 90s Hong Kong
songs" comes back as a DJ fact.

**Who wins.** A phone row with a Mac id follows the Mac: replaced by its version, dropped
when it dropped it. A row without one is the phone's own until it lands. Nothing
vanishes in between: the phone keeps its copy until the Mac's answer replaces it. A pull that
failed in part changes nothing.

**Sync moments.** When the app or her chat opens, when the route to the Mac comes back, when
the account changes, after a turn she took a note in, and the nightly pass.

## Accounts

- On the Mac, the memory door stamps each row from the paired device's account, on
  every verb (`memory-spec.md` § Accounts). A signed-out phone writes under its device id;
  once it signs in, and the account is vouched for, those rows are re-stamped once.
- On the phone, memory is kept per person: one folder per signed-in account, and a
  `device` folder while nobody is. Rows, outbox, tombstones and the wall's copy live
  there. Only `device.md`, where she is running, is the phone's.
- Switching accounts switches what she remembers and what goes up. Sign-out leaves the
  account's folder on disk, out of her prompt, for when that person returns.
- The device folder is adopted once: the first account to sign in takes its rows and
  queued notes.
- A sync under way when the account changes stops: a note never goes up as somebody else's.

## The task wall

Hanli 2026-12-22: 「手机连不到mac上的记忆和任务墙，能同步过来吗？」 The phone of the Mac's
own account holds a copy of the whole wall (`memory-spec.md` § tasks) and can read it with
no Mac.

- **What is copied.** The open tasks (up to 1000 a status), the long-term rows to check, and what
  was done in the last seven days. The copy is replaced only by a whole answer.
- **What a person can do.** Answer a task that waits for them: their words become a dated
  line and the task goes back to todo. Close a task. Nothing else moves from the phone.
- **With no Mac** the change waits in the outbox and the card shows it done and on its way.
  It goes up before the next pull.
- **Changed on both sides.** The Mac's row wins for its text and its status; the person's
  line is always added. A task closed on the Mac stays closed, an active one active, and one
  that waits with a new question goes on waiting. If the task is gone or the Mac refuses,
  the words stay on the wall until the person dismisses them.
- **Never twice.** The phone writes down how many times the line was already there before it
  sends. After a lost answer it looks before it sends again.
- **Whose.** Every step checks that the account is still the one that asked. Only the Mac's
  own account is asked for a wall (`admin`, `permission-spec.md`).
- **An older Mac** with no such verb: one line says to update it.

The wall is never in Yinyue's prompt or in her rows.

## Settings → Memory

With a Mac the page has the Mac page's two parts, Memory and Task wall.

- **Memory, with this account's Mac in reach**: all of its memory, by tier, to search,
  edit and delete, beside the rows on this phone. Rows shown from the Mac are never written
  on the phone, never in Yinyue's prompt, and do not count to the cap.
- **Memory otherwise**: the rows this phone keeps, and one line that the rest is on the Mac.
- **A Mac of another account**: one line names this phone's account and says what to do. The
  Mac does not tell whose it is, so the line cannot either.

The phone's own rows are items, never raw text: About them, then a block per app, to edit
and delete. The Mac's copies sit in the same blocks, marked as such and read-only there.
What she promised to ask about stands here too, to move or drop. One line says the truth of the
link, and *Sync now* always answers in words (Hanli: the person must be able to sync from
here). The footer says how many rows she keeps and when they were last tidied.

A delete stays deleted: with the Mac away, a tombstone keeps the pull from bringing the row
back until the next sync removes it there, and a note still waiting to go up is withdrawn. A
fact goes with the notes under it. An edit is the person's voice: the pass keeps it word for
word and never merges over it; a row the Mac has too waits until the Mac has the new words.

**In the chat** (`memory_change`, typed or by voice): she does both the same way. Forgetting
always shows a card with the rows' own words, five at most, and is done by the tap. A row she
wrote herself is corrected at once; one in the person's voice, or the Mac's, takes the card.
What was forgotten is not told again in the talk, not noted again from it, and leaves the lock
screen. With the Mac away she says its copy goes when the two next meet.

Without a Mac this screen is her memory, not a memory browser: no search, no tiers to pick.

## Open

- The Mac's dream judges the home account's rows only (`memory-spec.md` § Accounts). A
  second person's rows land stamped and wait.
- Whether a phone-only user's About them should seed the Mac's core at first pairing.
  Today only what was noted as core does; the rest is judged like any note.
