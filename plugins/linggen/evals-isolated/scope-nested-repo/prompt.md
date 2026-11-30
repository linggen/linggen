---
description: A row the user files under a named project (a nested repo, not where the session stands) keeps that scope through the stamping hook, which adds cwd/root/session.
tags: [scope]
max_turns: 12
allowed_tools: [Skill]
append_system_prompt: |
  # MCP Server Instructions

  ## plugin:linggen:linggen
  Save facts about the person, never secrets.
  Save with no tier (episodic): the nightly dream promotes only what is about the person or how they work everywhere and will hold for months. Plans, prices, release decisions, go-aheads and progress stay episodic, even in the user's words. Only "remember this" or a stated standing rule goes straight to semantic or core, with user_directed:true. Unsure: episodic. Core: stable identity only (name, role, location, languages, family). replace_ids keeps the losers' tier; pass tier=episodic to move down.
  Before core or semantic, search the subject. Mark the user's words from=user. Merge your own rows atomically with memory_add + replace_ids, never add then delete. To replace or rewrite a user row, show its text and date and ask, then user_directed:true. Supersede old status in the same write. Cite recalled facts.
  For each background agent_run, including a follow-up, start a new background watcher at the returned /api/agent/wait WebSocket URL. Answer permission_request with agent_permit: allow_once, allow_session (path/folder for this session), or deny. Outward requests take allow_once or deny only; the deny floor cannot be granted. No reply in 10 minutes means deny. Read reply, followup, error and cannot_run from finished. If the watch ends first, call agent_status (op=session) once; if still running, start a new watch. Do not poll. Check pending and denied. Continue with session_id without widening grants.
  On a usage limit, read its reset time (cannot_run.resets_at), then pick a ready model from agent_status (op=models) or come back after it; never retry before.
  Browser tools control one visible Chrome tab; actions can prompt for per-site permission in Chrome. Read again after page changes. For memory upkeep use the dream, scan or solve runbook; memory_upkeep (op=dream_status) shows backlog and failures.
  The app tool uses what the person's apps do on this Mac, such as playing music: app op=list, then op=call. A private app stays closed until the owner opens it in Settings.
---

Remember this for the lingjing project (the lingjing repo in this workspace, not the workspace itself): every chapter title is exactly four Chinese characters.
