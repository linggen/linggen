import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { promptDialog } from '../../lib/confirmDialog';
import { ItemMenu, useLongPress, type ItemVerb } from '../ItemMenu';
import { startSolve } from './dreamApi.mts';
import { OpenRun } from './OpenRun';
import { describeError, memory, MemoryError, type MemoryRow, type TaskItem, type TaskStatus } from './memoryApi.mts';
import { LANES, LANE_LABEL, buildBoard, foldedLine, linkGroups, localDay, movesFrom, needsReason, scopeNames, type Card, type Lane, type WallTarget } from './boardLanes.mts';
import { textAndLog } from './memoryFormat.mts';
import { STATUS_DOT, ghostBtn, inputCls, primaryBtn } from './memoryStyle';

/** What the wall is read from: the store's two task lists and the rows to check. */
interface Source { open: TaskItem[]; closed: TaskItem[]; checks: MemoryRow[] }

/** A lane shows this many cards before a "more" line. Open tasks show all. */
const FOLDED = 5;

const HEAD: Record<Lane, { label: string; word: string; cls: string }> = {
  waiting: { label: LANE_LABEL.waiting, word: 'waiting', cls: 'text-amber-700 dark:text-amber-400' },
  todo: { label: LANE_LABEL.todo, word: 'todo', cls: 'text-blue-700 dark:text-blue-400' },
  active: { label: LANE_LABEL.active, word: 'active', cls: 'text-emerald-700 dark:text-emerald-400' },
  check: { label: LANE_LABEL.check, word: '', cls: 'text-amber-700 dark:text-amber-400' },
  close: { label: LANE_LABEL.close, word: 'close', cls: 'text-slate-500 dark:text-slate-400' },
};
const EDGE: Record<Lane, string> = {
  waiting: 'border-l-amber-500',
  todo: 'border-l-blue-600',
  active: 'border-l-emerald-700',
  check: 'border-l-amber-600',
  close: 'border-l-slate-300 dark:border-l-slate-600 opacity-60',
};
const MOVE_WORD: Record<TaskStatus, string> = { todo: 'Back to to do', active: 'Start', waiting: 'Wait for me', close: 'Mark done' };
/** From 等你, a move to todo hands the task back to Ling with the answer. */
const moveWord = (lane: Lane, to: TaskStatus): string => (lane === 'waiting' && to === 'todo' ? 'Hand back to Ling' : MOVE_WORD[to]);

/** Settings → Memory → Task wall: the person's open tasks, the long-term rows
 *  memory doubts, and what was done this week (`doc/memory-spec.md` § Board). */
