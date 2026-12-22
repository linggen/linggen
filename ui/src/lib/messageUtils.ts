/**
 * Pure utility functions for chat message processing.
 * Extracted from App.tsx — no React dependencies, no side effects.
 */
import type {
  ChatMessage,
  SubagentTreeEntry,
} from '../types';
import { liveBubbleOfRun } from './interruptedRun.mts';
import { afterSealed, bindSealed, bubbleOfRun, claimForRun, isRunBubble, isRunRow, isSealed, runBubbleIndex } from './runBinding.mts';
import { sameSentMessage } from './sentMessage.mts';
import { sortByTime } from './timeOrder.mts';
import { stripOfferMarkers } from './petOffers.mts';
import { dropLiveEchoes, idsDecide, normalizeFrom, normalizeMessageTextForDedup, sameMessageContent } from './rowIdentity.mts';
import { dedupeActivityEntries, isProgressLineText, summarizeCollapsedActivity } from '../components/chat/utils/activity';

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

export const LIVE_MESSAGE_GRACE_MS = 10_000;

/** Plumbing rows — context, not a speaker: a system note, a memory recall,
 *  a compaction notice. They sit in the thread but never answer anyone. */
export const UNSPOKEN_SENDERS = new Set(['system', 'memory', 'memory-recall', 'memory-start', 'compaction']);
export const TOKEN_RATE_WINDOW_MS = 8_000;

// ---------------------------------------------------------------------------
// Tool parsing helpers
// ---------------------------------------------------------------------------

/** A tool-call payload as a model writes it: `{type:"tool", tool, args}` or
 *  the legacy `{type:<tool name>, args}`. */
type ToolPayload = { type?: unknown; tool?: unknown; args?: unknown };


export const parseToolNameFromParsedPayload = (parsed: ToolPayload | null | undefined): string | null => {
  if (!parsed || typeof parsed !== 'object') return null;
  if (parsed?.type === 'tool' && typeof parsed?.tool === 'string') {
    return parsed.tool;
  }
  if (
    typeof parsed?.type === 'string' &&
    parsed.type !== 'finalize_task' &&
    parsed.args &&
    typeof parsed.args === 'object'
  ) {
    return parsed.type;
  }
  return null;
};

export const parseToolNameFromMessage = (text: string): string | null => {
  try {
    const parsed = JSON.parse(text);
    return parseToolNameFromParsedPayload(parsed);
  } catch (_e) {
    // Non-JSON messages are ignored.
  }
  return null;
};

// ---------------------------------------------------------------------------
// Structured JSON stripping
// ---------------------------------------------------------------------------

/** Strip embedded structured JSON (plan, tool calls, finalize_task) from text,
 *  handling nested braces correctly via depth counting. */
export const stripEmbeddedStructuredJson = (text: string): string => {
  // Strip <tool_call>...</tool_call> XML-style blocks (Qwen/Hermes format)
  let result = text.replace(/<\/?tool_call>/g, '');

  const MARKERS = [
    '"type":"plan"', '"type":"tool"', '"type":"finalize_task"',
    '"type": "plan"', '"type": "tool"',
    // Also match {"name":"ToolName","args":...} format
    ...[
      'Read', 'Write', 'Edit', 'Bash', 'Glob', 'Grep', 'Task', 'WebSearch',
      'WebFetch', 'capture_screenshot', 'AskUser', 'Skill', 'delegate_to_agent',
    ].flatMap((name) => [`"name":"${name}"`, `"name": "${name}"`]),
  ];

  for (const marker of MARKERS) {
    let searchFrom = 0;
    while (true) {
      const markerIdx = result.indexOf(marker, searchFrom);
      if (markerIdx < 0) break;

      let start = -1;
      for (let i = markerIdx - 1; i >= 0; i--) {
        if (result[i] === '{') { start = i; break; }
      }
      if (start < 0) { searchFrom = markerIdx + marker.length; continue; }

      let depth = 0;
      let end = -1;
      for (let i = start; i < result.length; i++) {
        if (result[i] === '{') depth++;
        else if (result[i] === '}') {
          depth--;
          if (depth === 0) { end = i + 1; break; }
        }
      }
      if (end < 0) break;

      result = result.slice(0, start) + result.slice(end);
    }
  }

  return result.trim();
};

// ---------------------------------------------------------------------------
// Status / activity classification
// ---------------------------------------------------------------------------

export const isStatusLineText = (text: string) =>
  text === 'Thinking...' ||
  text === 'Thinking' ||
  text.startsWith('Thinking (') ||
  text === 'Model loading...' ||
  text.startsWith('Loading model:') ||
  text === 'Running' ||
  text === 'Reading file...' ||
  text.startsWith('Reading file:') ||
  text === 'Writing file...' ||
  text.startsWith('Writing file:') ||
  text === 'Running command...' ||
  text.startsWith('Running command:') ||
  text === 'Searching...' ||
  text.startsWith('Searching:') ||
  text === 'Listing files...' ||
  text.startsWith('Listing files:') ||
  text === 'Delegating...' ||
  text.startsWith('Delegating to subagent:') ||
  text === 'Calling tool...' ||
  text.startsWith('Calling tool:') ||
  text.startsWith('Used tool:');

