import { Mic } from 'lucide-react';
import { cn } from '../../lib/cn';

export function TalkButton({ offered, active, mobile, onStart }: {
  offered: boolean;
  active: boolean;
  mobile?: boolean;
  onStart: () => void;
}) {
  if (!offered) return null;
  return (
    <button type="button" title="Start voice chat" aria-label="Start voice chat"
      disabled={active} onClick={onStart}
      className={cn('shrink-0 inline-flex items-center justify-center rounded-lg text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-white/10 disabled:text-emerald-600 dark:disabled:text-emerald-400',
        mobile ? 'size-10' : 'size-8')}>
      <Mic size={mobile ? 18 : 16} aria-hidden="true" />
    </button>
  );
}
