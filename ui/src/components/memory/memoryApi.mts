/**
 * The Memory tab's one door: `POST /api/memory/<verb>` with a JSON body,
 * carried over the data channel like every other `/api/*` call (the engine
 * applies the per-caller access rule). Nothing else in the UI names this path.
 *
 * Kept free of React and of `lib/api.ts` so node can load it under test.
 */

export type Tier = 'core' | 'semantic' | 'episodic';
/** The browser's tier tabs: everything, or one tier. */
export type TabKey = 'all' | Tier;

export const TYPES = ['fact', 'preference', 'decision', 'tried', 'fixed', 'learned', 'built'] as const;
export const ORIGINS = ['user', 'agent'] as const;

/** A row as the door returns it — the embedding vector is never kept. */
export interface MemoryRow {
  id: string;
  content: string;
  type: string;
  tier: Tier;
  from: string;
  scope?: string | null;
  /** A standing rule's one line: a row with one is in its scope's index. */
  summary?: string | null;
  /** `todo` / `active` / `waiting` = open, `close` = done or given up; absent = an ordinary row. */
  status?: 'todo' | 'active' | 'waiting' | 'close' | null;
  created_at?: string;
  updated_at?: string | null;
  occurred_at?: string | null;
  /** Search only: 0..1 relevance. */
  hybrid_score?: number;
  [field: string]: unknown;
}

/** The old rows to check, the same list `/linggen:solve` works through. */
export interface ToCheck { total: number; rows: MemoryRow[] }

export type TaskStatus = 'todo' | 'active' | 'waiting' | 'close';

/** A row a task names (`ops/tasks.rs` `link_item`): a task carries its
 *  status and a short title; any other row (a rule, a decision) its id alone. */
export interface TaskLink { id: string; status?: TaskStatus; title?: string }

/** One task as the store lists it (`ops/tasks.rs` `item`): every field here
 *  is decided there, the board only shows it. */
export interface TaskItem {
  id: string;
  status: TaskStatus;
  /** The first line. */
  title: string;
  /** The local day it was last written, `YYYY-MM-DD`. */
  touched: string;
  /** What holds now and what is left. */
  next?: string;
  /** What the person must do for a waiting task. */
  waiting_for?: string;
  /** The task's 开始 line as written, when it has one (`ops/tasks.rs` `item`). */
  starts?: string;
  /** Whether that start is met today; the store decides, the page only shows it. */
  ready?: boolean;
  /** The last `[date] …` line: what moved it last. */
  last?: string;
  scope?: string;
  links?: TaskLink[];
  /** An open task untouched this many days (two or more). */
  untouched_days?: number;
  /** The session that wrote it last (`ops/tasks.rs` `item`): its program
   *  (`claude-code`, `codex`, `linggen`; absent on an old row), its id, and
   *  when — `at` is an ISO time, `age` the store's own English words for it. */
  writer?: { host?: string | null; session: string; age: string; at: string };
}
export interface Tasks {
  total: number; tasks: TaskItem[]; more?: number;
  /** Asked with `brief`: the manager brief (`ops/tasks.rs` `brief_of`) — the account's saved
   *  words, else the store's default, which the page shows as a placeholder, never holds. */
  brief?: string; brief_is_default?: boolean;
}
/** The manager brief as the wall shows it. */
export interface Brief { text: string; isDefault: boolean }

/** The most tasks one list asks for (the store's own cap). */
export const TASKS_MAX = 1000;

export interface MemoryDay {
  date: string; state?: string; dreamed?: boolean; scanned?: boolean; rows: number; unjudged: number; past_ttl: number;
  harvested_at: string | null; remembered_at: string | null; judged: number; promoted: number | null; forgotten: number | null;
}
export interface MemoryDays {
  today: string; ttl_days: number; first_unscanned: string | null; first_undreamed: string | null; days: MemoryDay[];
}

export interface MemoryStats {
  total: number;
  per_tier: Record<Tier, number>;
  expired: number;
  disk_bytes: { total: number };
  last_remembered_at: string | null;
}

/** What narrows a read or a forget. Dates are `YYYY-MM-DD`. */
export interface Filter {
  type?: string;
  from?: string;
  until?: string;
}

export type Sort = 'newest' | 'oldest';
export const PAGE = 50;

