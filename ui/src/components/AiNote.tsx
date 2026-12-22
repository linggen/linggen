import { useAgentPresent } from '../hooks/useAgentPresent';
import { aiNoteText, SAFETY_URL } from '../lib/aiNote.mts';

export function SafetyLink() {
  return (
    <a href={SAFETY_URL} target="_blank" rel="noopener noreferrer" className="underline underline-offset-2 hover:text-slate-700 dark:hover:text-slate-200">
      Safety
    </a>
  );
}

/** The quiet line over every thread. It stands in the chat's head, above the scrolling part, so it covers no line and the
 *  message box stays where it is. */
export function AiNote() {
  const met = useAgentPresent('yinyue');
  return (
    <p data-testid="ai-note" className="flex flex-wrap items-baseline gap-x-2 px-2 text-[11px] leading-4 text-slate-500 dark:text-slate-400">
      <span>{aiNoteText(met)}</span>
      <SafetyLink />
    </p>
  );
}