export const activityKind = (line?: string): string => {
  const t = String(line || '').trim().toLowerCase();
  if (!t) return '';
  if (t === 'reading file...' || t.startsWith('reading file:') || t.startsWith('read file')) return 'read';
  if (t === 'writing file...' || t.startsWith('writing file:') || t.startsWith('wrote ')) return 'write';
  if (t === 'editing file...' || t.startsWith('editing file:') || t.startsWith('edited ')) return 'edit';
  if (t === 'running command...' || t.startsWith('running command:') || t.startsWith('ran command')) return 'bash';
  if (t === 'searching...' || t.startsWith('searching:') || t.startsWith('searched')) return 'grep';
  if (t === 'listing files...' || t.startsWith('listing files:') || t.startsWith('listed files')) return 'glob';
  if (t === 'delegating...' || t.startsWith('delegating to subagent:') || t.startsWith('delegated to ')) return 'task';
  if (t === 'calling tool...' || t.startsWith('calling tool:') || t.startsWith('used tool')) return 'calling_tool';
  return '';
};

export const isGenericActivityLine = (line?: string): boolean => {
  const t = String(line || '').trim().toLowerCase();
  return (
    t === 'reading file...' ||
    t === 'writing file...' ||
    t === 'editing file...' ||
    t === 'running command...' ||
    t === 'searching...' ||
    t === 'listing files...' ||
    t === 'delegating...' ||
    t === 'calling tool...'
  );
};

/** Detect "in-progress" activity lines (present continuous verb). */
export const isDoingActivityLine = (line?: string): boolean => {
  const t = String(line || '').trim().toLowerCase();
  return (
    t.startsWith('reading file') ||
    t.startsWith('writing file') ||
    t.startsWith('editing file') ||
    t.startsWith('running command') ||
    t.startsWith('searching') ||
    t.startsWith('listing files') ||
    t.startsWith('delegating') ||
    t.startsWith('calling tool')
  );
};

/** Detect "completed" activity lines (past tense verb). */
export const isDoneActivityLine = (line?: string): boolean => {
  const t = String(line || '').trim().toLowerCase();
  return (
    t.startsWith('read file') ||
    t.startsWith('wrote ') ||
    t.startsWith('edited ') ||
    t.startsWith('ran command') ||
    t.startsWith('searched:') ||
    t.startsWith('searched for ') ||
    t.startsWith('listed files') ||
    t.startsWith('delegated to ') ||
    t.startsWith('used tool')
  );
};

/** Transient status lines that should not appear as activity entries. */
export const isTransientStatus = (line: string): boolean => {
  const t = line.trim().toLowerCase();
  if (t === 'thinking' || t === 'thinking...' || t === 'model loading' || t === 'model loading...' || t === 'running') return true;
  // Match "Thinking (model-name)" and "Model loading (model-name)" patterns
  if (t.startsWith('thinking (') || t.startsWith('thinking(')) return true;
  if (t.startsWith('model loading (') || t.startsWith('model loading(')) return true;
  // "Loading model: qwen3.5:35b" — transient, replaced by Thinking once loaded
  if (t.startsWith('loading model:') || t.startsWith('loading model ')) return true;
  return false;
};

/** Extract the detail/target portion after the verb (e.g. "foo.rs" from "Reading file: foo.rs"). */
export const activityDetail = (line?: string): string => {
  const idx = String(line || '').indexOf(': ');
  return idx >= 0 ? String(line || '').slice(idx + 2).trim() : '';
};

// ---------------------------------------------------------------------------
// Activity entry management
// ---------------------------------------------------------------------------

export const summarizeActivityEntries = (entries: string[], inProgress = false): string | undefined => {
  if (entries.length === 0) return undefined;
  const tools = entries
    .filter((line) => /^Calling tool:/i.test(line))
    .map((line) => line.replace(/^Calling tool:\s*/i, '').trim())
    .filter(Boolean);
  const uniqueTools = Array.from(new Set(tools));
  const phases = entries.filter((line) => !/^Calling tool:/i.test(line));
  const normalized = entries.map((line) => line.toLowerCase());
  const readCount = normalized.filter((v) => v.startsWith('read ') || v.includes('reading file')).length;
  const searchCount = normalized.filter((v) => v.startsWith('searched for ') || v.includes('searching') || v.includes('grep')).length;
  const listCount = normalized.filter((v) => v.startsWith('listed files') || v.includes('listing files') || v.includes('glob')).length;
  if (readCount > 0 || searchCount > 0 || listCount > 0) {
    const parts: string[] = [];
    if (readCount > 0) parts.push(`${readCount} file${readCount > 1 ? 's' : ''}`);
    if (searchCount > 0) parts.push(`${searchCount} search${searchCount > 1 ? 'es' : ''}`);
    if (listCount > 0) parts.push(`${listCount} list${listCount > 1 ? 's' : ''}`);
    return `${inProgress ? 'Exploring' : 'Explored'} ${parts.join(', ')}`;
  }
  const phaseSummary =
    phases.length > 1 ? `${phases[0]} -> ${phases[phases.length - 1]}` : phases[0] || '';
  const toolSummary =
    tools.length > 0
      ? `${tools.length} tool call${tools.length > 1 ? 's' : ''}${
          uniqueTools.length > 0
            ? `: ${uniqueTools.slice(0, 3).join(', ')}${uniqueTools.length > 3 ? ', ...' : ''}`
            : ''
        }`
      : '';
  if (phaseSummary && toolSummary) return `${phaseSummary} • ${toolSummary}`;
  return toolSummary || phaseSummary;
};

