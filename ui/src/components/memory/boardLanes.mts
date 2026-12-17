/**
 * The task wall's columns (`doc/memory-spec.md` § Decided 2026-12-11, Board).
 * Pure, so node can test it. What a task says — title, next step, last line,
 * links, "untouched" — is decided by the store (`ops/tasks.rs` `item`); here
 * it is only placed and worded. The long-term rows to check are not tasks:
 * they have their own lane, read from the same list `/linggen:solve` works.
 */

import type { MemoryRow, TaskItem, TaskLink, TaskStatus } from './memoryApi.mts';
import { datedLine, namedRows, relAge, textAndLog } from './memoryFormat.mts';

/** `waiting` (等你) comes first: what the person must answer, try or do. */
export type Lane = 'waiting' | 'todo' | 'active' | 'check' | 'close';
export const LANES: readonly Lane[] = ['waiting', 'todo', 'active', 'check', 'close'];

/** Each lane's name, as the wall's column heads and the home card word it. */
export const LANE_LABEL: Record<Lane, string> = {
  waiting: 'Waiting for you',
  todo: 'To do',
  active: 'In progress',
  check: 'To check · long-term',
  close: 'Done',
};

/** Where Settings → Memory opens the wall: at a lane, or on one card. */
export interface WallTarget { lane?: Lane; card?: string }

/** How far back the done column looks, in days (today counts as one). */
export const DONE_DAYS = 7;

/** Who holds an `active` task: the program of its last writer, the first
 *  characters of its session, and when it last wrote (ISO time). */
export interface Holder { program: string; session: string; at: string }

/** An active task nobody has written to for this long may have no one on it. */
export const IDLE_HOLDER_MS = 24 * 3_600_000;

const PROGRAMS: Record<string, string> = { 'claude-code': 'Claude Code', codex: 'Codex', linggen: 'Linggen' };

/** The holder of a task, from the store's `writer`; none when it says none or
 *  its time is unreadable. The page only shows it — the store decides who holds. */
export function holderOf(t: TaskItem): Holder | undefined {
  const w = t.writer;
  if (!w || Number.isNaN(Date.parse(w.at))) return undefined;
  const host = w.host?.trim() ?? '';
  return { program: PROGRAMS[host] ?? host, session: w.session.slice(0, 8), at: w.at };
}

/** How long ago the holder wrote, as the Memory tab words every time
 *  (`relAge`: `12m ago`, `3h ago`), and whether that is more than a day —
 *  long enough that no one may be working on it. */
export function holderAge(holder: Holder, now: number = Date.now()): { age: string; idle: boolean } {
  return { age: relAge(holder.at, now), idle: now - Date.parse(holder.at) > IDLE_HOLDER_MS };
}

/** One card, whichever lane it is in. */
export interface Card {
  id: string;
  lane: Lane;
  title: string;
  next?: string;
  waitingFor?: string;
  /** A todo that cannot start yet: its 开始 line's value (the card is greyed). */
  notYet?: string;
  /** The last dated line, as `MM-DD · what`. */
  why?: string;
  scope?: string;
  /** A task's links, as the store answers them (status on the linked tasks). */
  links: TaskLink[];
  /** A row to check: the rows its doubt names, by id alone — its list
   *  (`chains`) says nothing of what they are, so they are not sorted. */
  about?: string[];
  /** Days untouched, set only when the store marks it (two or more). */
  untouched?: number;
  /** The person's own words (a row to check written by them). */
  theirs?: boolean;
  /** The local day it was last written, `YYYY-MM-DD`. */
  touched?: string;
  /** An active task's holder: which session is working it. */
  holder?: Holder;
}

export interface Board {
  lanes: Record<Lane, Card[]>;
  /** Every directory the cards are filed under, for the filter. */
  scopes: string[];
}

/** `[2026-12-11 13:25] reviewed; …` → `12-11 13:25 · reviewed; …`; a day-only
 *  line → `12-11 · reviewed; …`; any other text as it is. */