export const MemoryBoard: React.FC<{ canOpenRun: boolean; onSettled: () => void; target?: WallTarget }> = ({ canOpenRun, onSettled, target }) => {
  const [source, setSource] = useState<Source | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [filter, setFilter] = useState<string | null>(null);
  const [notice, setNotice] = useState('');
  const [run, setRun] = useState<string | null>(null);
  const [solving, setSolving] = useState(false);
  // The home card opens the wall on a card (its detail) or at a lane (scrolled to).
  const [detail, setDetail] = useState<{ id: string; rewrite: boolean } | null>(target?.card ? { id: target.card, rewrite: false } : null);
  const mounted = useRef(false);
  const timer = useRef<ReturnType<typeof setInterval> | null>(null);
  const stop = useCallback(() => { if (timer.current) clearInterval(timer.current); timer.current = null; }, []);

  const load = useCallback(async () => {
    try {
      const [open, closed, checks] = await Promise.all([memory.tasks(), memory.tasks('close'), memory.toCheck()]);
      if (!mounted.current) return;
      setSource({ open: open.tasks, closed: closed.tasks, checks: checks.rows });
      setError(null);
    } catch (e) { if (mounted.current) setError(e); }
  }, []);
  useEffect(() => { mounted.current = true; void load(); return () => { mounted.current = false; stop(); }; }, [load, stop]);

  const arrived = useRef(false);
  const loaded = source !== null;
  useEffect(() => {
    if (!loaded || arrived.current) return;
    arrived.current = true;
    if (target?.lane && !target.card) document.querySelector(`[data-testid="board-lane-${target.lane}"]`)?.scrollIntoView?.({ block: 'start', behavior: 'smooth' });
  }, [loaded, target]);

  const board = useMemo(() => source && buildBoard(source.open, source.closed, source.checks, localDay(), filter), [source, filter]);
  const names = useMemo(() => scopeNames(board?.scopes ?? []), [board]);

  const act = async (doing: string, work: () => Promise<unknown>) => {
    setNotice('');
    try { await work(); } catch (e) { setNotice(describeError(e, doing)); }
    void load();
  };
  const move = (card: Card, to: TaskStatus) => act('move the task', async () => {
    if (!needsReason(to)) { await memory.update(card.id, { status: to }); return; }
    const why = (await promptDialog(card.lane === 'waiting' ? 'Your answer, for Ling' : 'Why is it to do again?'))?.trim();
    if (why) await memory.update(card.id, { status: to, log_line: why });
  });
  const settle = (card: Card) => act('close the row', async () => { await memory.update(card.id, { status: 'close' }); onSettled(); });
  const solve = async () => {
    setSolving(true); setNotice(''); setRun(null);
    try {
      const session = await startSolve();
      if (!mounted.current) return;
      setRun(session); setNotice('Solve started.'); void load(); stop();
      const until = Date.now() + 180_000;
      timer.current = setInterval(() => { if (Date.now() >= until) { stop(); return; } void load(); }, 5000);
    } catch (e) { if (mounted.current) setNotice(e instanceof Error ? e.message : 'Could not start solve.'); }
    finally { if (mounted.current) setSolving(false); }
  };

  const verbsFor = (card: Card): ItemVerb[] => {
    const open: ItemVerb = { label: 'Open', run: () => setDetail({ id: card.id, rewrite: false }) };
    if (card.lane === 'check') {
      return [open,
        { label: 'Rewrite', run: () => setDetail({ id: card.id, rewrite: true }) },
        { label: 'Close it', run: () => settle(card) }];
    }
    return [open, ...movesFrom(card.lane).map((to) => ({ label: moveWord(card.lane, to), run: () => move(card, to) }))];
  };

  if (error != null && !source) {
    return (
      <div role="alert" className="text-xs text-red-600 dark:text-red-400" data-testid="memory-subview-tasks">
        {describeError(error, 'read the tasks')}
        {!(error instanceof MemoryError && error.forbidden) && <button className={ghostBtn} onClick={load}>Try again</button>}
      </div>
    );
  }
  if (!board) return <p className="text-xs text-slate-500" data-testid="memory-subview-tasks">Loading…</p>;
  const { lanes } = board;
  const cardProps = { names, verbsFor, onOpen: (id: string) => setDetail({ id, rewrite: false }) };
  // One button, shown at the top and the foot of the check lane (Hanli 2026-12-13: a long lane hides the foot one).
  const handOff = <button className="px-2 py-0.5 rounded-md border border-amber-600 text-amber-700 dark:text-amber-400 text-xs disabled:opacity-40" disabled={solving} onClick={solve}>Let Ling handle it</button>;

  return (
    <div className="space-y-3 @container" data-testid="memory-subview-tasks">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <p className="text-xs text-slate-500 dark:text-slate-400 flex flex-wrap gap-x-2" data-testid="board-summary">
          <span><span>Waiting for you</span> <b className="text-amber-700 dark:text-amber-400">{lanes.waiting.length}</b></span><span>·</span>
          <span><span>To do</span> <b className="text-slate-800 dark:text-slate-100">{lanes.todo.length}</b></span><span>·</span>
          <span><span>In progress</span> <b className="text-slate-800 dark:text-slate-100">{lanes.active.length}</b></span><span>·</span>
          <span><span>To check</span> <b className="text-slate-800 dark:text-slate-100">{lanes.check.length}</b></span><span>·</span>
          <span><span>Done this week</span> <b className="text-slate-800 dark:text-slate-100">{lanes.close.length}</b></span>
        </p>
        {board.scopes.length > 1 && (
          <div className="flex flex-wrap gap-1.5 @4xl:ml-auto" role="group" aria-label="Folder">
            <Chip on={filter === null} onClick={() => setFilter(null)}>All folders</Chip>
            {board.scopes.map((s) => <Chip key={s} on={filter === s} onClick={() => setFilter(s)} title={s} raw>{names[s]}</Chip>)}
          </div>
        )}
      </div>
      {notice && <div role="status" className="flex items-center gap-2 text-xs text-slate-500"><span>{notice}</span>{canOpenRun && run && <OpenRun sessionId={run} />}</div>}

      <div className="grid grid-cols-1 @xl:grid-cols-2 @4xl:grid-cols-5 gap-3 items-start">
        {LANES.map((lane) => (
          <Column key={lane} lane={lane} count={lanes[lane].length}>
            {lane === 'check' && <p className="text-[11px] text-slate-500 dark:text-slate-400 -mt-1 mb-2 mx-1">Long-term rows to check: conflicts, maybe out of date. Not tasks; close each once checked.</p>}
            {lane === 'check' && lanes.check.length > 0 && <div className="flex justify-center mb-2">{handOff}</div>}
            <Folded cards={lanes[lane]} fold={lane === 'check' || lane === 'close'}
              render={(card) => <BoardCard key={card.id} card={card} {...cardProps}
                onClose={lane === 'check' ? () => settle(card) : undefined}
                onRewrite={lane === 'check' ? () => setDetail({ id: card.id, rewrite: true }) : undefined} />} />
            {lane === 'check' && lanes.check.length > 0 && <div className="flex justify-center pt-1">{handOff}</div>}
            {lanes[lane].length === 0 && <p className="text-[11px] text-slate-400 text-center py-2">{EMPTY[lane]}</p>}
          </Column>
        ))}
      </div>
      {detail && <Detail key={`${detail.id}-${detail.rewrite}`} id={detail.id} rewrite={detail.rewrite}
        onClose={() => setDetail(null)}
        onSaved={() => { setDetail(null); onSettled(); void load(); }} />}
    </div>
  );
};

