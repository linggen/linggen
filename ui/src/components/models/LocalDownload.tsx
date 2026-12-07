/**
 * A local model in a Default-model row: the confirm panel (what it needs, what this Mac has, 开始下载 / 取消) and,
 * once started, the bar. Inline in the row, never a dialog. What it says is lib/localDownload.mts; the facts are the
 * engine's (`/api/uses`, runtime.rs `LaneView`).
 */
import { W } from '../../lib/modelsWords.mts';
import { confirmPanel, progressOf, type LocalStep } from '../../lib/localDownload.mts';
import { ghostBtn, hintCls, primaryBtn } from './shell';

const boxCls = 'mt-2 space-y-1 rounded-lg border border-slate-200 bg-slate-50 p-3 text-xs dark:border-white/10 dark:bg-white/[0.03]';

function Bar({ percent }: { percent: number | null }) {
  return (
    <div className="h-1.5 w-full overflow-hidden rounded-full bg-slate-200 dark:bg-white/10" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent ?? undefined}>
      {percent == null
        ? <div className="h-full w-1/3 animate-pulse rounded-full bg-blue-400/70" />
        : <div className="h-full rounded-full bg-blue-500 transition-[width] duration-500" style={{ width: `${percent}%` }} />}
    </div>
  );
}

export function LocalDownload({ step, busy, fallback, onStart, onCancel }: {
  step: LocalStep; busy: boolean; fallback?: string; onStart: () => void; onCancel: () => void;
}) {
  const { option } = step;
  if (step.show === 'progress' || step.show === 'failed') {
    const p = progressOf(option);
    if (!p) return null;
    return (
      <div className={boxCls} data-testid="local-progress">
        {p.kind === 'failed' ? <>
          <p className="text-red-600 dark:text-red-400"><span>{p.line}</span> <span data-testid="local-failed-reason">{p.reason}</span></p>
          <div className="flex gap-2 pt-1">
            <button type="button" className={primaryBtn} disabled={busy} onClick={onStart}>{W.retry}</button>
            {step.cancellable && <button type="button" className={ghostBtn} onClick={onCancel}>{W.cancel}</button>}
          </div>
        </> : <>
          <p className="font-semibold text-slate-700 dark:text-slate-200">{p.line}</p>
          <Bar percent={p.kind === 'downloading' ? p.percent : null} />
          {p.kind === 'downloading' && p.retrying && <p className={hintCls}><span>{p.retrying}</span> <span>{p.note}</span></p>}
        </>}
        {fallback && <p className={hintCls}>{fallback}</p>}
      </div>
    );
  }
  const c = confirmPanel(option);
  if (!c) return null;
  return (
    <div className={boxCls} data-testid={c.canStart ? 'local-confirm' : 'local-refused'}>
      <p className="font-semibold text-slate-700 dark:text-slate-200">
        <span>{c.title}</span>{c.reason && <> <span className="font-normal text-red-600 dark:text-red-400">{c.reason}</span></>}
      </p>
      <p className={hintCls}>{c.needs}</p>
      <p className={hintCls}>{c.has}</p>
      {(c.canStart || step.cancellable) && <div className="flex gap-2 pt-1">
        {c.canStart && <button type="button" data-testid="local-start" className={primaryBtn} disabled={busy} onClick={onStart}>{W.startDownload}</button>}
        {step.cancellable && <button type="button" className={ghostBtn} onClick={onCancel}>{W.cancel}</button>}
      </div>}
    </div>
  );
}
