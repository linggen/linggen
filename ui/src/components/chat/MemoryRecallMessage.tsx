/**
 * Renders a per-turn auto-recall message inline in the chat timeline.
 *
 * Backend (`server/chat/runtime.rs::push_user_turn_with_recall`) persists
 * recall hits as a `ChatMsg` with `from_id="memory"`; this component
 * picks those up and renders them as a collapsible widget so the user
 * can see exactly what context the model received that turn.
 *
 * Content shape (one row per line, memory's `recall_line`; parsed in
 * `lib/recallLines.mts`):
 *   From memory (<type>, from=<who>, <host>, <YYYY-MM-DD>[, happened <YYYY-MM-DD>][, not settled], score=0.NN, id=<uuid>): <content>
 *   ...
 *   Note: ... (optional reconcile footer when ≥2 rows)
 *
 * Lines that don't match the prefix become a free-text trailer (the
 * footer, or any future format the backend emits). The `score=` field
 * is parsed-or-defaulted: pre-score backend output still renders cleanly
 * (badge just hides).
 */
import React, { useMemo, useState } from 'react';
import { Brain, ChevronDown, ChevronRight } from 'lucide-react';
import { parseRecallText } from '../../lib/recallLines.mts';

// Map cosine score → badge tint. >=0.6 strong, >=0.45 ok, else weak.
function scoreTone(score: number): string {
  if (score >= 0.6) return 'text-emerald-500 dark:text-emerald-400';
  if (score >= 0.45) return 'text-amber-500 dark:text-amber-400';
  return 'text-slate-400 dark:text-slate-500';
}

export const MemoryRecallMessage: React.FC<{ text: string }> = ({ text }) => {
  const parsed = useMemo(() => parseRecallText(text), [text]);
  const [expanded, setExpanded] = useState(false);

  if (parsed.rows.length === 0 && !parsed.trailer) return null;

  const count = parsed.rows.length;
  const label = count === 0
    ? 'memory note'
    : count === 1
      ? '1 memory recalled'
      : `${count} memories recalled`;

  return (
    <div className="w-full flex justify-start">
      <div className="max-w-full text-[12px] leading-relaxed">
        <button
          onClick={() => setExpanded((v) => !v)}
          className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-md text-slate-500 dark:text-slate-400 hover:bg-slate-100 dark:hover:bg-white/[0.04] hover:text-slate-700 dark:hover:text-slate-200 transition-colors select-none"
          aria-expanded={expanded}
          title={expanded ? 'Hide recall details' : 'Show recall details'}
        >
          {expanded ? <ChevronDown size={11} /> : <ChevronRight size={11} />}
          <Brain size={12} className="opacity-70" />
          <span className="font-medium">{label}</span>
        </button>

        {expanded && (
          <div className="mt-1 ml-5 space-y-1.5 border-l-2 border-slate-200 dark:border-white/10 pl-3 py-1">
            {parsed.rows.map((row) => (
              <div key={row.id} className="space-y-0.5">
                <div className="flex items-center gap-1.5 text-[10px] text-slate-400 dark:text-slate-500 tabular-nums">
                  <span className="font-medium uppercase tracking-wide">{row.type}</span>
                  <span>·</span>
                  <span>{row.host}</span>
                  <span>·</span>
                  <span>{row.date}</span>
                  {row.score != null && (
                    <>
                      <span>·</span>
                      <span
                        className={`font-mono ${scoreTone(row.score)}`}
                        title={`Relevance score: cosine similarity plus keyword-match boost (higher = stronger match). Anything below the Memory Inject Score (Settings → General) is dropped before injection.`}
                      >
                        {row.score.toFixed(2)}
                      </span>
                    </>
                  )}
                  <span>·</span>
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      navigator.clipboard?.writeText(row.id).catch(() => {});
                    }}
                    className="font-mono hover:text-slate-600 dark:hover:text-slate-300"
                    title={`Click to copy id\n${row.id}`}
                  >
                    {row.id.slice(0, 8)}
                  </button>
                </div>
                <div data-no-i18n className="text-slate-700 dark:text-slate-300 break-words">
                  {row.content}
                </div>
              </div>
            ))}
            {parsed.trailer && (
              <div data-no-i18n className="pt-1 mt-1 border-t border-slate-200/60 dark:border-white/[0.06] text-[10px] text-slate-400 dark:text-slate-500 italic whitespace-pre-wrap">
                {parsed.trailer}
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
};
