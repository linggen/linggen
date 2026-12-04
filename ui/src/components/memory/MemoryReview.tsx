import React, { useCallback, useEffect, useRef, useState } from 'react';
import { startSolve } from './dreamApi.mts';
import { OpenRun } from './OpenRun';
import { describeError, memory, MemoryError, type MemoryRow, type Patch } from './memoryApi.mts';
import { fmtTime, namedRows, rowWord, textAndLog, tierLabel } from './memoryFormat.mts';
import { chipCls, ghostBtn, inputCls, primaryBtn, sectionCls, tierChipCls } from './memoryStyle';

interface Props {
  onCount: (count: number) => void;
  /** A row was settled here: its text may be another now. */
  onSettled: () => void;
  canOpenRun: boolean;
}

/** The old rows to check (long-term, `status: solve`): each with its doubt,
 *  corrected or left as it is, here or by Ling's solve run. */
export const MemoryReview: React.FC<Props> = ({ onCount, onSettled, canOpenRun }) => {
  const [items, setItems] = useState<MemoryRow[] | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [count, setCount] = useState(0);
  const [solving, setSolving] = useState(false);
  const [notice, setNotice] = useState('');
  const [run, setRun] = useState<string | null>(null);
  const mounted = useRef(false);
  const timer = useRef<ReturnType<typeof setInterval> | null>(null);
  const stop = useCallback(() => { if (timer.current) clearInterval(timer.current); timer.current = null; }, []);
  const load = useCallback(async () => {
    try { const q = await memory.toCheck(); setItems(q.rows); setCount(q.total); onCount(q.total); setError(null); }
    catch (e) { setError(e); }
  }, [onCount]);
  useEffect(() => { mounted.current = true; void load(); return () => { mounted.current = false; stop(); }; }, [load, stop]);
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
  const settle = async (id: string, patch: Patch) => {
    await memory.update(id, { ...patch, status: 'solved' });
    setItems((cur) => cur?.filter((i) => i.id !== id) ?? null);
    setCount(Math.max(0, count - 1));
    onCount(Math.max(0, count - 1));
    onSettled();
  };
  return (
    <div className="space-y-3" data-testid="memory-subview-review">
      {error != null && <div role="alert" className="text-xs text-red-600 dark:text-red-400">{describeError(error, 'read memory')}{!(error instanceof MemoryError && error.forbidden) && <button className={ghostBtn} onClick={load}>Try again</button>}</div>}
      {items === null && !error && <p className="text-xs text-slate-500">Loading…</p>}
      {items?.length === 0 && <p className="text-xs text-slate-500">No old rows to check.</p>}
      {items != null && items.length > 0 && <div className="space-y-1"><button className={primaryBtn} disabled={solving} onClick={solve}>Solve</button><p className="text-xs text-slate-500">Ling goes through these rows and asks you only when it must.</p></div>}
      {notice && <div role="status" className="flex items-center gap-2 text-xs text-slate-500"><span>{notice}</span>{canOpenRun && run && <OpenRun sessionId={run} />}</div>}
      {items?.map((row) => <RowToCheck key={row.id} row={row} settle={settle} />)}
    </div>
  );
};

/** One row to check: what it says, what is doubted, and the two answers. */
const RowToCheck: React.FC<{ row: MemoryRow; settle: (id: string, patch: Patch) => Promise<void> }> = ({ row, settle }) => {
  const { text, log } = textAndLog(row.content);
  const [draft, setDraft] = useState<string | null>(null);
  const [opened, setOpened] = useState<Record<string, MemoryRow>>({});
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState('');
  const run = async (doing: string, act: () => Promise<void>) => {
    setBusy(true); setFailure('');
    try { await act(); }
    catch (e) { setFailure(describeError(e, doing)); }
    finally { setBusy(false); }
  };
  const open = (id: string) => run('read that row', async () => {
    const other = await memory.get(id);
    if (other) setOpened((cur) => ({ ...cur, [id]: other }));
  });
  const words = draft?.trim() ?? '';
  return (
    <section className={`${sectionCls} space-y-2`} data-testid="memory-to-check">
      {draft === null
        ? <p data-no-i18n className="text-xs text-slate-800 dark:text-slate-200 whitespace-pre-wrap break-words">{text}</p>
        : <textarea data-no-i18n aria-label="Content" className={`${inputCls} min-h-24 resize-y leading-relaxed`} value={draft} onChange={(e) => setDraft(e.target.value)} />}
      {log.map((line) => <p data-no-i18n key={line} className="text-xs text-amber-700 dark:text-amber-400 whitespace-pre-wrap break-words">{line}</p>)}
      <div className="flex flex-wrap items-center gap-2">
        <span className={tierChipCls(row.tier)}>{tierLabel(row.tier)}</span>
        <span data-no-i18n className={chipCls}>{rowWord(row.from)}</span>
        <span className="text-xs text-slate-400">{fmtTime(row.created_at)}</span>
      </div>
      <div className="flex flex-wrap gap-1">{namedRows(log, row.id).map((id) => <button data-no-i18n key={id} className={ghostBtn} disabled={busy} onClick={() => open(id)}>{id}</button>)}</div>
      {Object.values(opened).map((other) => <p data-no-i18n key={other.id} className="text-xs text-slate-600 dark:text-slate-300 whitespace-pre-wrap break-words">{other.content}</p>)}
      {failure && <p role="alert" className="text-xs text-red-600 dark:text-red-400">{failure}</p>}
      {draft === null
        ? <div className="flex flex-wrap gap-2">
            <button className={primaryBtn} disabled={busy} onClick={() => setDraft(text)}>Correct it</button>
            <button className={ghostBtn} disabled={busy} onClick={() => run('save', () => settle(row.id, {}))}>Fine as it is</button>
          </div>
        : <div className="flex flex-wrap gap-2">
            <button className={primaryBtn} disabled={busy || !words} onClick={() => run('save', () => settle(row.id, words === text ? {} : { content: words }))}>Save</button>
            <button className={ghostBtn} disabled={busy} onClick={() => setDraft(null)}>Cancel</button>
          </div>}
    </section>
  );
};
