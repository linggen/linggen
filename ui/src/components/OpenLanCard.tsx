import React from 'react';
import { apiErrorMessage } from '../lib/api';
import { openLanApi } from '../lib/endpoints';
import { WORDS, type OpenLanReply } from '../lib/openLan.mts';
import { Section } from './settings/kit';

/**
 * The open-network switch. The engine's answer is the state: the page shows
 * it, sends the one change, and reads it again.
 */
export const OpenLanCard: React.FC = () => {
  const [reply, setReply] = React.useState<OpenLanReply | null>(null);
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);

  const refresh = React.useCallback(async () => {
    try {
      setReply(await openLanApi.get());
    } catch {
      setReply(null);
    }
  }, []);
  React.useEffect(() => {
    refresh();
  }, [refresh]);

  if (!reply) return null;
  const toggle = async (on: boolean) => {
    setBusy(true);
    setError(null);
    try {
      await openLanApi.set(on);
    } catch (e) {
      setError(apiErrorMessage(e));
    } finally {
      await refresh();
      setBusy(false);
    }
  };
  return (
    <Section title={WORDS.title} desc={reply.on ? undefined : WORDS.off}>
      {error && <p role="alert" className="text-xs text-red-500 mb-2">{error}</p>}
      {reply.on && <p data-testid="open-lan-warning" className="text-xs text-amber-600 dark:text-amber-400 mb-3">{reply.warning}</p>}
      <button
        role="switch"
        aria-checked={reply.on}
        aria-label={WORDS.switch}
        disabled={busy || !reply.at_this_mac}
        onClick={() => toggle(!reply.on)}
        className={`px-2 py-1 rounded-md text-[11px] font-medium border transition-colors disabled:opacity-60 ${
          reply.on
            ? 'bg-blue-600/10 border-blue-500/40 text-blue-600 dark:text-blue-400'
            : 'border-slate-200 dark:border-white/10 text-slate-500'
        }`}
      >
        {reply.on ? '✓ ' : ''}{WORDS.switch}
      </button>
    </Section>
  );
};
