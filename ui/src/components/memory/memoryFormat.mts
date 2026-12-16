/** How the Memory tab words a row's facts. Pure, so node can test it. */

import type { Tier } from './memoryApi.mts';

const MINUTE = 60_000;
const UNITS: [string, number][] = [['mo', 30 * 86_400_000], ['w', 7 * 86_400_000], ['d', 86_400_000], ['h', 3_600_000], ['m', MINUTE]];

/** "3d ago" from an ISO time; empty when there is none. */
export function relAge(iso: string | null | undefined, now = Date.now()): string {
  const t = iso ? Date.parse(iso) : NaN;
  if (Number.isNaN(t)) return '';
  const delta = Math.max(0, now - t);
  const unit = UNITS.find(([, ms]) => delta >= ms);
  return unit ? `${Math.floor(delta / unit[1])}${unit[0]} ago` : 'just now';
}

export function fmtBytes(b: number): string {
  if (b >= 1e9) return `${(b / 1e9).toFixed(1)} GB`;
  if (b >= 1e6) return `${(b / 1e6).toFixed(1)} MB`;
  return `${Math.round(b / 1e3)} KB`;
}

/** A directory as people read it: `~/…` under a home folder. */
export function shortPath(p: string | null | undefined): string {
  return String(p ?? '').replace(/^\/(Users|home)\/[^/]+/, '~');
}

/** The tier as the tabs name it. */
export function tierLabel(t: Tier | string | undefined): string {
  return t === 'semantic' ? 'Long-term' : t === 'core' ? 'About you' : t === 'episodic' ? 'Episodic' : '';
}

/** The first line or so of a row, for the list. */
export function preview(content: string, max = 220): string {
  const flat = content.replace(/\s+/g, ' ').trim();
  return flat.length > max ? `${flat.slice(0, max - 1)}…` : flat;
}

/** The language the page is in (`lib/i18n` sets it on <html>), as a date locale;
 *  undefined = the browser's own. */
export function uiLocale(): string | undefined {
  return typeof document !== 'undefined' && document.documentElement.lang === 'zh-Hans' ? 'zh-CN' : undefined;
}

const ROW_WORDS: Record<string, string> = {
  fact: '事实', preference: '偏好', decision: '决定', tried: '试过', fixed: '修复', learned: '心得', built: '完成',
  user: '用户', agent: '智能体',
};

export function rowWord(value: string): string {
  return uiLocale() === 'zh-CN' ? ROW_WORDS[value] ?? value : value;
}

/** "1 row", "3 rows". */
export function rowCount(n: number): string {
  return `${n} row${n === 1 ? '' : 's'}`;
}

/** A local calendar day as a short readable date, or the original text. */
export function fmtTime(iso: string | null | undefined): string {
  const t = iso ? new Date(iso) : null;
  return t && !Number.isNaN(t.getTime()) ? t.toLocaleString(uiLocale()) : '';
}

/** A dated line of a row's log: `[2026-12-16 13:25] text`, or the day-only
 *  `[2026-12-04] text` an older row keeps. The one reader of that form (the
 *  store's own is `settle::log_line` in ling_mem; it writes the hour). */
export function datedLine(line: string): { date: string; time?: string; text: string } | undefined {
  const m = /^\[(\d{4}-\d{2}-\d{2})(?: (\d{2}:\d{2}))?\]\s*(.*)$/.exec(line);
  return m ? { date: m[1], time: m[2], text: m[3] } : undefined;
}

/** A row to check in two parts: what it says, and the dated lines the store
 *  wrote under it (`[2026-12-04 10:30] …`) — its doubt is the last of them. */
export function textAndLog(content: string): { text: string; log: string[] } {
  const lines = content.split('\n');
  const dated = (line: string) => datedLine(line) !== undefined;
  return { text: lines.filter((l) => !dated(l)).join('\n').trim(), log: lines.filter(dated) };
}

/** The other rows a doubt names: words shaped like a row's id (ten letters
 *  and digits, not a plain word). */
export function namedRows(log: string[], own: string): string[] {
  const words = log.join(' ').match(/\b[A-Za-z0-9]{10}\b/g) ?? [];
  return [...new Set(words)].filter((w) => w !== own && /[A-Z0-9]/.test(w.slice(1)) && /[a-z]/.test(w));
}
