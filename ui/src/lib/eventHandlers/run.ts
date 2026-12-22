import type { RunEventOf, UiEventOf, SubagentTreeEntry, Plan } from '../../types';
import { useChatStore } from '../../stores/chatStore';
import { useServerStore } from '../../stores/serverStore';
import { useInteractionStore } from '../../stores/interactionStore';
import { agentTracker } from '../agentTracker';
import { getSessionId, runOf } from './_shared';
import { markRunsCompletedForSession } from './chat';
import { catchUp } from './pageState';

export function handleRun(item: UiEventOf<'run'>): void {
  switch (item.phase) {
    case 'sync':
      return; // the state itself comes as page_state
    case 'resync':
      catchUp();
      return;
    case 'outcome':
      handleRunOutcome(item);
      return;
    case 'context_usage':
      handleContextUsage(item);
      return;
    case 'plan_update':
      handlePlanUpdate(item);
      return;
    case 'subagent_spawned':
      handleSubagentSpawned(item);
      return;
    case 'subagent_result':
      handleSubagentResult(item);
      return;
  }
}

/** A run ended: its bubble is done (a turn may hold two runs — a plan and
 *  its execution — and only the turn's last one hears `turn_complete`). */
function handleRunOutcome(item: RunEventOf<'outcome'>): void {
  const runId = runOf(item);
  const agentId = String(item.agent_id || '');
  if (runId && agentId && !agentTracker.getParent(agentId)) {
    useChatStore.getState().turnComplete(agentId, undefined, undefined, runId);
  }
  // Skip session state fetch for consumer mode — messages arrive via streaming
  // events, and the HTTP fetch goes through the WebRTC tunnel which blocks
  // /api/workspace/state for browser consumers.
  useChatStore.getState().fetchSessionState();
  useServerStore.setState({ tokensPerSec: 0 });
}

function handleContextUsage(item: RunEventOf<'context_usage'>): void {
  const data = item.data;
  if (!data) return;
  const agentIdKey =
    typeof data.agent_id === 'string'
      ? data.agent_id.toLowerCase()
      : (item.agent_id || '').toLowerCase();
  if (!agentIdKey) return;

  const sid = getSessionId(item);
  const estTokens = Number(data.estimated_tokens || 0);

  // Accumulate session token usage from actual_prompt/completion_tokens
  const promptDelta = Number(data.actual_prompt_tokens || 0);
  const completionDelta = Number(data.actual_completion_tokens || 0);
  if (promptDelta > 0 || completionDelta > 0) {
    const prev = useServerStore.getState().sessionTokens;
    useServerStore.setState({
      sessionTokens: {
        prompt: prev.prompt + promptDelta,
        completion: prev.completion + completionDelta,
      },
    });
  }

  // A subagent's window is its own run's (a native child shares its agent id
  // with the main one): it goes on its row, never on the session header.
  const childKey = [runOf(item), agentIdKey].find((key) => key && agentTracker.getParent(key));
  if (childKey) {
    agentTracker.setSubagentContextTokens(childKey, estTokens);
    useChatStore.getState().updateSubagentTree(agentTracker.getParent(childKey)!, childKey,
      (entry) => ({ ...entry, contextTokens: estTokens }));
    return;
  }
  if (sid) agentTracker.latestContextTokens[sid] = estTokens;

  if (sid) {
    useServerStore.getState().setAgentContext((prev) => ({
      ...prev,
      [sid]: {
        tokens: estTokens,
        messages: Number(data.message_count || 0),
        tokenLimit:
          typeof data.token_limit === 'number'
            ? Number(data.token_limit)
            : undefined,
      },
    }));
  }

  // Surface auto-compaction in the chat. The engine sets `compressed` after a
  // summary pass; without an on-screen line it's silent — and compaction can
  // drop tool results (e.g. fetched threads) the agent still needs. Rendered
  // as a divider via `from: 'compaction'` (see ChatPanel/CompactionMessage).
  if (data.compressed) {
    const tk = Math.round(estTokens / 1000);
    const limit = typeof data.token_limit === 'number' ? Number(data.token_limit) : 0;
    const limitTxt = limit > 0 ? ` / ${Math.round(limit / 1000)}k` : '';
    useChatStore.getState().addMessage({
      role: 'agent',
      from: 'compaction',
      text: `Compacted context · ~${tk}k${limitTxt} tokens`,
      timestamp: new Date().toISOString(),
    });
  }
}

