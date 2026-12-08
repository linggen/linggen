import { Headphones, Mic, MicOff, Square } from 'lucide-react';
import { cn } from '../../lib/cn';
import { talkActive, talkStatus, type TalkMode, type TalkOffer, type TalkSnapshot } from '../../lib/talkView.mts';

const action = 'inline-flex items-center justify-center gap-1 min-h-8 rounded-md px-2 hover:bg-black/5 dark:hover:bg-white/10 disabled:opacity-50';
const modes = { realtime: 'Chat', cascade: 'Work' } as const;

export function VoiceBar({ offer, view, notice, hint, onSwitch, onMute, onResume, onEnd }: {
  offer: TalkOffer;
  view: TalkSnapshot;
  notice?: string;
  hint: boolean;
  onSwitch: (mode: TalkMode) => void;
  onMute: () => void;
  onResume: () => void;
  onEnd: () => void;
}) {
  if (!talkActive(view)) return notice ? <p role="status" className="px-2 text-xs text-amber-700 dark:text-amber-300">{notice}</p> : null;
  const switchable = offer.allowed.includes('realtime') && offer.allowed.includes('cascade');
  const interactive = view.state === 'live' || view.state === 'paused';
  const MutingIcon = view.muted ? Mic : MicOff;
  return (
    <div className="rounded-xl border border-emerald-600/25 bg-emerald-50/80 px-2 py-1.5 text-xs text-slate-700 dark:bg-emerald-950/25 dark:text-slate-200">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
        <span className="inline-flex items-center gap-1.5 font-semibold">
          <span aria-hidden="true" className={cn('size-2 rounded-full', view.state === 'live' && !view.muted ? 'bg-emerald-500' : 'bg-slate-400')} />
          Voice call
        </span>
        {switchable && (
          <div role="group" aria-label="Voice mode" className="inline-flex rounded-lg bg-emerald-950/5 p-0.5 dark:bg-white/5">
            {(['realtime', 'cascade'] as const).map(mode => (
              <button key={mode} type="button" aria-pressed={view.mode === mode} disabled={!interactive}
                onClick={() => onSwitch(mode)} className={cn(action, view.mode === mode && 'bg-white font-semibold shadow-sm dark:bg-white/15')}>
                {modes[mode]}
              </button>
            ))}
          </div>
        )}
        <span role="status" className="flex min-w-0 flex-1 items-center gap-1">
          <span className="shrink-0">{talkStatus(view)}</span>
          {view.state === 'live' && view.activity === 'working' && view.tool && <span data-no-i18n className="truncate" title={view.tool}>· {view.tool}</span>}
        </span>
        <div className="ml-auto flex items-center gap-0.5">
          {view.state === 'paused' && <button type="button" className={action} onClick={onResume}>Resume voice</button>}
          <button type="button" className={action} aria-pressed={view.muted} aria-label="Mute microphone" disabled={view.state === 'ending'} onClick={onMute}>
            <MutingIcon size={14} aria-hidden="true" /><span>{view.muted ? 'Unmute mic' : 'Mute mic'}</span>
          </button>
          <button type="button" className={cn(action, 'text-red-700 dark:text-red-300')} disabled={view.state === 'ending'} onClick={onEnd}>
            <Square size={11} fill="currentColor" aria-hidden="true" /><span>End call</span>
          </button>
        </div>
      </div>
      {notice && <p role="status" className="pt-1 text-amber-700 dark:text-amber-300">{notice}</p>}
      {hint && <p className="flex items-center gap-1.5 pt-1 text-slate-600 dark:text-slate-300"><Headphones size={13} aria-hidden="true" /><span>Headphones help prevent echo.</span></p>}
    </div>
  );
}