export function reasonLine(line: string | undefined): string | undefined {
  const text = line?.trim();
  if (!text) return undefined;
  const dated = datedLine(text);
  return dated ? `${dated.date.slice(5)}${dated.time ? ` ${dated.time}` : ''} · ${dated.text}` : text;
}

export function taskCard(t: TaskItem): Card {
  return {
    id: t.id,
    lane: t.status,
    title: t.title,
    next: t.next,
    waitingFor: t.status === 'waiting' ? t.waiting_for : undefined,
    notYet: t.status === 'todo' && t.ready === false ? t.starts : undefined,
    why: reasonLine(t.last),
    scope: t.scope,
    links: t.links ?? [],
    untouched: t.status !== 'close' && t.status !== 'waiting' && t.untouched_days ? t.untouched_days : undefined,
    touched: t.touched,
    holder: t.status === 'active' ? holderOf(t) : undefined,
  };
}

/** A long-term row to check: its first line, its doubt (the last dated
 *  line), the rows that doubt is about. */
export function checkCard(row: MemoryRow): Card {
  const { text, log } = textAndLog(row.content);
  const stored = Array.isArray(row.links) ? (row.links as string[]) : [];
  return {
    id: row.id,
    lane: 'check',
    title: text.split('\n')[0]?.trim() || row.content.trim().split('\n')[0] || '',
    why: reasonLine(log[log.length - 1]),
    scope: row.scope ?? undefined,
    links: [],
    about: [...new Set([...stored, ...namedRows(log, row.id)])],
    theirs: row.from === 'user',
  };
}

/** A card's links as it shows them (Hanli 2026-12-13, row dW9S5kvTso):
 *  the linked tasks first, each with its status; the other rows — rules,
 *  decisions, facts — folded into one line. Which is which is the store's
 *  answer (a link with a status is a task), never guessed here. */
export function linkGroups(links: TaskLink[]): { tasks: (TaskLink & { status: TaskStatus })[]; folded: TaskLink[] } {
  const tasks = links.filter((l): l is TaskLink & { status: TaskStatus } => !!l.status);
  return { tasks, folded: links.filter((l) => !l.status) };
}

/** The folded line's words: `{n} more rules and decisions`. */
export function foldedLine(n: number): string {
  return n === 1 ? '1 more rule or decision' : `${n} more rules and decisions`;
}

