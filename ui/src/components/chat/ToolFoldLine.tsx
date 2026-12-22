import React from 'react';
import { ChevronRight } from 'lucide-react';
import { cn } from '../../lib/cn';
import type { ToolFold } from '../../lib/toolFold.mts';

/** Several tool calls as one line that opens to them (lib/toolFold.mts says
 *  which). A failure stands before the kinds, so a narrow chat never cuts it. */
export const ToolFoldLine: React.FC<{
  fold: ToolFold;
  /** The tools used, `Bash ×5, Read ×2`; empty in an app's panel. */
  kinds: string;
  opened: boolean;
  onToggle: () => void;
  children: React.ReactNode;
}> = ({ fold, kinds, opened, onToggle, children }) => (
  <div data-testid="tool-fold">
    <button
      type="button"
      aria-expanded={opened}
      onClick={onToggle}
      title={kinds || undefined}
      className={cn(
        'flex max-w-full items-center rounded py-0.5 text-xs whitespace-nowrap text-slate-500 dark:text-slate-400 hover:bg-slate-100 dark:hover:bg-white/5',
        // In a chat the line stands among tool rows: their font, their left edge.
        kinds ? 'gap-1.5 pr-1 font-mono' : 'gap-1 px-1',
      )}
    >
      <ChevronRight aria-hidden size={12} className={cn('shrink-0', kinds && '-mx-0.5', opened && 'rotate-90')} />
      {fold.working ? <span>Working… ·</span> : !fold.failed && !kinds && <span aria-hidden>✓</span>}
      <span>{fold.indexes.length === 1 ? '1 step' : `${fold.indexes.length} steps`}</span>
      {!!fold.failed && <span className="text-red-600 dark:text-red-400">{`· ${fold.failed} failed`}</span>}
      {kinds && <span data-no-i18n className="min-w-0 truncate text-slate-400 dark:text-slate-500">· {kinds}</span>}
    </button>
    {opened && <div className="ml-1 border-l border-slate-200 pl-2.5 dark:border-white/10">{children}</div>}
  </div>
);
