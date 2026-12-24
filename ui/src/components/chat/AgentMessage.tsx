import React, { useContext } from 'react';
import { foldKinds, liveCall, toolFolds, type ToolFold } from '../../lib/toolFold.mts';
import { ToolFoldContext } from './toolFoldState';
import { ToolFoldLine } from './ToolFoldLine';
import type { ChatMessage, ContentBlock } from '../../types';
import type { SpecialBlockProps } from './types';
import { MarkdownContent } from './MarkdownContent';
import { ToolCardView } from './ToolCardView';
import { SubagentTreeView } from './SubagentTreeView';
import { SubagentReports } from './SubagentReports';
import { ContentBlockView, TurnSummaryFooter } from './ContentBlockView';
import { tryRenderSpecialBlock } from './SpecialBlocks';
import { ToldAloudMark } from './ToldAloudMark';
import { AuthRequiredBlock } from './AuthRequiredBlock';
import { BillingRequiredBlock } from './BillingRequiredBlock';
import { BudgetEmptyBlock } from './BudgetEmptyBlock';
import { parseBudgetEmpty } from '../../lib/budgetEmpty';
import { getMessagePhase, isTransientStatus, isToolStatusText } from './MessagePhase';
import { mayBecomeSilence } from '../../lib/hiddenRows.mts';
import { billingBody } from '../../lib/billing.mts';
import { visibleMessageText } from './MessageHelpers';
import { INTERRUPTED_RUN_TEXT } from '../../lib/interruptedRun.mts';
import { hidePartialRef } from '../../lib/answerRefs.mts';
import { stripEmbeddedStructuredJson, isPlanMessage, normalizeMessageTextForDedup } from '../../lib/messageUtils';

/** Render the inline sign-in CTA when a turn fails on an expired OAuth session.
 *  Accepts both shapes: the legacy structured `{type:"auth_required",…}` JSON
 *  and — the path actually used — a plain `AUTH_REQUIRED: <msg>` error string
 *  (optionally `Error:`-prefixed, since failed turns surface as `Error: …`).
 *  Returns null when the text isn't an auth-required failure. */
function renderAuthRequired(text?: string): React.ReactNode | null {
  if (!text) return null;
  const trimmed = text.trim();

  // Legacy structured-JSON shape.
  if (trimmed.startsWith('{') && trimmed.includes('"auth_required"')) {
    try {
      const parsed = JSON.parse(trimmed);
      if (parsed.type === 'auth_required' && typeof parsed.message === 'string') {
        return (
          <AuthRequiredBlock
            provider={typeof parsed.provider === 'string' ? parsed.provider : ''}
            message={parsed.message}
          />
        );
      }
    } catch { /* not the auth block */ }
  }

  // Plain-text shape: "AUTH_REQUIRED: …", with an optional leading "Error: ".
  const body = trimmed.replace(/^Error:\s*/i, '');
  if (body.startsWith('AUTH_REQUIRED:')) {
    const message = body.slice('AUTH_REQUIRED:'.length).trim();
    const provider = message.includes('ChatGPT') ? 'chatgpt'
      : message.includes('Claude') ? 'claude'
      : message.includes('linggen.dev') ? 'linggen'
      : '';
    return <AuthRequiredBlock provider={provider} message={message} />;
  }

  return null;
}

/** Render the inline subscribe CTA when a turn fails on a spent allowance —
 *  the engine surfaces Linggen Cloud 402s as `BILLING_REQUIRED: <msg>`
 *  (optionally `Error:`-prefixed). Returns null for anything else. */
function renderBillingRequired(msg: ChatMessage, onResend?: (failed: ChatMessage) => void): React.ReactNode | null {
  const body = billingBody(msg.text);
  if (!body) return null;
  return <BillingRequiredBlock body={body} msg={msg} onResend={onResend} />;
}

/** Top-level agent message renderer — unified widget-list model.
 *
 *  Primary path: renders from msg.content[] (ContentBlock array).
 *  Fallback: renders msg.text as markdown (for legacy/context messages without content blocks).
 *
 *  Styling is identical in generating and done states — the only difference is:
 *  - StatusSpinner appears during generation gaps
 *  - Tool widgets appear inline as individual items
 *  - TurnSummaryFooter appears when done
 */
