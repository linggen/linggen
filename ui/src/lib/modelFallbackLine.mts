import type { FallbackReason } from '../types/generated/FallbackReason';

/**
 * What the chat and the status line say when a turn runs on another model than
 * the one asked for. The engine sends the kind (`FallbackReason`) and the two
 * names the model picker shows; the words are the page's, in the person's
 * language. English is the key of the string table (strings-zh.ts), as
 * everywhere on the page. The engine's own English line is
 * `FallbackReason::sentence` — keep the two in step.
 */
export const FALLBACK_LINE: Record<FallbackReason, string> = {
  rate_limited: '{preferred} is rate-limited; this turn uses {actual}',
  stalled: '{preferred} stopped answering; this turn uses {actual}',
  not_configured: '{preferred} is not set up on this machine; this turn uses {actual}',
  not_shared: '{preferred} is not shared in this room; this turn uses {actual}',
  unavailable: '{preferred} is unavailable; this turn uses {actual}',
};

export const FALLBACK_STATUS = 'Fallback: {actual}';

type Say = (english: string) => string | null;

function fill(template: string, say: Say, names: { preferred: string; actual: string }): string {
  const words = say(template) ?? template;
  return words.replace(/\{(preferred|actual)\}/g, (_, key: 'preferred' | 'actual') => names[key]);
}

export interface FallbackFacts {
  preferred_model: string;
  actual_model: string;
  preferred_name?: string;
  actual_name?: string;
  reason: FallbackReason;
}

/** The model's name as the picker shows it; the id only if the engine sent no name. */
function names(data: FallbackFacts) {
  return {
    preferred: data.preferred_name || data.preferred_model || 'model',
    actual: data.actual_name || data.actual_model || 'model',
  };
}

/** The chat line. An unknown kind (a newer engine) reads as "unavailable". */
export function fallbackLine(data: FallbackFacts, say: Say): string {
  return fill(FALLBACK_LINE[data.reason] ?? FALLBACK_LINE.unavailable, say, names(data));
}

/** The status line while the turn runs. */
export function fallbackStatus(data: FallbackFacts, say: Say): string {
  return fill(FALLBACK_STATUS, say, names(data));
}