function handlePlanUpdate(item: RunEventOf<'plan_update'>): void {
  if (!item.data?.plan) return;
  const plan = item.data.plan as Plan;
  const rawId = String(item.agent_id || '');
  const match = rawId.match(/^run-(.+?)-\d+/);
  const agentId = match ? match[1] : rawId;

  const interaction = useInteractionStore.getState();
  interaction.setActivePlan(plan);
  if (plan.status === 'planned') {
    interaction.setPendingPlan(plan);
    interaction.setPendingPlanAgentId(agentId);
  } else {
    // approved, executing, completed, rejected — no longer waiting for user decision
    interaction.setPendingPlan(null);
    interaction.setPendingPlanAgentId(null);
  }
  const planText = JSON.stringify({ type: 'plan', plan });
  useChatStore.getState().upsertPlan(agentId, planText);
}

function handleSubagentSpawned(item: RunEventOf<'subagent_spawned'>): void {
  if (!item.data) return;
  const parentId = String(item.agent_id || '').toLowerCase();
  // Prefer the unique run_id (distinguishes parallel subagents that share
  // the same agent_id, e.g. six "ling" subagents). Fall back to subagent_id
  // (agent spec name) for back-compat with older events.
  const agentName = String(item.data.subagent_id || '');
  const trackingId = String(item.data.subagent_run_id || item.data.subagent_id || '');
  const task = String(item.data.task || '');
  if (!trackingId || !parentId) return;

  agentTracker.registerSubagent(trackingId, parentId);
  const newEntry: SubagentTreeEntry = {
    subagentId: trackingId,
    agentName: agentName || trackingId,
    task,
    status: 'running',
    toolCount: 0,
    contextTokens: 0,
    currentActivity: null,
    toolSteps: [],
    timestampMs: Date.now(),
  };
  useChatStore.getState().addSubagentToTree(parentId, newEntry, item.data.parent_run_id);
}

function handleSubagentResult(item: RunEventOf<'subagent_result'>): void {
  if (!item.data) return;
  const parentId = String(item.agent_id || '').toLowerCase();
  const trackingId = String(item.data.subagent_run_id || item.data.subagent_id || '');
  if (!trackingId || !parentId) return;

  // The SubagentResult event also carries the subagent's outcome text;
  // capture it as a fallback for the expand-on-click view in case the
  // terminal Message event was missed or arrived after unregister.
  const outcomeText = extractOutcomeText(item.data.outcome);

  useChatStore.getState().updateSubagentTree(parentId, trackingId,
    (entry) => ({
      ...entry,
      status: entry.status === 'failed' ? 'failed' : 'done',
      currentActivity: null,
      // Preserve any resultText already captured by handleMessage —
      // outcome is the fallback, not an overwrite.
      resultText: entry.resultText ?? outcomeText ?? entry.resultText,
      ...(item.data?.report ? { report: item.data.report } : {}),
    }));

  // Defer the unregister so a trailing Message event (the subagent's
  // final terminal text, which can be dispatched a few ms after
  // SubagentResult depending on async-channel ordering) still finds
  // this parent mapping and routes into the subagent widget instead of
  // the main chat. 2s is comfortably longer than any normal event-bus
  // lag without keeping the entry alive long enough to confuse a future
  // subagent that reuses the same run_id.
  setTimeout(() => agentTracker.unregisterSubagent(trackingId), 2000);

  // Busy is derived from run records (serverStore.isSessionBusy), so a
  // subagent's own status events can no longer pin the session busy, and
  // this must not write "Idle": a Task subagent finishing mid-turn would
  // hide the parent's spinner while the parent keeps working.
  const sid = getSessionId(item);
  if (sid) {
    // Reactive mirror update — flip the subagent's run record from
    // 'running' to 'completed' so the spinner / session-list badge
    // doesn't wait for the next page_state poll (5–10s lag).
    markRunsCompletedForSession(sid, { subagentRunId: trackingId });
  }
}

function extractOutcomeText(outcome: unknown): string | undefined {
  if (!outcome) return undefined;
  if (typeof outcome === 'string') return outcome;
  if (typeof outcome === 'object' && outcome !== null) {
    const o = outcome as Record<string, unknown>;
    const candidate = o.text || o.message || o.summary || o.result;
    if (typeof candidate === 'string') return candidate;
  }
  return undefined;
}