// ── Errors ──────────────────────────────────────────────────────────────

/** The door answered with a refusal, or could not be reached. */
export class MemoryError extends Error {
  status: number;
  code: string;
  constructor(message: string, status: number, code: string) {
    super(message);
    this.name = 'MemoryError';
    this.status = status;
    this.code = code;
  }
  /** This viewer is not allowed memory. */
  get forbidden(): boolean {
    return this.status === 403;
  }
}

/** One plain line (≤ 20 words) for a failed call, `doing` as "read memory". */
export function describeError(e: unknown, doing: string): string {
  if (e instanceof MemoryError && e.forbidden) return 'This device is not allowed to open memory.';
  if (e instanceof MemoryError && e.status === 502) return 'Memory is not reachable right now.';
  const why = e instanceof Error ? e.message : String(e);
  return `Could not ${doing}: ${why}`.slice(0, 160);
}

// ── Transport ───────────────────────────────────────────────────────────

/** `v` without any embedding vector, at any depth (rows come inside
 *  `{action, fact}` and lists). */
export function withoutVectors<T>(v: T): T {
  if (Array.isArray(v)) return v.map(withoutVectors) as T;
  if (v === null || typeof v !== 'object') return v;
  const out: Record<string, unknown> = {};
  for (const [k, val] of Object.entries(v)) if (k !== 'vector') out[k] = withoutVectors(val);
  return out as T;
}

