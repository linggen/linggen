import { useEffect, useState } from 'react';
import { apiGet } from '../lib/api';

export type CodexWindow = { used_percent: number; limit_window_seconds: number; reset_at?: number };
type Usage = { rate_limit?: { primary_window?: CodexWindow | null; secondary_window?: CodexWindow | null } | null; credits?: { balance?: string | number | null } | null };

// Share requests across the chat and model rows.
let pending: Promise<Usage | null> | undefined;
let cached: Usage | null = null;
let fetchedAt = 0;
function readUsage(): Promise<Usage | null> {
  if (Date.now() - fetchedAt < 60_000) return Promise.resolve(cached);
  if (!pending) {
    pending = apiGet<Usage>('/api/auth/codex/usage').catch(() => null).then(value => {
      cached = value;
      fetchedAt = Date.now();
      pending = undefined;
      return value;
    });
  }
  return pending;
}

/** The account's allowance windows as the engine reports them, kept fresh (one shared request); empty until known. */
export function useCodexUsage(enabled = true): { windows: CodexWindow[]; credits: string | number | null } {
  const [usage, setUsage] = useState<Usage | null>(cached);
  useEffect(() => {
    if (!enabled) return;
    let alive = true;
    const refresh = () => { void readUsage().then(value => { if (alive) setUsage(value); }); };
    refresh();
    const timer = window.setInterval(refresh, 60_000);
    return () => { alive = false; window.clearInterval(timer); };
  }, [enabled]);
  const windows = [usage?.rate_limit?.primary_window, usage?.rate_limit?.secondary_window]
    .filter((w): w is CodexWindow => !!w && typeof w.used_percent === 'number');
  return { windows, credits: usage?.credits?.balance ?? null };
}

