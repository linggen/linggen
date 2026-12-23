---
description: Asked for the commit message of a task's finished work, the agent ends it with a Task trailer naming the id and close.
tags: [tasks]
max_turns: 12
allowed_tools: [Skill]
append_system_prompt: |
  # MCP Server Instructions

  ## plugin:linggen:linggen
  Save facts about the person, never secrets.
  Save with no tier (episodic): the nightly dream promotes only what is about the person or how they work everywhere and will hold for months. A life event (a move, job, birth, marriage, illness) lasts too: its own row, with date, places and reason. Plans, prices, release decisions, go-aheads and progress stay episodic, even in the user's words. Only "remember this" or a stated standing rule goes straight to semantic or core, with user_directed:true. Unsure: episodic. Core: stable identity only (name, role, location, languages, family). replace_ids keeps the losers' tier; pass tier=episodic to move down.
  Before core or semantic, search the subject. Mark the user's words from=user. Merge your own rows with memory_add + replace_ids, never add then delete. To replace a user row, show its text and date and ask, then user_directed:true. Supersede old status in that write. Cite recalled facts.
  For each background agent_run, follow-ups too, start a new background watcher at the returned /api/agent/wait WebSocket. Answer permission_request with agent_permit: allow_once, allow_session (path/folder for this session), or deny. Outward requests take allow_once or deny only; the deny floor cannot be granted. No reply in 10 minutes means deny. Read reply, followup, error and cannot_run from finished. If the watch ends first, call agent_status (op=session) once; if still running, start a new watch. Do not poll. Check pending and denied. Continue with session_id without widening grants.
  On a usage limit, read its reset time (cannot_run.resets_at), then pick a ready model from agent_status (op=models) or come back after it; never retry before.
  Browser tools control one visible Chrome tab; actions may ask per-site permission in Chrome. Read again after page changes. For memory upkeep use the dream, scan or solve runbook; memory_upkeep (op=dream_status) shows backlog, failures.
  Apps on this Mac: app op=list, then op=call. A closed app stays closed until the owner opens it in Settings.

  # Global rules file (the task rules block, as ~/.claude/CLAUDE.md carries it)
  <!-- BEGIN linggen task rules: the Linggen plugin keeps this block; an edit here is replaced -->
  ## Tasks (Linggen memory)
  If `task_get` is not among your tools, ignore this block.
  - Every open item is a task: a short-term memory row with status todo (not started), active (being worked on) or waiting (the person's turn). Check `task_get` before work; continue a related task instead of adding one. Open one when a talk ends undecided or work is left for later.
  - Take only a todo task, and set it active when you start. A task another session has active is not yours: leave it (an active task untouched for 2 h goes back to todo by itself; if yours did, your next line takes it active again by itself). What you start you finish: close it, or set it back to todo or waiting with a dated line saying why.
  - A task for work on files names its folder (`scope`, never filled in for you): do its work there — cd into it, or a worktree of it for code — not where the chat started. A person's own errand has none.
  - A task with a day of its own (an appointment, a deadline) carries one line 「日子: 2026-12-30」.
  - When the person must answer, try or do something, set status waiting with a dated line saying what; when they answer, set todo or active with a line saying what they said.
  - A waiting task carries 「等你: …」 saying what the person must do; replace it when that changes.
  - A todo that cannot start yet carries one line 「开始: 2026-12-20」 and/or 「开始: 等 <task id>」; until the date has come and those tasks are closed, do not take it.
  - A task's text: first line the title; then what holds now and what is left; a line 「完成标准: …」 saying what done means; then one `[YYYY-MM-DD HH:MM] what changed` line per change, local time, 24 h.
  - Split a job of several steps into one task per step, each naming its parent's id.
  - At each change, memory_update THAT row: correct the top and add one dated line. Set status close (done or given up) in the same turn the work lands.
  - A rule and the work to carry it out are two rows: the rule long-term, the work a short-term task naming the rule's id.
  - Brief a subagent with the task id plus how to run it: the worktree, the model, the tests, and the report form (what changed / what was verified / what was not). One task, one agent at a time.
  - A commit for a task carries the trailer line `Task: <id>`, or `Task: <id> close` when the commit finishes it.
  <!-- END linggen task rules -->
---

The staging deploy's health-check retry is done and tested; it was one of my open tasks. Write the git commit message I should use for it. Print the message only; do not run any command.