export const AgentMessage: React.FC<{
  msg: ChatMessage;
  isExpanded: boolean;
  onToggle: () => void;
  planProps: SpecialBlockProps;
  /** The run stopped before it replied: a short note under its tool calls. */
  showInterrupted?: boolean;
}> = React.memo(({ msg, isExpanded, onToggle, planProps, showInterrupted }) => {
  const foldState = useContext(ToolFoldContext);
  const phase = getMessagePhase(msg);
  const contentBlocks = msg.content || [];
  const hasToolBlocks = contentBlocks.some(b => b.type === 'tool_use');
  // Silence shows no words: a silent reply's, or text still streaming that
  // may yet be the word itself.
  const wordless = (text?: string) => !!msg.silent || (!!msg.isGenerating && mayBecomeSilence(text));
  const isStreamingText = !!msg.liveText && !wordless(msg.liveText);

  const hasAnyActivity = hasToolBlocks ||
    (msg.activityEntries || []).some(e => !isTransientStatus(e));
  const showThinking = phase === 'thinking' && !hasAnyActivity;


  // What the bubble shows, in order: her words (`text`) and her calls (`tool_use`).
  const segments: ContentBlock[] = [];
  if (hasToolBlocks) {
    for (const block of contentBlocks) {
      if (block.type === 'text' && block.text?.trim()) {
        if (!isToolStatusText(block.text) && !wordless(block.text)) {
          segments.push(block);
        }
      } else if (block.type === 'tool_use') {
        segments.push(block);
      }
    }
    // msg.text holds the finalized turn text (set by FINALIZE_MESSAGE). Render
    // it whenever it isn't already shown by the text blocks — not only when
    // there are none. A non-streaming fallback model, or a stream whose deltas
    // were dropped while the data channel reconnected, delivers the answer as a
    // single message: it lands in msg.text while msg.content still carries only
    // an earlier pre-tool preamble block. Gating on "no text blocks" hid that
    // answer behind the preamble; gate on "not already shown" instead.
    const msgText = visibleMessageText(msg);
    if (msgText && !isTransientStatus(msgText) && !isToolStatusText(msgText) && !wordless(msgText)) {
      const shownText = segments
        .filter((s) => s.type === 'text')
        .map((s) => s.text)
        .join('\n');
      const msgNorm = normalizeMessageTextForDedup(msgText);
      if (msgNorm && !normalizeMessageTextForDedup(shownText).includes(msgNorm)) {
        segments.push({ type: 'text', text: msgText });
      }
    }
  }

  // Plan messages store JSON in msg.text — don't sanitize or the plan JSON
  // gets stripped by stripEmbeddedStructuredJson, hiding the PlanBlock.
  const fallbackRaw = !hasToolBlocks
    ? (isPlanMessage(msg) ? (msg.text || '').trim() : visibleMessageText(msg))
    : '';
  const fallbackText = wordless(fallbackRaw) ? '' : fallbackRaw;

  // An expired-OAuth turn surfaces an inline sign-in CTA, regardless of any
  // partial output the failed turn produced before the 401.
  const authBlock = renderAuthRequired(msg.text);
  if (authBlock) return <>{authBlock}</>;

  // A spent-allowance turn (trial/monthly 402) surfaces a subscribe card.
  const billingBlock = renderBillingRequired(msg, planProps.onResend);
  if (billingBlock) return <>{billingBlock}</>;

  // A skill's play window is spent: say when it frees up, not "error".
  const refillAt = parseBudgetEmpty(msg.text);
  if (refillAt !== null) return <BudgetEmptyBlock refillAt={refillAt} />;

  // Error messages get a prominent banner style.
  if (msg.isError) {
    // The banner already says it is an error; the prefix is for detection.
    const errorText = (fallbackText || msg.text || 'An error occurred').replace(/^Error:\s*/, '');
    return (
      <div className="rounded-lg border border-red-300 dark:border-red-700 bg-red-50 dark:bg-red-950/40 px-4 py-3 text-sm text-red-800 dark:text-red-300">
        <div className="flex items-start gap-2">
          <span className="mt-0.5 shrink-0 text-red-500 dark:text-red-400">&#x26A0;</span>
          <MarkdownContent text={errorText} />
          {msg.resend && planProps.onResend && (
            <button
              type="button"
              onClick={() => planProps.onResend?.(msg)}
              title="Resend"
              className="ml-auto shrink-0 flex items-center gap-1 rounded-md px-2 py-0.5 text-xs font-medium text-red-700 dark:text-red-300 hover:bg-red-100 dark:hover:bg-red-900/50"
            >
              <span aria-hidden>&#x21BB;</span> Resend
            </button>
          )}
        </div>
        <ToldAloudMark told={msg.toldAloud} />
      </div>
    );
  }

  const folds = foldState ? toolFolds(segments, foldState.scope, !!msg.isGenerating) : [];
  const folded = new Set(folds.flatMap((f) => f.indexes));
  const live = liveCall(segments);
  // Tools key by block id and text by position, not by the folds' count.
  const segmentKey = (seg: ContentBlock, idx: number) => (seg.type === 'tool_use' && seg.id ? `tool-${seg.id}` : `seg-${idx}`);
  const renderSegment = (seg: ContentBlock, idx: number) => {
    if (seg.type === 'tool_use') return <ContentBlockView block={seg} live={idx === live} />;
    const text = seg.text || '';
    return tryRenderSpecialBlock(text, planProps) || <MarkdownContent text={text} />;
  };
  const renderFold = (fold: ToolFold) => {
    // The live row moves into history on completion. Keep the open state by
    // run and first call, not by the row's text or growing list of calls.
    const key = JSON.stringify([foldState?.sessionId, msg.runId ?? [msg.from, msg.timestampMs ?? msg.timestamp, msg.rowOrder], segments[fold.first].id]);
    return (
      <ToolFoldLine
        fold={fold}
        kinds={foldState?.scope === 'stretch' ? foldKinds(segments, fold) : ''}
        opened={!!foldState?.opened.has(key)}
        onToggle={() => foldState?.toggle(key)}
      >
        {fold.indexes.map((i) => <React.Fragment key={segmentKey(segments[i], i)}>{renderSegment(segments[i], i)}</React.Fragment>)}
      </ToolFoldLine>
    );
  };

  return (
    <>
      {/* Thinking indicator is now shown as the bottom spinner above the input box */}

      {hasToolBlocks && segments.map((seg, idx) => {
        const fold = folds.find((f) => f.at === idx);
        return (
          <React.Fragment key={segmentKey(seg, idx)}>
            {fold && renderFold(fold)}
            {!folded.has(idx) && renderSegment(seg, idx)}
            {/* Outside the fold: the calls close over their rows, never over what she shows. */}
            {seg.card && <ToolCardView card={seg.card} />}
          </React.Fragment>
        );
      })}

      {!hasToolBlocks && !showThinking && fallbackText && !isTransientStatus(fallbackText) && (() => {
        const specialBlock = tryRenderSpecialBlock(fallbackText, planProps);
        if (specialBlock) return <>{specialBlock}</>;
        return <MarkdownContent text={fallbackText} />;
      })()}

      {isStreamingText && msg.liveText && (() => {
        const cleaned = hidePartialRef(stripEmbeddedStructuredJson(msg.liveText));
        if (!cleaned) return null;
        return (
          <>
            <MarkdownContent text={cleaned} />
            <span className="inline-block w-1.5 h-3.5 bg-blue-500 ml-1 animate-pulse align-middle" />
          </>
        );
      })()}

      {showInterrupted && (
        <div data-testid="interrupted-marker" className="mt-1 flex items-center gap-1.5 text-[12px] text-slate-500 dark:text-slate-400 select-none">
          <span className="text-slate-300 dark:text-slate-600" aria-hidden>⎿</span>
          {INTERRUPTED_RUN_TEXT}
        </div>
      )}

      <TurnSummaryFooter msg={msg} />
      <ToldAloudMark told={msg.toldAloud} />

      {msg.subagentTree && msg.subagentTree.length > 0 && (
        // Subagents fire *after* the response (encoder runs post-turn),
        // so the compact status strip renders at the bottom of the
        // assistant bubble — below the reply, after the summary. The
        // full detail (tool calls, AskUser, result) lives in the
        // SubagentPane on the right. Two surfaces, one source: this
        // view just shows the at-a-glance status row.
        <SubagentTreeView
          entries={msg.subagentTree}
          isGenerating={!!msg.isGenerating}
          isExpanded={isExpanded}
          onToggle={onToggle}
          compact
        />
      )}
      {msg.subagentTree && <SubagentReports entries={msg.subagentTree} />}
    </>
  );
});
