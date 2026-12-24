// A tool's card in the chat, drawn by its kind. It knows no app: what it
// says, and what a tap opens, came with the card (engine/tool_card.rs).
import React from 'react';
import { ChevronRight } from 'lucide-react';
import { cn } from '../../lib/cn';
import { tapOnPage } from '../../lib/offerTap';
import type { CardBody } from '../../types/generated/CardBody';
import type { FigureGroup } from '../../types/generated/FigureGroup';
import type { ToolCard } from '../../types/generated/ToolCard';

export const ToolCardView: React.FC<{ card: ToolCard }> = ({ card }) => {
  const body = drawn(card.body);
  if (!body) return null;
  const open = () => tapOnPage({ label: card.title, kind: 'open', skill: card.app, tool: null, args: null, tier: null, view: card.view });
  return (
    <button
      type="button"
      data-testid="tool-card"
      data-no-i18n
      onClick={() => void open()}
      className="my-2 block w-[28rem] max-w-full rounded-xl border border-slate-200 bg-slate-50 px-3.5 pb-3 pt-2.5 text-left font-sans hover:border-slate-300 dark:border-white/10 dark:bg-white/[0.04] dark:hover:border-white/20"
    >
      <span className="flex items-center gap-2 text-xs font-semibold text-slate-500 dark:text-slate-400">
        <span className="min-w-0 flex-1">{card.title}</span>
        <ChevronRight aria-hidden size={15} className="shrink-0" />
      </span>
      {body}
    </button>
  );
};

/** One case a kind; one this page does not know (a newer engine's) draws nothing. */
function drawn(body: CardBody): React.ReactNode {
  switch (body.kind) {
    case 'figures':
      return body.groups.map((group, i) => <Figures key={i} group={group} first={i === 0} />);
    default:
      return body.kind satisfies never, null;
  }
}

const Figures: React.FC<{ group: FigureGroup; first: boolean }> = ({ group, first }) => (
  <span className={cn('block pt-2.5', !first && 'mt-3 border-t border-slate-200 dark:border-white/10')}>
    {group.name && <span className="mb-1.5 block text-[11px] font-semibold tracking-wide text-slate-500 dark:text-slate-400">{group.name}</span>}
    {/* Side by side while they fit; in a narrow chat they go under each other. */}
    <span className="flex flex-wrap gap-x-6 gap-y-2">
      {group.figures.map((f) => (
        <span key={f.label} className="block">
          <span className="block text-[11px] text-slate-500 dark:text-slate-400">{f.label}</span>
          <span className={cn('block text-[17px] font-bold leading-6 tabular-nums', f.short ? 'text-amber-700 dark:text-amber-400' : 'text-slate-800 dark:text-slate-100')}>
            {f.amount}
          </span>
        </span>
      ))}
    </span>
    {group.bars.length > 0 && (
      <span className="mt-3 block space-y-2">
        {group.bars.map((b) => (
          <span key={b.label} className="block">
            <span className="flex flex-wrap justify-between gap-x-3 text-[12.5px] leading-5 text-slate-700 dark:text-slate-200">
              <span className="min-w-0 break-words">{b.label}</span>
              <span className="tabular-nums">{b.amount}</span>
            </span>
            <span className="mt-0.5 block h-1 overflow-hidden rounded-full bg-slate-200 dark:bg-white/10">
              <span className="block h-full rounded-full bg-emerald-600 dark:bg-emerald-500" style={{ width: `${b.share * 100}%` }} />
            </span>
          </span>
        ))}
      </span>
    )}
    {group.note && <span className="mt-2.5 block text-xs leading-5 text-slate-700 dark:text-slate-200">{group.note}</span>}
  </span>
);
