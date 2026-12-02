/**
 * What the session top bar says about spend. The decision is lib/spend.mts's;
 * this only draws it: an estimate for a priced
 * model, tokens for an unpriced one, the ChatGPT allowance for an account.
 */
import React from 'react';
import { useChatStore } from '../../stores/chatStore';
import { useSessionStore } from '../../stores/sessionStore';
import { useOnChatGpt } from '../../hooks/useOnChatGpt';
import { spendView } from '../../lib/spend.mts';
import { CodexUsage } from '../CodexUsage';

const TONE = 'text-[11px] text-slate-600 dark:text-slate-300';

/** `allowance: false` leaves the ChatGPT windows out — the caller already shows them (the bar's pill). */
export const SessionSpend: React.FC<{ leading: boolean; allowance?: boolean }> = ({ leading, allowance = true }) => {
  const sessionId = useSessionStore((s) => s.activeSessionId) || '';
  const state = useChatStore((s) => (s._sessionStateLoad?.sessionId === sessionId ? s.sessionState : undefined));
  const onChatGpt = useOnChatGpt();

  const view = spendView({
    onChatGpt,
    usage: state?.usage,
  });
  const lead = leading ? ' · ' : '';
  return (
    <>
      {view.estimate && (
        <span className={TONE} data-testid="session-spend" title={view.estimate.title}>
          <span data-no-i18n>{lead}{view.estimate.text}</span>
        </span>
      )}
      {view.tokens && (
        <span className={TONE} data-testid="session-spend" title={view.tokens.title}>
          {lead}{view.tokens.text}
        </span>
      )}
      {view.allowance && allowance && <CodexUsage />}
    </>
  );
};