export const addActivityEntry = (msg: ChatMessage, entry: string): ChatMessage => {
  const clean = entry.trim();
  if (!clean) return msg;

  if (isTransientStatus(clean)) return msg;

  const entries = msg.activityEntries ? [...msg.activityEntries] : [];
  const nextKind = activityKind(clean);

  if (entries.length === 0) {
    entries.push(clean);
  } else {
    if (nextKind && isDoneActivityLine(clean)) {
      let replaced = false;
      const nextDetail = activityDetail(clean);
      for (let i = entries.length - 1; i >= 0; i--) {
        if (activityKind(entries[i]) === nextKind && isDoingActivityLine(entries[i])) {
          const entryDetail = activityDetail(entries[i]);
          if (!nextDetail || !entryDetail || nextDetail === entryDetail) {
            entries[i] = clean;
            replaced = true;
            break;
          }
        }
      }
      if (!replaced) {
        entries.push(clean);
      }
    } else {
      const last = entries[entries.length - 1];
      if (last === clean) {
        // Exact duplicate — skip.
      } else {
        const lastKind = activityKind(last);
        if (lastKind && lastKind === nextKind && isGenericActivityLine(last) && !isGenericActivityLine(clean)) {
          entries[entries.length - 1] = clean;
        } else if (lastKind && lastKind === nextKind && !isGenericActivityLine(last) && isGenericActivityLine(clean)) {
          // Keep richer detail, drop regressive generic line.
        } else {
          entries.push(clean);
        }
      }
    }
  }

  const filtered = entries.filter((e) => !isTransientStatus(e));
  return {
    ...msg,
    activityEntries: filtered,
    activitySummary: summarizeActivityEntries(filtered, Boolean(msg.isGenerating)),
    toolCount: filtered.length,
  };
};

// ---------------------------------------------------------------------------
// Message role helpers
// ---------------------------------------------------------------------------

export const roleFromAgentId = (agentId: string): ChatMessage['role'] =>
  agentId === 'user' ? 'user' : 'agent';

export { normalizeMessageTextForDedup, sameMessageContent };

// ---------------------------------------------------------------------------
// Generating message helpers
// ---------------------------------------------------------------------------

/** A bubble's time after an update. A run's bubble keeps the moment it
 *  began, so it sorts under the message that started its run however late
 *  its last event lands; a bubble of no run follows its latest update. */
const touched = (m: ChatMessage, now: Date): Pick<ChatMessage, 'timestamp' | 'timestampMs'> =>
  m.runId && m.timestampMs
    ? { timestamp: m.timestamp, timestampMs: m.timestampMs }
    : { timestamp: now.toLocaleTimeString(), timestampMs: now.getTime() };

/** The bubble an event lands in: its run's (`runId`), else — an event no
 *  run sent — the agent's latest generating bubble of no run. */
export const findLastGeneratingMessageIndex = (messages: ChatMessage[], agentId: string, runId?: string) =>
  runBubbleIndex(messages, agentId, runId);

export const upsertGeneratingAgentMessage = (
  messages: ChatMessage[],
  agentId: string,
  text: string,
  activityLine?: string,
  runId?: string,
): ChatMessage[] => {
  const idx = findLastGeneratingMessageIndex(messages, agentId, runId);
  const now = new Date();
  if (idx >= 0) {
    const next = claimForRun([...messages], idx, runId);
    let updated: ChatMessage = {
      ...next[idx],
      role: roleFromAgentId(agentId),
      from: agentId,
      to: next[idx].to || 'user',
      text,
      ...touched(next[idx], now),
      isGenerating: true,
    };
    if (activityLine) {
      updated = addActivityEntry(updated, activityLine);
    }
    next[idx] = updated;
    return next;
  }
  let created: ChatMessage = {
    role: roleFromAgentId(agentId),
    from: agentId,
    to: 'user',
    text,
    timestamp: now.toLocaleTimeString(),
    timestampMs: now.getTime(),
    isGenerating: true,
    ...bubbleOfRun(messages, runId),
  };
  if (activityLine) {
    created = addActivityEntry(created, activityLine);
  }
  return [
    ...messages,
    created,
  ];
};

export const appendGeneratingActivity = (messages: ChatMessage[], agentId: string, activityLine: string, runId?: string): ChatMessage[] => {
  const idx = findLastGeneratingMessageIndex(messages, agentId, runId);
  const now = new Date();
  if (idx >= 0) {
    const next = claimForRun([...messages], idx, runId);
    next[idx] = addActivityEntry({ ...next[idx], ...touched(next[idx], now) }, activityLine);
    return next;
  }
  return upsertGeneratingAgentMessage(messages, agentId, activityLine, activityLine, runId);
};