async function call<T>(verb: string, body: Record<string, unknown> = {}): Promise<T> {
  const res = await fetch(`/api/memory/${verb}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  const envelope = await res.json().catch(() => null);
  if (!res.ok || !envelope?.ok) {
    throw new MemoryError(envelope?.error ?? `HTTP ${res.status}`, res.status, envelope?.code ?? 'NETWORK');
  }
  return withoutVectors(envelope.data) as T;
}

// ── Request shapes ──────────────────────────────────────────────────────

/** Which table(s) a tab reads: `all` spans both; the others pin one (the
 *  semantic table holds core and long-term, told apart by `tier`). */
export function tabScope(tab: TabKey): Record<string, unknown> {
  if (tab === 'all') return {};
  if (tab === 'episodic') return { episodic: true };
  return { tier: tab, episodic: false };
}

function filterBody(f: Filter): Record<string, unknown> {
  const body: Record<string, unknown> = {};
  if (f.type) body.type = f.type;
  if (f.from) body.from = f.from;
  if (f.until) body.until = f.until;
  return body;
}

export function listBody(tab: TabKey, f: Filter, sort: Sort, offset: number): Record<string, unknown> {
  return { ...tabScope(tab), ...filterBody(f), sort, limit: PAGE, offset };
}

/** Search for people: every match ranked, never an empty list for a terse
 *  query (`min_score: 0` lifts the recall floor meant for the agents).
 *  `uncounted`: a person looking is no recall, and does not keep a row alive. */
export function searchBody(text: string, tab: TabKey, f: Filter): Record<string, unknown> {
  return { query: text, ...tabScope(tab), ...filterBody(f), limit: PAGE, min_score: 0, uncounted: true };
}

/** Where a forget or count looks: one table, with the tier that picks core or
 *  long-term inside the semantic table. */
export type Where = 'core' | 'semantic' | 'episodic';
/** `all` is every tier: each is asked on its own, because count and forget
 *  default to different tables when none is named. */
export type Reach = Where | 'all';

export function reachWhere(reach: Reach): Where[] {
  return reach === 'all' ? ['core', 'semantic', 'episodic'] : [reach];
}

/** Does a forget carry a filter the person chose (never just a tier)? */
export function isNarrowed(f: Filter): boolean {
  return Boolean(f.type || f.from || f.until);
}

export function whereBody(where: Where, f: Filter): Record<string, unknown> {
  return { ...tabScope(where), ...filterBody(f) };
}

/** What a new row is made of. */
export interface NewRow {
  content: string;
  tier: Tier;
  type: string;
  from: string;
  /** A directory the row is about; empty = about the person. */
  scope?: string;
}

export function addBody(row: NewRow): Record<string, unknown> {
  const body: Record<string, unknown> = {
    content: row.content, type: row.type, from: row.from,
  };
  // An add with no tier would land episodic: always name it. A long-term row
  // made on this page is the person's own hands: the store puts a row in
  // core or semantic only for that (or the dream), so say so.
  if (row.tier === 'episodic') body.episodic = true;
  else { body.tier = row.tier; body.user_directed = true; }
  if (row.scope && row.tier !== 'core') body.scope = row.scope;
  else body.global = true;
  return body;
}

/** The fields an edit can change; `null` clears a nullable one. The summary
 *  is not one: the page shows it read-only (the agent writes it, the dream fills a missing one). */
export interface Patch {
  content?: string;
  type?: string;
  from?: string;
  tier?: Tier;
  scope?: string | null;
  /** A task moved, or a row to check settled (`close`). */
  status?: TaskStatus;
  /** One line the store dates and adds under the text (`[today] …`): the
   *  reason a move to `todo` must carry. Goes without `content`. */
  log_line?: string;
}

export function updateBody(id: string, patch: Patch): Record<string, unknown> {
  // This page is the person's own hands: an edit here is directed by them,
  // which the store's guard on rewriting a user-voiced row asks to be told.
  const body: Record<string, unknown> = { id, user_directed: true };
  for (const key of ['content', 'type', 'from', 'tier', 'status', 'log_line'] as const) {
    if (patch[key] !== undefined) body[key] = patch[key];
  }
  if (patch.scope === null) body.clear_scope = true;
  else if (patch.scope !== undefined) body.scope = patch.scope;
  return body;
}

// ── The verbs ───────────────────────────────────────────────────────────

export const memory = {
  stats: () => call<MemoryStats>('stats'),
  days: () => call<MemoryDays>('days', {}),
  toCheck: () => call<ToCheck>('chains', { kind: 'solve', limit: 1000 }),
  /** The tasks: the open ones, or those with one status; `brief` adds the manager brief. */
  tasks: (status?: TaskStatus, brief = false) =>
    call<Tasks>('tasks', {
      ...(status ? { task_status: status } : {}), count: TASKS_MAX, ...(brief ? { brief: true } : {}),
    }),
  /** Save the manager brief; blank gives the default back. Answers what the store holds now. */
  saveBrief: async (text: string): Promise<Brief> => {
    const out = await call<{ brief: string; brief_is_default: boolean }>('task_brief', { text });
    return { text: out.brief, isDefault: out.brief_is_default };
  },
  get: (id: string) => call<MemoryRow | null>('get', { id }),

  list: (tab: TabKey, f: Filter, sort: Sort, offset: number) =>
    call<MemoryRow[]>('list', listBody(tab, f, sort, offset)),

  search: (text: string, tab: TabKey, f: Filter) =>
    call<MemoryRow[]>('search', searchBody(text, tab, f)),

  /** How many rows a filter reaches. */
  count: async (reach: Reach, f: Filter) => {
    const counts = await Promise.all(reachWhere(reach).map(async (w) =>
      (await call<{ count: number }>('count', whereBody(w, f))).count));
    return counts.reduce((a, b) => a + b, 0);
  },

  /** `merged` means a duplicate was found and this is the row that kept it.
   *  `null`: kept until memory's model has loaded — saved, no row yet. */
  add: async (row: NewRow) => {
    const out = await call<{ action: string; fact: MemoryRow }>('add', addBody(row));
    if (out.action === 'kept') return null;
    return { merged: out.action === 'merged', row: out.fact };
  },

  /** The row as saved; `null`: kept until memory's model has loaded. */
  update: async (id: string, patch: Patch) => {
    const out = await call<MemoryRow | { action: 'kept' }>('update', updateBody(id, patch));
    return 'action' in out && out.action === 'kept' ? null : out as MemoryRow;
  },

  /** Whether a row was removed: a missing id answers `removed: false`. */
  remove: async (id: string) => (await call<{ removed: boolean }>('delete', { id })).removed,

  /** Removes what a filter reaches. The server refuses an empty filter, and
   *  so does this: a forget needs a type, a source or a date. */
  forget: async (reach: Reach, f: Filter) => {
    if (!isNarrowed(f)) throw new MemoryError('Pick a type, a source or a date first.', 400, 'BAD_REQUEST');
    let removed = 0;
    for (const w of reachWhere(reach)) {
      removed += (await call<{ removed: number }>('forget', whereBody(w, f))).removed;
    }
    return removed;
  },
};
