import React from 'react';
import { MarkdownContent } from './MarkdownContent';
import { PlanBlock } from './PlanBlock';
import { PLAN_STATUS_COLOR } from './utils/plan';
import type { SpecialBlockProps } from './types';

export function tryRenderSpecialBlock(
  text: string,
  props: SpecialBlockProps,
): React.ReactNode | null {
  try {
    const parsed = JSON.parse(text);

    if (parsed.type === 'plan' && parsed.plan) {
      return (
        <PlanBlock
          plan={parsed.plan}
          statusColor={PLAN_STATUS_COLOR}
          pendingPlanAgentId={props.pendingPlanAgentId}
          agentContext={props.agentContext}
          onApprovePlan={props.onApprovePlan}
          onRejectPlan={props.onRejectPlan}
          onEditPlan={props.onEditPlan}
          inputRef={props.inputRef}
        />
      );
    }

    if (parsed.type === 'session_status' && typeof parsed.session_id === 'string') {
      return <SessionStatusCard status={parsed} />;
    }

    // JSON with text-like field — extract and render as markdown
    const textContent =
      typeof parsed.response === 'string' ? parsed.response
      : typeof parsed.text === 'string' ? parsed.text
      : typeof parsed.content === 'string' ? parsed.content
      : typeof parsed.message === 'string' ? parsed.message
      : typeof parsed.answer === 'string' ? parsed.answer
      : null;
    if (textContent) return <MarkdownContent text={textContent} />;
  } catch { /* not JSON */ }
  return null;
}

const SESSION_STATUS_TONE: Record<string, string> = {
  completed: 'text-emerald-600 dark:text-emerald-400',
  failed: 'text-red-500',
  stopped: 'text-amber-600 dark:text-amber-400',
};

/** A linked session's outcome, as the engine reports it: facts plus a link. */
function SessionStatusCard({ status }: { status: { session_id: string; title?: string; status?: string } }) {
  const state = status.status || 'completed';
  return (
    <a
      href={`/?session=${encodeURIComponent(status.session_id)}`}
      className="flex items-center justify-between gap-3 rounded-lg border border-slate-200 dark:border-white/10 px-3 py-2 text-[13px] hover:bg-slate-50 dark:hover:bg-white/5"
    >
      <span className="truncate">{status.title || 'Session'}</span>
      <span className={`shrink-0 text-[12px] capitalize ${SESSION_STATUS_TONE[state] || 'text-slate-500'}`}>{state}</span>
    </a>
  );
}