// ---------------------------------------------------------------------------
// Subagent tree helpers
// ---------------------------------------------------------------------------

/** Update the subagentTree on a parent agent's generating message. */
export const updateParentSubagentTree = (
  messages: ChatMessage[],
  parentId: string,
  subagentId: string,
  updater: (entry: SubagentTreeEntry) => SubagentTreeEntry,
): ChatMessage[] => {
  // The message that holds this subagent's row: a subagent of the same name
  // as its parent ("ling" under "ling") can have its own generating bubble
  // newer than the one its row is in, so the newest bubble is not it.
  let targetIdx = -1;
  for (let i = messages.length - 1; i >= 0; i--) {
    if (messages[i].subagentTree?.some((e) => e.subagentId === subagentId)) {
      targetIdx = i;
      break;
    }
  }
  for (let i = messages.length - 1; i >= 0 && targetIdx < 0; i--) {
    const m = messages[i];
    if ((m.from || '').toLowerCase() === parentId.toLowerCase() && m.isGenerating) {
      targetIdx = i;
      break;
    }
  }
  if (targetIdx < 0) {
    for (let i = messages.length - 1; i >= 0; i--) {
      const m = messages[i];
      if ((m.from || '').toLowerCase() === parentId.toLowerCase() && m.role === 'agent') {
        targetIdx = i;
        break;
      }
    }
  }
  if (targetIdx < 0) return messages;

  const next = [...messages];
  const msg = next[targetIdx];
  const tree = msg.subagentTree ? [...msg.subagentTree] : [];
  const entryIdx = tree.findIndex((e) => e.subagentId === subagentId);
  if (entryIdx >= 0) {
    tree[entryIdx] = updater(tree[entryIdx]);
  }
  next[targetIdx] = { ...msg, subagentTree: tree };
  return next;
};

// ---------------------------------------------------------------------------
// Message dedup & merge helpers
// ---------------------------------------------------------------------------

export const chatMessageKey = (msg: ChatMessage): string => {
  const from = msg.from || msg.role;
  const to = msg.to || '';
  const ts = msg.timestampMs ?? 0;
  return `${from}|${to}|${ts}|${msg.text}`;
};


export const isStructuredAgentMessage = (msg: ChatMessage): boolean => {
  if ((msg.from || msg.role) === 'user') return false;
  try {
    const parsed = JSON.parse(msg.text);
    return typeof parsed?.type === 'string';
  } catch (_e) {
    return false;
  }
};

export const isPlanMessage = (msg: ChatMessage): boolean => {
  const text = (msg.text || '').trim();
  try {
    const parsed = JSON.parse(text);
    if (parsed?.type === 'plan' && !!parsed?.plan) return true;
  } catch { /* not pure JSON */ }
  if (text.includes('"type":"plan"') && text.includes('"plan":{')) return true;
  return false;
};

const likelySameMessage = (a: ChatMessage, b: ChatMessage): boolean => {
  // Two sent messages are one only by their ids — the same words said twice
  // are two messages.
  if (idsDecide(a, b)) return sameSentMessage(a, b);
  if (isPlanMessage(a) && isPlanMessage(b)) {
    return (a.from || a.role) === (b.from || b.role);
  }
  if (!sameMessageContent(a, b)) return false;
  if (isStructuredAgentMessage(a) || isStructuredAgentMessage(b)) return true;
  const ta = a.timestampMs ?? 0;
  const tb = b.timestampMs ?? 0;
  if (ta === 0 || tb === 0) return true;
  return Math.abs(ta - tb) <= 120_000;
};

