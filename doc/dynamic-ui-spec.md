---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Dynamic UI

A screen is a document. The app draws it, the data layer fills its numbers, and Yinyue rearranges it within a schema that says what may move. Every time it moves, her thread says so. Apple shows one screen to everyone; ours is composed for the person, who can always see who composed it and why, and put it back.

It lives in the phone app. Health's Highlights is the one composed screen today; every other screen lists its sections, all fixed. The phone-side manual is `linggen-mobile/doc/yinyue.md` (The screens, and what she may arrange); Health's own cards are in the skill's `health/doc/design.md`.

## Rules

1. **The screen is a document, drawn.** Sections in order, each with a kind and a payload. A kind the renderer cannot draw is refused whole, before it reaches the screen.
2. **The schema says what may move.** Each section is `fixed` or `adjustable`. A fixed one is composed by rules from the data, and nobody rearranges it: a warning, a brief, a finding. An adjustable one carries a catalog of what it could show today and the hands it takes. The renderer, the rules, Yinyue and the Mac read the same schema.
3. **Values are the data layer's.** She chooses catalog entries by id and never supplies a number, a label or a chart. A document that names what the catalog does not hold is refused. This is what makes a model-arranged screen safe to show.
4. **The person's hand beats hers.** A pin holds, a hide holds, a choice made today holds today. Her arrangement is refused where it would cross one. The person's actions are never gated; hers are.
5. **She moves on signals, not on a clock**: the first read of the data, a night's examination, a goal or a correction, a question the person asked.
6. **She tells them once, in her thread.** One line, at most one per screen a day, never on the view: what is on top now, in their terms, why, and that they can ask for it another way. A recomposition that changed nothing they would see says nothing, and so does the person's own hand.
7. **Undo is one tap, and it pins.** Every document records the one it replaced. For a week, Undo puts that one back and pins its cards for four weeks, so the same move is not proposed again.
8. **The Mac shows the same document.** It draws the phone's file, never recomputes a value, and a card dismissed there is dismissed on the phone.

## The document

One file per screen. It records when it was composed, by what signal, by the rules or by her, why in the person's terms, and the document before it. An adjustable section adds its catalog, what it draws now, who chose that, and the person's hands (pinned, hidden, asked). The contract she reads leaves the values out.

Health's Focus is such a section: at most four cards — what the person pinned or chose, then what they asked about in the last week, then the rules' pick.

## The composed screen

Highlights is a message centre she keeps: a whole screen written as one ordered list, from candidates.

- **Candidates.** Every card Health can draw today is one: a finding, a chart, today's plan, the checklist, a nutrition line, the Sunday letter, the doctor page. Each says whether it is a warning and whether it may be dismissed.
- **The rules write the default**, the page with no model at all: the brief, then warnings, then what earns a place today. Six cards at most, under two screens.
- **On a signal she may rewrite it**: an ordered list of candidate ids and a why.
- **The screen validates.** Nothing outside the candidates, no warning removed, dismissals kept, the cap held. The brief and the warnings stay first whatever order she gave. A refused document leaves the page as it stood, and she is told why.
- **A dismissed card is gone for that fact.** The next candidate takes its place; the card returns only on a new fact. A warning cannot be dismissed. The swipe that dismisses is the one exception to the no-swipe law of 2026-08-04 (settled 2026-09-10).

## The registry and the door

Every screen declares its sections and the pages below them, with a line about each. The shell folds them into one registry of routes — `health`, `health/everything`, `health/plan` — and one door opens any of them: a notification tap, a link on a tool chip, her `open_screen`. So nothing listed can fail to open, and nothing unlisted can be opened by name.

## Yinyue's hands

| Tool | Does |
| --- | --- |
| `screens` | Every route, with a line each, and each screen's buttons |
| `open_screen {route}` | Opens one |
| `screen_layout {route}` | The screen's document under its schema, without values. A screen with nothing adjustable answers with its fixed sections, so she can describe what the person sees |
| `screen_arrange {route, action, id, kind, why}` | One hand on an adjustable section: `select`, `pin`, `unpin`, `hide`, `unhide`, `kind`, `undo` when the person says so, `agent` for a choice of her own |
| `screen_compose {route, cards, why}` | Writes a composed screen whole |

## The line

When a signal recomposes the page, the data layer compares the two documents by card id: what is on top, what joined, what dropped off, and why. The rules' line is written down first and said later, so it depends neither on the chat being open nor on the cloud. She puts it in her own words when her model can be reached, and may take a turn of her own on top. It goes into her context too, so she knows the page moved. When she arranges a screen inside a turn, her reply is the line.

## What must never happen

- A number, label or chart authored by the model on a screen.
- A section moving under the reader. A routine recomposition waits behind an *Updated* chip; only the person's own hand shows at once.
- A screen changed with no line in the thread saying so.
- A fixed section rearranged by anyone.
- A hand the schema lists that no section takes.

A composed screen for DJ, CFO and Shifu: Decided 2026-09-10, not built.
