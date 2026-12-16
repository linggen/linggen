export type NotReady = 'not_signed_in' | 'sign_in_expired' | 'provider_sign_in' | 'no_key' | 'usage_limit' | 'rate_limited' | 'quota_used_up' | 'provider_failing';
import type { Way } from './providers.mts';

export type UseSource = { way: Way; provider?: string; size_gb?: number; free?: boolean };
/** A local lane's fetch, as the engine decides it (runtime.rs `LaneFetch`). */
export type LaneFetch =
  | { state: 'waiting' }
  | { state: 'downloading'; done_bytes?: number; total_bytes?: number; note?: string }
  | { state: 'failed'; reason: string };
/** A local option not yet on this Mac: what it needs, what this Mac has, why not, its fetch (runtime.rs `LaneView`). */
export type LaneView = {
  needs_memory_gb: number; needs_disk_gb: number; memory_gb: number; disk_free_gb: number | null;
  refused?: string; fetch?: LaneFetch;
};
export type UseOption = { id: string; name: string; source: UseSource; model_id?: string; state: 'ready' | 'download' | 'no_key' | 'signed_out' | 'unavailable'; reason?: NotReady; lane?: LaneView };
export type UseRow = { choice: string | null; effective: string | null; options: UseOption[] };
export type Uses = Record<'chat' | 'speak' | 'voice' | 'hear', UseRow> & {
  effort: Record<string, UseRow>;
  chain: string[];
  /** The model the engine falls to after the chain (`model_choice::last_resort`); absent when switching is off. */
  last_resort?: string;
  model_fallback: boolean;
};
export type UseEdit = { use: 'chat' | 'voice'; choice: string }
  | { use: 'effort'; model: string; choice: string }
  | { use: 'chat_fallbacks'; choices: string[] }
  | { use: 'model_fallback'; enabled: boolean }
  | { use: 'speak'; choice: string | null };