/** Keep only the last plan message per agent; dedup non-plan by key. */
export const dedupPlanMessages = (messages: ChatMessage[]): ChatMessage[] => {
  const lastPlanIdx = new Map<string, number>();
  messages.forEach((m, idx) => {
    if (isPlanMessage(m)) {
      lastPlanIdx.set(m.from || m.role || '', idx);
    }
  });

  const seen = new Set<string>();
  return messages.filter((m, idx) => {
    if (isPlanMessage(m)) {
      const agent = m.from || m.role || '';
      return lastPlanIdx.get(agent) === idx;
    }
    const key = chatMessageKey(m);
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
};

/** Check if a live message has rich ephemeral content worth preserving. */
const hasRichContent = (m: ChatMessage): boolean =>
  (m.activityEntries != null && m.activityEntries.length > 0) ||
  (m.content != null && m.content.length > 0) ||
  !!m.subagentTree ||
  !!m.segments ||
  !!m.toolCount ||
  !!m.durationMs ||
  !!m.contextTokens ||
  (m.images != null && m.images.length > 0);

/** Transfer rich ephemeral content from a live message to a persisted message.
 *  Preserves the earlier timestamp so agent messages keep their creation time
 *  (when the first token arrived) rather than the server's finalization time.
 *  This ensures correct chronological ordering when user messages are sent
 *  during agent generation. */
const transferRichContent = (persisted: ChatMessage, live: ChatMessage): ChatMessage => {
  // Use the earlier non-zero timestamp to preserve chronological order.
  const pTs = persisted.timestampMs ?? 0;
  const lTs = live.timestampMs ?? 0;
  const useEarlier = pTs > 0 && lTs > 0 && lTs < pTs;
  return {
    ...persisted,
    ...(useEarlier ? { timestampMs: lTs, timestamp: live.timestamp } : {}),
    content: live.content || persisted.content,
    activityEntries: live.activityEntries || persisted.activityEntries,
    activitySummary: live.activitySummary || persisted.activitySummary,
    subagentTree: live.subagentTree || persisted.subagentTree,
    segments: live.segments || persisted.segments,
    toolCount: live.toolCount || persisted.toolCount,
    durationMs: live.durationMs || persisted.durationMs,
    contextTokens: live.contextTokens || persisted.contextTokens,
    images: live.images || persisted.images,
  };
};

/**
 * A load's saved rows with what this page holds live. A run's rows and its
 * bubble both stay — the display binds them by run id (runBinding.bindRuns);
 * a new load's run rows replace the last load's. Rows and live messages with
 * no run id (saved before 2026-10-22, or sent by no run) take the legacy
 * matching below.
 */
export const mergeChatMessages = (persisted: ChatMessage[], live: ChatMessage[]): ChatMessage[] => {
  // A block sealed by a message the run took in stays until its rows hold it.
  const sealed = live.filter(isSealed);
  const bound = bindSealed(persisted, sealed);
  const runRows = bound.rows.filter(isRunRow);
  const bubbles = live.filter((m) => isRunBubble(m)).map((m) => afterSealed(m, sealed));
  const legacy = mergeLegacyMessages(
    bound.rows.filter((m) => !isRunRow(m)),
    live.filter((m) => !isRunBubble(m) && !isRunRow(m)),
  );
  return [...legacy, ...runRows, ...bound.sealed, ...bubbles];
};

// ---------------------------------------------------------------------------
// LEGACY — rows without a run id (saved before 2026-10-22). They name no
// run, so a live bubble is matched to them by agent, words and time. Delete
// once such sessions no longer matter.
// ---------------------------------------------------------------------------

const mergeLegacyMessages = (persisted: ChatMessage[], live: ChatMessage[]): ChatMessage[] => {
  if (persisted.length === 0) {
    // Keep generating messages, user messages, and finalized messages with
    // rich content (tool blocks, activity entries, etc.) — these hold
    // irreplaceable ephemeral data that cannot be recovered once lost.
    return live.filter((m) => m.isGenerating || m.role === 'user' || m.from === 'user' || hasRichContent(m));
  }
  if (live.length === 0) return dedupPlanMessages(persisted);

  // Track which live messages have been matched so each is used at most once.
  const mergedLiveIndices = new Set<number>();

  // Pass 1: exact text match (existing logic).
  const persistedWithActivity = persisted.map((msg) => {
    // A run that stopped before it replied: the live bubble this client
    // still holds for it is that run — keep it, marked interrupted.
    if (msg.interrupted) {
      const liveIdx = liveBubbleOfRun(msg, live, mergedLiveIndices);
      if (liveIdx < 0) return msg;
      mergedLiveIndices.add(liveIdx);
      return transferRichContent(msg, live[liveIdx]);
    }
    const matchIdx = live.findIndex(
      (candidate, idx) =>
        !mergedLiveIndices.has(idx) &&
        !candidate.isGenerating &&
        (sameSentMessage(msg, candidate) || likelySameMessage(msg, candidate)) &&
        hasRichContent(candidate)
    );
    if (matchIdx >= 0) {
      mergedLiveIndices.add(matchIdx);
      return transferRichContent(msg, live[matchIdx]);
    }
    return msg;
  });

  // Pass 2: fallback match for agent messages that didn't match in pass 1.
  // Text may differ due to server-side sanitization (tool JSON → status lines).
  // Match by same from/to + close timestamp (within 2 minutes).
  const result = persistedWithActivity.map((msg) => {
    // Already has rich content from pass 1.
    if (hasRichContent(msg)) return msg;
    // Only try fallback for agent messages.
    if (msg.role === 'user' || msg.from === 'user') return msg;

    // Never cross-match plan messages with non-plan messages — plan messages
    // carry JSON text (not content blocks) and inheriting tool blocks would
    // hide the PlanBlock rendering path.
    const msgIsPlan = isPlanMessage(msg);
    const fallbackIdx = live.findIndex(
      (candidate, idx) =>
        !mergedLiveIndices.has(idx) &&
        !candidate.isGenerating &&
        !candidate.interrupted &&
        normalizeFrom(msg.from || msg.role) === normalizeFrom(candidate.from || candidate.role) &&
        Math.abs((msg.timestampMs ?? 0) - (candidate.timestampMs ?? 0)) <= 120_000 &&
        hasRichContent(candidate) &&
        isPlanMessage(candidate) === msgIsPlan
    );
    if (fallbackIdx >= 0) {
      mergedLiveIndices.add(fallbackIdx);
      return transferRichContent(msg, live[fallbackIdx]);
    }

    // Even without rich content, preserve the earlier timestamp from a matching
    // live message to maintain correct chronological ordering. Persisted messages
    // store the finalization timestamp (end of turn), but for sorting we need the
    // creation timestamp (start of turn / first token).
    const tsMatchIdx = live.findIndex(
      (candidate, idx) =>
        !mergedLiveIndices.has(idx) &&
        !candidate.isGenerating &&
        likelySameMessage(msg, candidate) &&
        (candidate.timestampMs ?? 0) > 0 &&
        (candidate.timestampMs ?? 0) < (msg.timestampMs ?? 0)
    );
    if (tsMatchIdx >= 0) {
      mergedLiveIndices.add(tsMatchIdx);
      return { ...msg, timestampMs: live[tsMatchIdx].timestampMs, timestamp: live[tsMatchIdx].timestamp };
    }
    return msg;
  });

  // Pass 3: claim frozen stream bubbles. When a session's data channel
  // closes mid-turn and its 60s server-side event buffer expires before the
  // viewer returns, the terminal events (final text, message, turn_complete)
  // are lost: the live bubble freezes holding a FRAGMENT of the final text —
  // not necessarily a leading one, since liveText resets on every text
  // content-block — which pass 1/2 can't match (they require !isGenerating /
  // identical text), so it double-renders next to its persisted row. The
  // persisted row IS that bubble's final form when the frozen fragment is a
  // substring of the persisted text AND the row was finalized at/after the
  // bubble's last update. An actively streaming bubble refreshes its
  // timestamp on every token batch, so an older persisted reply that merely
  // contains the same words can never claim it. Bubbles already finalized by
  // the page_state reconcile carry wasFrozenStream and stay claimable.
  const claimed = result.map((msg) => {
    if (msg.role === 'user' || msg.from === 'user' || isPlanMessage(msg)) return msg;
    const msgText = normalizeMessageTextForDedup(msg.text);
    if (!msgText) return msg;
    const frozenIdx = live.findIndex((candidate, idx) => {
      if (mergedLiveIndices.has(idx)) return false;
      if (!candidate.isGenerating && !candidate.wasFrozenStream) return false;
      if (normalizeFrom(candidate.from || candidate.role) !== normalizeFrom(msg.from || msg.role)) return false;
      if ((msg.timestampMs ?? 0) < (candidate.timestampMs ?? 0) - 5_000) return false;
      return [candidate.liveText, candidate.text].some((streamed) => {
        if (!streamed || isStatusLineText(streamed)) return false;
        const streamedNorm = normalizeMessageTextForDedup(streamed);
        // Length floor keeps a trivial fragment ("好的。") from matching an
        // unrelated reply that happens to contain it.
        return streamedNorm.length >= 10 && msgText.includes(streamedNorm);
      });
    });
    if (frozenIdx < 0) return msg;
    mergedLiveIndices.add(frozenIdx);
    // transferRichContent keeps whichever side has tool blocks / activity and
    // preserves the earlier (creation) timestamp for chronological order.
    return transferRichContent(msg, live[frozenIdx]);
  });

  // Text the agent wrote between tool calls is saved as its own row, and a
  // live bubble already shows it as one of its segments. A plain saved row
  // whose words are on screen that way is the same text — drop it, or the
  // turn renders twice. With no live bubble (a reload), every row shows.
  const onScreen = new Set(
    live.flatMap((m) => [
      ...(m.segments || []).map((s) => (s.type === 'text' ? s.text : '')),
      ...(m.content || []).map((b) => (b.type === 'text' ? b.text : '')),
    ])
      .map((t) => normalizeMessageTextForDedup(t || ''))
      .filter(Boolean),
  );
  const unshown = claimed.filter((msg) => {
    if (msg.role === 'user' || msg.from === 'user' || isPlanMessage(msg)) return true;
    if (hasRichContent(msg)) return true; // this row IS the live bubble now
    return !onScreen.has(normalizeMessageTextForDedup(msg.text));
  });

  const now = Date.now();
  const uniqueExtras = live.filter(
    (m, idx) => {
      if (mergedLiveIndices.has(idx)) return false; // Already merged into a persisted msg.
      // A still-generating live message whose full text already matches a
      // persisted row IS that row: the server finished and persisted the
      // turn, but this client hasn't processed turn_complete yet — the
      // run_completed → fetchSessionState refetch races it. Keeping both
      // renders the reply twice, permanently (no later pass re-merges).
      // likelySameMessage requires identical text within 2 minutes, so a
      // half-streamed prefix can't false-match an older identical reply.
      if (m.isGenerating) return !unshown.some((p) => likelySameMessage(p, m));
      // A person's bubble whose saved row is here, matched by the id it was
      // sent with: the row may hold other words (a leading `@name` is not kept).
      if (unshown.some((p) => sameSentMessage(p, m) || likelySameMessage(p, m))) return false;
      if (m.role === 'user' || m.from === 'user') return true;
      // Keep client-side-only messages (e.g. `! bash` results) — they are never
      // persisted on the server, so dropping them loses them permanently.
      if (m.from === 'system' || m.to === 'system') return true;
      // Never expire messages with tool content blocks — they hold irreplaceable
      // ephemeral data (tool steps, activity) that cannot be recovered after loss.
      if (m.content && m.content.length > 0) return true;
      const ts = m.timestampMs ?? now;
      return now - ts <= LIVE_MESSAGE_GRACE_MS;
    }
  );
  // Final pass: every saved row shows; a live row that is a saved row again
  // (its finalized copy stamped at another moment) is dropped. Words said
  // twice are two rows — see rowIdentity.mts.
  return dedupPlanMessages(dropLiveEchoes(unshown, uniqueExtras));
};

export { shouldHideInternalChatMessage } from './hiddenRows.mts';

/** Hide persisted-only tool-status messages that are redundant with content blocks.
 *  NOT used for live streaming messages (those drive spinner/activity). */
export const isPersistedToolOnlyMessage = (text: string): boolean =>
  /^(Reading file|Writing file|Editing file|Running command|Searching|Listing files|Fetching URL|Searching web|Delegating to subagent|Calling tool)[:.]/i.test(text);

// ---------------------------------------------------------------------------
// Chat view helpers: agent keys, ordering, display sanitizing, progress rows
// ---------------------------------------------------------------------------

export const normalizeAgentKey = (value?: string) => (value || '').trim().toLowerCase();

export const sortMessagesByTime = (messages: ChatMessage[]) => sortByTime(messages);

const START_AUTONOMOUS_LINE_RE = /^Starting autonomous loop for task:/i;
const CONTENT_OMITTED_LINE_RE = /^\(content omitted in chat; open the file viewer for full text\)$/i;

/** A whole line that is a tool-call payload (`{type:"tool",…}`, legacy
 *  `{type:<tool>, args}`, or `{name:<tool>, args}`) → the tool name. */
const parseToolNameFromLine = (line: string): string | null => {
  const trimmed = line.trim();
  if (!trimmed.startsWith('{')) return null;
  try {
    const parsed = JSON.parse(trimmed);
    const name = parseToolNameFromParsedPayload(parsed);
    if (name) return name;
    if (typeof parsed?.name === 'string' && parsed.args && typeof parsed.args === 'object') {
      return parsed.name;
    }
  } catch (_e) {
    // ignore non-json
  }
  return null;
};

export const sanitizeAgentMessageText = (text: string) => {
  if (!text) return '';

  // Her labels on a problem's offers: the row keeps them as what she offered
  // (one quiet line under her words), never as markers.
  const offered = stripOfferMarkers(text);
  const withoutEmbedded = stripEmbeddedStructuredJson(
    offered.labels.length ? `${offered.text}\n\n› ${offered.labels.join(' · ')}` : text,
  );
  const lines = withoutEmbedded.split('\n');
  const kept: string[] = [];
  let suppressedToolBody: 'read' | 'grep' | 'glob' | null = null;
  for (const line of lines) {
    const trimmed = line.trim();
    const lower = trimmed.toLowerCase();

    if (suppressedToolBody) {
      const isBoundary =
        trimmed.startsWith('{') ||
        lower.startsWith('tool ') ||
        lower.startsWith('tool_error:') ||
        lower.startsWith('tool_not_allowed:');
      const shouldSuppress =
        suppressedToolBody === 'read'
          ? !isBoundary
          : !isBoundary && trimmed.length > 0;
      if (shouldSuppress) continue;
      suppressedToolBody = null;
    }

    if (!trimmed) {
      if (kept.length > 0 && kept[kept.length - 1] !== '') kept.push('');
      continue;
    }
    if (parseToolNameFromLine(trimmed)) continue;

    if (lower.startsWith('tool read:')) {
      const match = /tool\s+read:\s*read:\s*(.+?)(?:\s+\(truncated:|$)/i.exec(trimmed);
      const target = match?.[1]?.trim();
      kept.push(target ? `Used tool: Read · target=${target}` : 'Used tool: Read');
      suppressedToolBody = 'read';
      continue;
    }
    if (lower.startsWith('tool grep:')) {
      kept.push('Used tool: Grep');
      suppressedToolBody = 'grep';
      continue;
    }
    if (lower.startsWith('tool glob:')) {
      kept.push('Used tool: Glob');
      suppressedToolBody = 'glob';
      continue;
    }
    if (lower.startsWith('tool websearch:')) {
      const query = trimmed
        .split('WebSearch:')
        .pop()
        ?.split('(')[0]
        ?.trim()
        .replace(/^"|"$/g, '');
      kept.push(query ? `Used tool: WebSearch · target=${query}` : 'Used tool: WebSearch');
      continue;
    }

    if (START_AUTONOMOUS_LINE_RE.test(trimmed)) continue;
    if (CONTENT_OMITTED_LINE_RE.test(trimmed)) continue;
    kept.push(line);
  }
  return kept.join('\n').replace(/\n{3,}/g, '\n\n').trim();
};

// Derived rows are cached per source message (and per synthesized key) so
// the same input row yields the same output object on every pass; without
// it every agent row was a new object per streamed token and no row memo
// could hold.
const derivedCache = new WeakMap<ChatMessage, { sig: string; out: ChatMessage }>();
const derive = (msg: ChatMessage, sig: string, build: () => ChatMessage): ChatMessage => {
  const hit = derivedCache.get(msg);
  if (hit && hit.sig === sig) return hit.out;
  const out = build();
  derivedCache.set(msg, { sig, out });
  return out;
};
const synthCache = new Map<string, ChatMessage>();
const synth = (sig: string, build: () => ChatMessage): ChatMessage => {
  const hit = synthCache.get(sig);
  if (hit) return hit;
  if (synthCache.size > 500) synthCache.clear();
  const out = build();
  synthCache.set(sig, out);
  return out;
};

export const collapseProgressMessages = (messages: ChatMessage[]): ChatMessage[] => {
  const out: ChatMessage[] = [];
  const pendingByAgent = new Map<string, string[]>();
  const pendingTsByAgent = new Map<string, number>();
  const pendingGeneratingByAgent = new Map<string, boolean>();

  const appendPendingToOutput = (agentId: string, to?: string) => {
    const pending = pendingByAgent.get(agentId);
    if (!pending || pending.length === 0) return;
    const ts = pendingTsByAgent.get(agentId);
    const isGenerating = !!pendingGeneratingByAgent.get(agentId);
    const deduped = dedupeActivityEntries(pending);
    if (deduped.length === 0) {
      pendingByAgent.delete(agentId);
      pendingTsByAgent.delete(agentId);
      pendingGeneratingByAgent.delete(agentId);
      return;
    }
    const sig = [agentId, to || 'user', ts ?? '', isGenerating ? 1 : 0, ...deduped].join('\u0001');
    out.push(synth(sig, () => ({
      role: roleFromAgentId(agentId),
      from: agentId,
      to: to || 'user',
      text: '',
      timestamp: ts ? new Date(ts).toLocaleTimeString() : '',
      timestampMs: ts,
      isGenerating,
      activityEntries: deduped,
      activitySummary: summarizeCollapsedActivity(deduped, isGenerating),
    })));
    pendingByAgent.delete(agentId);
    pendingTsByAgent.delete(agentId);
    pendingGeneratingByAgent.delete(agentId);
  };

  const activityEntriesForMsg = (msg: ChatMessage): string[] => {
    const entries = Array.isArray(msg.activityEntries) ? msg.activityEntries : [];
    if (entries.length > 0) return dedupeActivityEntries(entries);
    if (isProgressLineText(msg.text)) return dedupeActivityEntries([msg.text]);
    return [];
  };

  for (const msg of messages) {
    if (msg.role === 'user') {
      for (const key of Array.from(pendingByAgent.keys())) {
        appendPendingToOutput(key, msg.to);
      }
      out.push(msg);
      continue;
    }

    const agentId = normalizeAgentKey(msg.from || msg.role);
    const entries = activityEntriesForMsg(msg);
    const body = String(msg.text || '').trim();
    const hasContentBlocks = msg.content && msg.content.length > 0;
    const onlyProgress = !hasContentBlocks && (!body || isProgressLineText(body));

    if (onlyProgress) {
      if (entries.length > 0) {
        const existing = pendingByAgent.get(agentId) || [];
        pendingByAgent.set(agentId, dedupeActivityEntries([...existing, ...entries]));
        if (!pendingTsByAgent.has(agentId) && msg.timestampMs) {
          pendingTsByAgent.set(agentId, msg.timestampMs);
        }
        if (msg.isGenerating) {
          pendingGeneratingByAgent.set(agentId, true);
        }
      }
      continue;
    }

    if (pendingByAgent.has(agentId)) {
      const isGenerating = !!pendingGeneratingByAgent.get(agentId) || !!msg.isGenerating;
      const merged = dedupeActivityEntries([
        ...(pendingByAgent.get(agentId) || []),
        ...entries,
      ]);
      pendingByAgent.delete(agentId);
      pendingTsByAgent.delete(agentId);
      pendingGeneratingByAgent.delete(agentId);
      const sig = ['merged', isGenerating ? 1 : 0, ...merged].join('\u0001');
      out.push(derive(msg, sig, () => ({
        ...msg,
        isGenerating,
        activityEntries: merged.length > 0 ? merged : msg.activityEntries,
        activitySummary:
          merged.length > 0
            ? summarizeCollapsedActivity(merged, isGenerating)
            : msg.activitySummary,
      })));
      continue;
    }

    if (entries.length === 0) {
      out.push(msg);
      continue;
    }
    out.push(derive(msg, ['solo', ...entries].join('\u0001'), () => ({
      ...msg,
      activityEntries: entries,
      activitySummary: summarizeCollapsedActivity(entries, !!msg.isGenerating),
    })));
  }

  for (const key of Array.from(pendingByAgent.keys())) {
    appendPendingToOutput(key);
  }

  return out;
};

/** An agent's status as the engine says it, `idle` for one the page does not know. */
export const normalizeAgentStatus = (
  status?: string
): 'idle' | 'model_loading' | 'thinking' | 'calling_tool' | 'working' => {
  if (status === 'calling_tool') return 'calling_tool';
  if (status === 'model_loading') return 'model_loading';
  if (status === 'thinking') return 'thinking';
  if (status === 'working') return 'working';
  return 'idle';
};
