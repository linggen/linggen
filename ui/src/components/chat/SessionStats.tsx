/** How much of the model's context this session has used. Empty while there is nothing to say. */
import React from 'react';
import { contextPercent } from '../../lib/sessionBar.mts';
import { formatTokens as fmt } from '../../lib/paneItems.mts';
import { useServerStore } from '../../stores/serverStore';
import { useSessionStore } from '../../stores/sessionStore';

export const SessionContextUse: React.FC = () => {
  const sessionId = useSessionStore((s) => s.activeSessionId) || '';
  const ctx = useServerStore((s) => s.agentContext[sessionId]);
  const tokens = ctx?.tokens || 0;
  const limit = ctx?.tokenLimit && ctx.tokenLimit > 0 ? ctx.tokenLimit : 0;
  const pct = contextPercent(tokens, limit);

  return (
    <span className="session-bar-stats text-[11px] font-mono text-slate-400 empty:hidden" title={`Context: ${tokens} / ${limit || '?'} tokens (${pct}%)`}>
      {tokens > 0 && <><span className={pct > 80 ? 'text-red-400' : pct > 50 ? 'text-amber-400' : ''}>{fmt(tokens)}</span>
      {limit > 0 && <span className="text-slate-300 dark:text-slate-600">/{fmt(limit)}</span>}
      {limit > 0 && <span className={pct > 80 ? 'text-red-400' : pct > 50 ? 'text-amber-400' : ''}> {pct}%</span>}</>}
    </span>
  );
};
