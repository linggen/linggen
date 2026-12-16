/**
 * The home page's 任务墙 card: what waits for the person, what is going on, and
 * a way into Settings → Memory → Task wall. The lanes and their words are
 * boardLanes' (`wallGlance`); this only draws them.
 */
import React from 'react';
import { ChevronRight, ListChecks } from 'lucide-react';
import { CollapsibleCard } from './CollapsibleCard';
import { SkeletonRows } from './Skeleton';
import { useWallGlance } from '../hooks/useWallGlance';
import { LANE_LABEL, type OpenLane, type WallTarget } from './memory/boardLanes.mts';
import { HolderLine } from './memory/HolderLine';
import { STATUS_DOT } from './memory/memoryStyle';

const LINK = 'hover:underline text-slate-500 dark:text-slate-400';

const Count: React.FC<{ lane: OpenLane; n: number; onOpen: (target: WallTarget) => void }> = ({ lane, n, onOpen }) => (
  <button type="button" data-testid={`wall-count-${lane}`} className={LINK} onClick={() => onOpen({ lane })}>
    <span>{LANE_LABEL[lane]}</span> <b className="text-slate-800 dark:text-slate-100">{n}</b>
  </button>
);

/** `onOpen` always names a target, `{}` for the wall itself: Settings → Memory opens its 任务墙 view only when one is given. */
export const TaskWallCard: React.FC<{ onOpen: (target: WallTarget) => void }> = ({ onOpen }) => {
  const { glance, failed, denied } = useWallGlance();
  if (denied) return null;
  const waiting = glance?.counts.waiting ?? 0;
  const badge = waiting > 0
    ? <span className="font-semibold text-amber-600 dark:text-amber-400" data-testid="wall-waiting"><span>{LANE_LABEL.waiting}</span> <b>{waiting}</b></span>
    : undefined;
  return (
    <CollapsibleCard title="Task wall" icon={<ListChecks size={12} />} iconColor="text-emerald-600" badge={badge} defaultOpen shareColumn
      headerAction={
        // Where the skills card has its header icon (InfoPanel): a › that opens the whole wall (not ⋯, which opens an item menu).
        <button type="button" data-testid="wall-all" onClick={() => onOpen({})}
          className="p-1 hover:bg-slate-100 dark:hover:bg-white/5 rounded transition-colors text-slate-400 hover:text-blue-500" title="View all tasks">
          <ChevronRight size={14} />
        </button>
      }>
      <div className="flex min-h-0 flex-1 flex-col text-[13px]" data-testid="wall-card">
        {!glance && (failed
          ? <p role="alert" className="px-3 py-2.5 text-slate-500">Could not read the tasks.</p>
          : <div className="px-3 py-2.5"><SkeletonRows rows={2} rowClass="h-5 rounded" testId="wall-loading" /></div>)}
        {glance && (
          <>
            <p className="flex shrink-0 flex-wrap gap-x-2 px-3 pt-2.5 pb-1.5">
              <Count lane="active" n={glance.counts.active} onOpen={onOpen} />
              <span className="text-slate-400">·</span>
              <Count lane="todo" n={glance.counts.todo} onOpen={onOpen} />
            </p>
            {glance.rows.length === 0
              ? <p className="flex-1 px-3 text-slate-400">No open tasks.</p>
              : (
                <ul className="min-h-0 flex-1 space-y-1.5 overflow-y-auto px-3 py-1" data-testid="wall-rows">
                  {glance.rows.map((row) => (
                    <li key={row.id}>
                      <button type="button" data-testid="wall-row" data-lane={row.lane} title={`${LANE_LABEL[row.lane]} · ${row.id}`}
                        className="flex w-full min-w-0 items-start gap-1.5 text-left leading-snug text-slate-700 dark:text-slate-200 hover:underline"
                        onClick={() => onOpen({ card: row.id })}>
                        <span role="img" aria-label={LANE_LABEL[row.lane]} className={`mt-1.5 size-1.5 shrink-0 rounded-full ${STATUS_DOT[row.lane]}`} />
                        <span data-no-i18n className="line-clamp-2 break-words">{row.title}</span>
                      </button>
                      {row.holder && <HolderLine holder={row.holder} className="pl-3" />}
                    </li>
                  ))}
                </ul>
              )}
          </>
        )}
      </div>
    </CollapsibleCard>
  );
};
