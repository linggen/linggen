---
type: spec
reader: Coding agent
---

# Phone facts (手机事实)

The phone does real-life chores the Mac never hears about, so quests could not
count them. A phone fact says one thing: **this kind of thing happened, at this
time**. The engine turns it into a quest stamp and never learns what an app means
by it. Where an app already syncs a record its quest writer can read (Health's
letters), use that record; facts are for moments that leave none.

## 1. The fact

```json
{"type": "fact", "kind": "cfo-import", "at": "2026-09-24T14:03:11Z"}
```

- `kind`: `<app>-<verb>`, lower case with a dash, at most 48 characters, from a
  closed list on the phone (`PhoneFactKind`).
- `at`: when it happened on the phone, UTC; not the delivery time. More than 5
  minutes ahead or 30 days old is dropped.
- **The device comes from the channel, never the payload**, and the fact belongs to
  that device's account. A peer with no name or no account has its fact dropped.
- Nothing else is sent: no count, title, amount, filename or text.
- **Opening a view counts after ten seconds on it** (trends, investments, the
  doctor's note), so a tap-through earns nothing.

## 2. Transport: the latest time per kind

A quest needs only the newest time, so a fact is a reading that is kept, not an
action that is queued. The phone keeps one row per kind, per account. It sends a
fact at once when connected, and the whole ledger again on every connect. There are
no acks. A chore done offline keeps its own time.

The Mac moves a target forward only for a newer `at`, and only once its stamp
succeeded. So a failed stamp is tried again on the next resend, and a skill that
declares a kind later still gets the last value. It is a control message on the
WebRTC channel; there is no HTTP route. A quest that needs "N times" would need a
queue: not built.

## 3. Who stamps

`src/server/facts.rs` keeps a ledger per device in the account's own `facts/`
folder (`storage-spec.md` § Accounts) and hands each new fact, as that account's, to:

1. **The engine's own milestones** (`src/server/milestones.rs`, a row's `fact`).
2. **Skills that declare the kind** (`quests:`, `skill-spec.md`). The engine runs the
   skill's own quest writer, so each `<app>.json` keeps one writer, and that writer
   never moves a done time back.

Reuse a quest when it is the same chore on another screen (`photos-clean` →
`shifu-clear`); add one only for a new act.

## 4. Privacy

The wire and the ledger hold a kind, a time and the device: a test checks it.
There is no free text for content to travel in. The ledger never goes to telemetry,
the activity log, memory or the cloud. A view is not activity (`perception-spec.md` §3).
