---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Logging Specification

A log must let a person, or an AI coding tool, find a fault without having been there. It says what happened, in order, and little else.

## Where logs go

- **Files**: `~/.linggen/logs/linggen.{YYYY-MM-DD}`, one a day, kept 7 days. `[logging]` in the config sets `directory`, `retention_days` and `level`.
- **Standard output**: the same lines. The daemon's go to `~/.linggen/ling.log`.
- **The browser console**, for the web UI.

A line is plain text: time (UTC, to the second), level, source file and line, message and fields. A panic is logged with its place and backtrace, since a daemon's error output may go nowhere.

## Levels

- `DEBUG` — a developer's detail.
- `INFO` — a milestone of normal work: start, ready, stop, connect, restart. The default.
- `WARN` — something is retried, degraded or skipped, and work goes on.
- `ERROR` — something failed and stays failed.

The level is `[logging] level` when set, else `RUST_LOG`, else `INFO`. Changing it in Settings takes effect at once. Noisy libraries are held at `WARN` whatever the level.

## What to log

- Start, ready and shutdown; connecting, losing and regaining a peer, a provider or a device.
- A change of health, a restart, a fallback, and why.
- An error with its cause and the ids that find it (session, run, device, mission).

## Keep it quiet

A loop that polls or retries logs the change, not each round. Nothing throttles lines centrally, so each place that can repeat must hold itself back.