/** `YYYY-MM-DD` of a local day `back` days before `today`. */
export function dayBefore(today: string, back: number): string {
  const [y, m, d] = today.split('-').map(Number);
  const at = new Date(y, m - 1, d - back);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}`;
}

/** The local day of `now`, `YYYY-MM-DD`. */
export function localDay(now: Date = new Date()): string {
  return dayBefore(`${now.getFullYear()}-${now.getMonth() + 1}-${now.getDate()}`, 0);
}

/** Is `dir` the filter's directory or under it? No filter: every card. */
export function inScope(dir: string | undefined, filter: string | null): boolean {
  if (!filter) return true;
  return !!dir && (dir === filter || dir.startsWith(`${filter.replace(/\/+$/, '')}/`));
}

/** Does the card hold the searched text — its id, or the words the wall
 *  shows (title, what holds now, what is waited for, the last line)? Case is
 *  ignored; an empty search keeps every card. */
export function matchesSearch(card: Card, search: string): boolean {
  const q = search.trim().toLowerCase();
  if (!q) return true;
  return [card.id, card.title, card.next, card.waitingFor, card.why]
    .some((text) => !!text && text.toLowerCase().includes(q));
}

/** A whole row id, as the store makes them: open it even when its card is not on the wall. */
export const looksLikeId = (text: string): boolean => /^[A-Za-z0-9]{10}$/.test(text.trim());

/** The wall: open tasks in their lanes, the rows to check, the tasks done in
 *  the last {@link DONE_DAYS} days; `filter` keeps one directory's cards;
 *  `search` keeps the cards that hold it ({@link matchesSearch}) and, while
 *  set, the done lane holds every closed task read, not only this week's. */
export function buildBoard(
  open: TaskItem[],
  closed: TaskItem[],
  checks: MemoryRow[],
  today: string,
  filter: string | null = null,
  search = '',
): Board {
  const since = search.trim() ? '' : dayBefore(today, DONE_DAYS - 1);
  const all = [
    ...open.filter((t) => t.status !== 'close').map(taskCard),
    ...closed.filter((t) => t.status === 'close' && t.touched >= since).map(taskCard),
    ...checks.map(checkCard),
  ];
  const scopes = [...new Set(all.map((c) => c.scope).filter((s): s is string => !!s))].sort();
  const lanes: Record<Lane, Card[]> = { waiting: [], todo: [], active: [], check: [], close: [] };
  for (const card of all) if (inScope(card.scope, filter) && matchesSearch(card, search)) lanes[card.lane].push(card);
  return { lanes, scopes };
}

/** The open lanes the home card counts, in the order it lists their rows. */
export type OpenLane = 'waiting' | 'active' | 'todo';
export const GLANCE_LANES: readonly OpenLane[] = ['waiting', 'active', 'todo'];

export interface Glance {
  counts: Record<OpenLane, number>;
  rows: { id: string; title: string; lane: OpenLane; holder?: Holder }[];
}

/** What the home card shows of the wall: the wall's own lanes, counted, and
 *  every open task (waiting first, then active, then todo); the card scrolls them.
 *  The only place the card groups tasks; it asks {@link buildBoard}. */
export function wallGlance(open: TaskItem[], today: string = localDay()): Glance {
  const { lanes } = buildBoard(open, [], [], today);
  const rows = GLANCE_LANES
    .flatMap((lane) => lanes[lane].map((c) => ({ id: c.id, title: c.title, lane, holder: c.holder })));
  return {
    counts: { waiting: lanes.waiting.length, active: lanes.active.length, todo: lanes.todo.length },
    rows,
  };
}

/** Directory names as short as tells them apart: each relative to the folder
 *  all of them share (`skills/lingjing`), one alone by its own name. */
export function scopeNames(scopes: string[]): Record<string, string> {
  const parts = scopes.map((s) => s.replace(/\/+$/, '').split('/'));
  let shared = 0;
  if (parts.length > 1) {
    const shortest = Math.min(...parts.map((p) => p.length));
    while (shared < shortest - 1 && parts.every((p) => p[shared] === parts[0][shared])) shared += 1;
  } else if (parts.length === 1) {
    shared = parts[0].length - 1;
  }
  const out: Record<string, string> = {};
  scopes.forEach((s, i) => { out[s] = parts[i].slice(shared).join('/') || s; });
  return out;
}

/** Where a task may be moved from its lane, in menu order. A move to `todo`
 *  must say why (the store refuses it without a new dated line). */
export function movesFrom(lane: Lane): TaskStatus[] {
  switch (lane) {
    case 'waiting': return ['todo', 'active', 'close'];
    case 'todo': return ['active', 'close'];
    case 'active': return ['todo', 'close'];
    case 'close': return ['todo'];
    case 'check': return [];
  }
}

/** A move that needs a reason line (the store refuses todo and waiting
 *  without one). From 等你, the line is the person's answer. */
export const needsReason = (to: TaskStatus): boolean => to === 'todo' || to === 'waiting';

/** The lane a card's dialog shows: the status it just read from the store, so a
 *  wall that has not reloaded never labels it wrong; a row to check stays one. */
export function detailLane(card: Card | undefined, row: MemoryRow | null | undefined): Lane | undefined {
  if (card?.lane === 'check') return 'check';
  if (row?.tier === 'episodic' && row.status) return row.status;
  return card?.lane;
}