const EMPTY: Record<Lane, string> = {
  waiting: 'Nothing for you now.',
  todo: 'Nothing waiting.',
  active: 'Nothing in progress.',
  check: 'No old rows to check.',
  close: 'Nothing done this week.',
};

const Chip: React.FC<{ on: boolean; onClick: () => void; title?: string; raw?: boolean; children: React.ReactNode }> = ({ on, onClick, title, raw, children }) => (
  <button type="button" title={title} data-no-i18n={raw || undefined} onClick={onClick}
    className={`px-2.5 py-0.5 rounded-full border text-xs ${on ? 'border-emerald-700 text-emerald-700 dark:border-emerald-400 dark:text-emerald-400' : 'border-slate-200 dark:border-white/10 text-slate-500 dark:text-slate-400 bg-white dark:bg-transparent'}`}>
    {children}
  </button>
);

const Column: React.FC<{ lane: Lane; count: number; children: React.ReactNode }> = ({ lane, count, children }) => {
  const head = HEAD[lane];
  return (
    <section className="rounded-xl bg-stone-100 dark:bg-white/5 p-2.5" data-testid={`board-lane-${lane}`}>
      <h3 className={`flex items-baseline justify-between text-xs font-bold mx-1 mb-2.5 ${head.cls}`}>
        <span><span>{head.label}</span>{head.word && <span data-no-i18n className="ml-1 font-normal opacity-70">{head.word}</span>}</span>
        <span className="font-normal text-slate-500 dark:text-slate-400">{count}{lane === 'close' && <span> · <span>this week</span></span>}</span>
      </h3>
      {children}
    </section>
  );
};

/** A long lane shows its first cards and a line to unfold the rest. */
const Folded: React.FC<{ cards: Card[]; fold: boolean; render: (card: Card) => React.ReactNode }> = ({ cards, fold, render }) => {
  const [all, setAll] = useState(false);
  const shown = fold && !all ? cards.slice(0, FOLDED) : cards;
  const rest = cards.length - shown.length;
  return (
    <>
      {shown.map(render)}
      {rest > 0 && <button type="button" className="block w-full text-center text-xs text-slate-500 py-1 hover:underline" onClick={() => setAll(true)}>{`${rest} more cards`}</button>}
    </>
  );
};

interface CardProps {
  card: Card;
  names: Record<string, string>;
  verbsFor: (card: Card) => ItemVerb[];
  onOpen: (id: string) => void;
  /** A row to check: the two answers shown on the card. */
  onClose?: () => void;
  onRewrite?: () => void;
}

const BoardCard: React.FC<CardProps> = ({ card, names, verbsFor, onOpen, onClose, onRewrite }) => {
  const [menu, setMenu] = useState(false);
  const [rules, setRules] = useState(false);
  const press = useLongPress(() => setMenu(true));
  const done = card.lane === 'close';
  const links = linkGroups(card.links);
  // A long card folds: title 3 lines, next and reason 2 each; 「展开」 shows it all (Hanli 2026-12-13).
  const [full, setFull] = useState(false);
  const [long, setLong] = useState(false);
  const textRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const clamped = textRef.current?.querySelectorAll<HTMLElement>('[data-clamp]') ?? [];
    setLong(full || [...clamped].some((el) => el.scrollHeight > el.clientHeight + 1));
  }, [full, card.title, card.next, card.why]);
  const clamp = (lines: 2 | 3) => (full ? '' : lines === 3 ? 'line-clamp-3' : 'line-clamp-2');
  return (
    <article {...press} data-testid="board-card" data-lane={card.lane}
      className={`group relative mb-2 rounded-lg border border-stone-200 dark:border-white/10 border-l-[3px] bg-white dark:bg-slate-900 px-2.5 py-2 cursor-pointer select-none ${EDGE[card.lane]}`}
      onClick={() => onOpen(card.id)}>
      <div ref={textRef}>
      <div className="flex items-start gap-1">
        <p data-no-i18n data-clamp className={`flex-1 min-w-0 text-[13px] font-semibold leading-snug text-slate-800 dark:text-slate-100 break-words ${clamp(3)}`}>{card.title}</p>
        <ItemMenu verbs={verbsFor(card)} open={menu} setOpen={setMenu} />
      </div>
      {card.next && !done && <p data-clamp className={`mt-1 text-xs text-slate-700 dark:text-slate-200 break-words ${clamp(2)}`}><span className="text-slate-400">Next</span> · <span data-no-i18n>{card.next}</span></p>}
      {card.why && !done && <p data-clamp className={`mt-0.5 text-[11.5px] text-slate-500 dark:text-slate-400 break-words ${clamp(2)}`}><span>Reason</span> · <span data-no-i18n>{card.why}</span></p>}
      {long && (
        <button type="button" data-testid="board-card-fold" aria-expanded={full} className="mt-0.5 text-[11px] text-blue-600 dark:text-blue-400 hover:underline"
          onClick={(e) => { e.stopPropagation(); setFull(!full); }}>{full ? 'Show less' : 'Show all'}</button>
      )}
      </div>
      {(onClose || onRewrite) && (
        <p className="mt-1 flex flex-wrap items-center gap-1 text-[11.5px] text-amber-700 dark:text-amber-400">
          <span>Your call</span> ·
          {onClose && <button type="button" className="px-1.5 rounded border border-amber-600/60 hover:bg-amber-50 dark:hover:bg-amber-500/10" onClick={(e) => { e.stopPropagation(); onClose(); }}>Close it</button>}
          {onRewrite && <button type="button" className="px-1.5 rounded border border-amber-600/60 hover:bg-amber-50 dark:hover:bg-amber-500/10" onClick={(e) => { e.stopPropagation(); onRewrite(); }}>Rewrite</button>}
        </p>
      )}
      {links.tasks.length > 0 && (
        <ul className="mt-1.5 space-y-0.5">
          {links.tasks.map((t) => (
            <li key={t.id}>
              <button type="button" data-no-i18n data-testid="board-link-task" data-status={t.status} title={`${t.title ?? ''} · ${t.id}`}
                className="flex w-full min-w-0 items-center gap-1.5 text-left text-[11.5px] text-slate-600 dark:text-slate-300 hover:underline"
                onClick={(e) => { e.stopPropagation(); onOpen(t.id); }}>
                <span aria-hidden className={`size-1.5 shrink-0 rounded-full ${STATUS_DOT[t.status]}`} />
                <span className={`truncate ${t.status === 'close' ? 'line-through opacity-60' : ''}`}>{t.title || t.id}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="mt-1.5 flex flex-wrap gap-1.5 text-[11px] text-slate-500 dark:text-slate-400">
        <span data-no-i18n className="font-mono px-1 rounded bg-stone-100 dark:bg-white/10 text-slate-700 dark:text-slate-200">{card.id}</span>
        {card.scope && <span data-no-i18n title={card.scope} className="px-1.5 rounded bg-emerald-50 text-emerald-700 dark:bg-emerald-500/10 dark:text-emerald-400">{names[card.scope] ?? card.scope}</span>}
        {card.theirs && <span>Your words</span>}
        {done && card.touched && <span data-no-i18n>{card.touched.slice(5)}</span>}
        {links.folded.length > 0 && (
          <button type="button" data-testid="board-link-fold" aria-expanded={rules} className="text-blue-600 dark:text-blue-400 hover:underline"
            onClick={(e) => { e.stopPropagation(); setRules(!rules); }}>{foldedLine(links.folded.length)}</button>
        )}
        {[...(rules ? links.folded.map((l) => l.id) : []), ...(card.about ?? [])].map((id) => (
          <button key={id} type="button" data-no-i18n data-testid="board-link" className="font-mono text-blue-600 dark:text-blue-400 hover:underline"
            onClick={(e) => { e.stopPropagation(); onOpen(id); }}>↔ {id}</button>
        ))}
        {card.untouched && <span className="text-red-600 dark:text-red-400" data-testid="board-untouched">{`${card.untouched} days untouched`}</span>}
      </div>
    </article>
  );
};

/** One row in full, read from the store; a row to check can be rewritten
 *  here, which also settles it. */
const Detail: React.FC<{ id: string; rewrite: boolean; onClose: () => void; onSaved: () => void }> = ({ id, rewrite, onClose, onSaved }) => {
  const [row, setRow] = useState<MemoryRow | null | undefined>(undefined);
  const [draft, setDraft] = useState<string | null>(null);
  const [failure, setFailure] = useState('');
  const [busy, setBusy] = useState(false);
  const box = useRef<HTMLElement>(null);
  useEffect(() => {
    let live = true;
    memory.get(id).then((r) => {
      if (!live) return;
      setRow(r);
      if (r && rewrite) setDraft(textAndLog(r.content).text);
    }).catch((e) => { if (live) { setRow(null); setFailure(describeError(e, 'read that row')); } });
    return () => { live = false; };
  }, [id, rewrite]);
  useEffect(() => { box.current?.scrollIntoView?.({ block: 'nearest', behavior: 'smooth' }); }, [row]);
  const words = draft?.trim() ?? '';
  const save = async () => {
    if (!row) return;
    setBusy(true); setFailure('');
    try {
      const same = words === textAndLog(row.content).text;
      await memory.update(row.id, same ? { status: 'close' } : { content: words, status: 'close' });
      onSaved();
    } catch (e) { setFailure(describeError(e, 'save')); }
    finally { setBusy(false); }
  };
  return (
    <section ref={box} className="rounded-xl border border-stone-200 dark:border-white/10 bg-white dark:bg-slate-900 p-4 space-y-2" data-testid="board-detail">
      <div className="flex items-center gap-2">
        <h3 data-no-i18n className="flex-1 min-w-0 text-sm font-semibold text-slate-800 dark:text-slate-100 break-words">{row ? row.content.trim().split('\n')[0] : id}</h3>
        <span data-no-i18n className="font-mono text-[11px] text-slate-500">{id}</span>
        <button className={ghostBtn} onClick={onClose}>Close</button>
      </div>
      {row === undefined && <p className="text-xs text-slate-500">Loading…</p>}
      {row === null && !failure && <p className="text-xs text-slate-500">That row is gone.</p>}
      {row && draft === null && <pre data-no-i18n className="whitespace-pre-wrap break-words text-xs leading-relaxed font-mono bg-stone-50 dark:bg-black/20 rounded-md p-2.5">{row.content}</pre>}
      {row && draft !== null && (
        <>
          <textarea data-no-i18n aria-label="Content" className={`${inputCls} min-h-28 resize-y leading-relaxed`} value={draft} onChange={(e) => setDraft(e.target.value)} />
          <div className="flex flex-wrap gap-2">
            <button className={primaryBtn} disabled={busy || !words} onClick={save}>Save</button>
            <button className={ghostBtn} disabled={busy} onClick={() => setDraft(null)}>Cancel</button>
          </div>
        </>
      )}
      {failure && <p role="alert" className="text-xs text-red-600 dark:text-red-400">{failure}</p>}
    </section>
  );
};
