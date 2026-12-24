// The message rows: one memoized row per message, and the memoized list of
// finished messages (the streaming row renders beside it, so a token only
// re-renders that one row).
import React, { useCallback, useMemo } from 'react';
import { ChevronDown, ChevronRight, Mic } from 'lucide-react';
import { cn } from '../../lib/cn';
import { UNSPOKEN_SENDERS } from '../../lib/messageUtils';
import { useUserStore } from '../../stores/userStore';
import { useSessionStore } from '../../stores/sessionStore';
import { useChatStore } from '../../stores/chatStore';
import { useServerStore } from '../../stores/serverStore';
import { useUiStore } from '../../stores/uiStore';
import { SkeletonBar } from '../Skeleton';
import type { ChatMessage } from '../../types';
import { getMessagePhase } from './MessagePhase';
import { AgentMessage } from './AgentMessage';
import { MemoryRecallMessage } from './MemoryRecallMessage';
import { MemoryStartMessage } from './MemoryStartMessage';
import { CompactionMessage } from './CompactionMessage';
import { ChatImages } from './ChatImages';
import { RowOffers } from './RowOffers';
import { showsInterruptedNote } from '../../lib/interruptedRun.mts';
import { foldLabel, foldOthers, pagePlace, placeName } from '../../lib/dayFold.mts';

/** Plumbing rows — context, not a speaker, so never labelled. */
const UNSPOKEN = UNSPOKEN_SENDERS;

/**
 * The bracket label for an agent's message. Every speaking turn carries its
 * name: the panel's own agent as well as anyone relayed in from the phone or
 * via agent_chat. Derived from the message's from_id (one fact, every
 * surface); null only for rows nobody spoke.
 */
const DEVICE_NAMES: Record<string, string> = { iphone: 'iPhone', ipad: 'iPad', android: 'Android' };

/**
 * A hand-off row: the panel's own agent continuing the user's task from
 * another device. Never a user bubble — her own small line (the note she
 * wrote when handing off) with a tiny device tag; without a note, a thin
 * divider with the request hidden.
 */
function HandOffRow({ msg }: { msg: ChatMessage }) {
  const device = DEVICE_NAMES[msg.via ?? ''] ?? msg.via;
  if (!msg.viaNote) {
    return (
      <div className="flex items-center gap-2 my-1 text-[11px] text-slate-400 dark:text-slate-500" data-handoff>
        <span className="flex-1 border-t border-slate-200 dark:border-white/10" />
        <span><span>from</span> <span data-no-i18n>{device}</span></span>
        <span className="flex-1 border-t border-slate-200 dark:border-white/10" />
      </div>
    );
  }
  return (
    <div className="my-1 text-[13px] text-slate-500 dark:text-slate-400" data-handoff>
      {msg.viaNote}
      <span className="ml-2 text-[10px] uppercase tracking-wide text-slate-400 dark:text-slate-500"><span>from</span> <span data-no-i18n>{device}</span></span>
    </div>
  );
}

function agentLabel(msg: ChatMessage, panelAgent: string): string | null {
  const from = (msg.from || '').toLowerCase();
  if (from === 'user' || UNSPOKEN.has(from) || from.startsWith('run-')) return null;
  // Empty or 'assistant' from_id is this panel's agent speaking — the rows
  // that predate the metadata, and the ones the UI itself synthesizes.
  const speaker = !from || from === 'assistant' ? panelAgent.toLowerCase() : from;
  const label = speaker.charAt(0).toUpperCase() + speaker.slice(1);
  // Rows persisted before the metadata cutover carry the label in the text.
  if (msg.text.startsWith(`[${label}]`)) return null;
  return label;
}

/** Render a single message row. */
export const ChatMessageRow = React.memo<{
  msg: ChatMessage;
  msgKey: string;
  isUser: boolean;
  senderTag?: string | null;
  /** Whom the person's line went to (`→ 银月`); absent in a one-agent chat. */
  recipient?: string;
  isExpanded: boolean;
  /** Absent for the streaming row: it has nothing to expand yet. */
  onToggle?: (msgKey: string) => void;
  userMsgIndex?: number;
  userMsgRefs?: React.RefObject<Map<number, HTMLDivElement>>;
  /** An interrupted run whose stop no later row already states. */
  showInterrupted?: boolean;
  planProps: {
    pendingPlanAgentId?: string | null;
    agentContext?: Record<string, { tokens: number; messages: number; tokenLimit?: number }>;
    onApprovePlan?: () => void;
    onRejectPlan?: () => void;
    onEditPlan?: (text: string) => void;
    onResend?: (failed: ChatMessage) => void;
    inputRef: React.RefObject<HTMLTextAreaElement | null>;
  };
}>(({ msg, msgKey, isUser, senderTag, recipient, isExpanded, onToggle, userMsgIndex, userMsgRefs, showInterrupted, planProps }) => {
  const toggle = useCallback(() => onToggle?.(msgKey), [onToggle, msgKey]);
  const registerRef = useCallback((el: HTMLDivElement | null) => {
    if (userMsgIndex == null || !userMsgRefs?.current) return;
    if (el) userMsgRefs.current.set(userMsgIndex, el);
    else userMsgRefs.current.delete(userMsgIndex);
  }, [userMsgIndex, userMsgRefs]);
  // Auto-recall messages get their own collapsible chip. Backend
  // persists them with from_id="memory-recall" (runtime.rs::
  // push_user_turn_with_recall). Legacy sessions used from_id="memory",
  // which collides with the memory *agent's* id (its dream-mission
  // replies rendered as recall chips) — so the legacy match also
  // requires the recall text shape.
  if (msg.from === 'memory-recall' || (msg.from === 'memory' && msg.text.startsWith('From memory'))) {
    return <MemoryRecallMessage text={msg.text} />;
  }
  // What memory the session started with (`memory-start`, one row per change).
  if (msg.from === 'memory-start') {
    return <MemoryStartMessage text={msg.text} />;
  }
  // Auto-compaction notice, injected by handleContextUsage on `compressed`.
  if (msg.from === 'compaction') {
    return <CompactionMessage text={msg.text} />;
  }
  const phase = isUser ? undefined : getMessagePhase(msg);
  const messageClass = isUser
    ? 'bg-slate-100 dark:bg-white/10 text-slate-900 dark:text-slate-100 rounded-md px-2.5 py-1.5'
    : phase === 'thinking'
      ? ''
      : msg.isThinking && !msg.isGenerating
        ? 'text-slate-500 dark:text-slate-400 italic opacity-60'
        : 'text-slate-800 dark:text-slate-200';
  return (
    <div
      key={msgKey}
      ref={userMsgIndex != null ? registerRef : undefined}
      className={cn('chat-row w-full flex', isUser ? 'justify-end' : 'justify-start')}
    >
      {/* A typed message keeps the shape it was typed in: line breaks and
          indentation are how a list, an address block or a pasted email
          reads. Rendering it raw collapsed all of it into one paragraph. */}
      <div className={cn(isUser ? 'max-w-[96%] whitespace-pre-wrap break-words' : 'max-w-full', 'text-[14px] leading-relaxed', messageClass)}>
        {senderTag && !isUser ? (
          // An agent's name above its words is a reply target (Hanli 11-05: 「点Yinyue头像, 自动发给Yinyue」):
          // a tap puts the composer's chip on them, as the phone's face does.
          <button
            type="button"
            data-testid="chat-speaker"
            data-speaker={senderTag.toLowerCase()}
            title={`@${senderTag}`}
            onClick={() => useUiStore.getState().setReplyTo(senderTag.toLowerCase())}
            className="font-semibold text-emerald-600 dark:text-emerald-400 mr-1.5 hover:underline cursor-pointer"
          >
            [{senderTag}]
          </button>
        ) : senderTag ? (
          <span className="font-semibold text-emerald-600 dark:text-emerald-400 mr-1.5">
            [{senderTag}]
          </span>
        ) : null}
        {isUser ? (
          <>
            {/* The person's own words: never mistaken for the page's English. */}
            <span data-no-i18n>{msg.text}</span>
            {/* Said aloud and heard — to her, or at an app's page with a microphone (the row's `heard`): one glanceable mark. */}
            {msg.heard && <Mic data-testid="heard-mark" aria-label="Spoken" className="ml-1.5 inline h-3 w-3 align-baseline text-slate-400 dark:text-slate-500"><title>Spoken</title></Mic>}
            {recipient && (
              <span data-testid="chat-recipient" data-no-i18n className="ml-1.5 text-[11px] text-slate-400 dark:text-slate-500 whitespace-nowrap">
                → {recipient}
              </span>
            )}
            <ChatImages images={msg.images} />
          </>
        ) : (
          <>
            <AgentMessage msg={msg} isExpanded={isExpanded} onToggle={toggle} planProps={planProps} showInterrupted={showInterrupted} />
            <ChatImages images={msg.images} />
            {/* Her offers on her line: places to open, under her labels. */}
            <RowOffers offers={msg.offers} />
          </>
        )}
      </div>
    </div>
  );
});

/** The open chat's first load has not answered yet: its session's state is
 *  still on the way, or — no session yet — the first page_state, which picks
 *  one, has not landed. */
function useChatLoading(): boolean {
  const activeSessionId = useSessionStore((s) => s.activeSessionId);
  const loadedSessionId = useChatStore((s) => s.loadedSessionId);
  const pushed = useServerStore((s) => s.modelsLoaded);
  return activeSessionId ? loadedSessionId !== activeSessionId : !pushed;
}

/** A chat's rows while its first load is on the way. */
const ChatSkeleton: React.FC = () => (
  <div className="flex flex-col gap-4 mt-6 px-2" data-testid="chat-loading" aria-busy="true">
    <SkeletonBar className="self-end h-9 w-1/3 rounded-2xl" />
    <div className="space-y-2">
      <SkeletonBar className="h-3.5 w-3/4" />
      <SkeletonBar className="h-3.5 w-2/3" />
      <SkeletonBar className="h-3.5 w-1/2" />
    </div>
  </div>
);

/** Another place's stretch of the day's session: its app and how many
 *  messages (or that it works, while its turn streams), one line that
 *  opens or closes it. */
function FoldedStretch({ place, count, working, expanded, onToggle }: { place: string; count: number; working: boolean; expanded: boolean; onToggle: () => void }) {
  const skills = useServerStore((s) => s.skills);
  const what = foldLabel(placeName(place, skills), count, working);
  return (
    <button
      type="button"
      onClick={onToggle}
      aria-expanded={expanded}
      className={`self-center my-1 pl-2 pr-3 py-0.5 rounded-full text-[11px] inline-flex items-center gap-1 border hover:bg-slate-50 dark:hover:bg-white/5 ${
        expanded
          ? 'border-solid border-slate-300 dark:border-white/25 bg-slate-50 dark:bg-white/5 text-slate-700 dark:text-slate-200'
          : 'border-dashed border-slate-200 dark:border-white/10 text-slate-500 dark:text-slate-400'
      }`}
    >
      {/* Folded: a closed arrow on a dashed bar. Open: a down arrow on a solid one. */}
      {expanded ? <ChevronDown size={12} aria-hidden /> : <ChevronRight size={12} aria-hidden />}
      {what}
    </button>
  );
}

/** Memoized historical message list — skips re-render during streaming & typing. */
export const ChatMessageList = React.memo<{
  messages: ChatMessage[];
  /** Index of the first message rendered; earlier ones wait behind "Load earlier". */
  from: number;
  onLoadEarlier: () => void;
  expandedMessages: Set<string>;
  setExpandedMessages: React.Dispatch<React.SetStateAction<Set<string>>>;
  userMsgRefs: React.RefObject<Map<number, HTMLDivElement>>;
  selectedAgent: string;
  /** Agent id → its name, when more than one agent can be addressed. */
  recipients?: Record<string, string>;
  pendingPlanAgentId?: string | null;
  agentContext?: Record<string, { tokens: number; messages: number; tokenLimit?: number }>;
  onApprovePlan?: () => void;
  onRejectPlan?: () => void;
  onEditPlan?: (text: string) => void;
  onResend?: (failed: ChatMessage) => void;
  inputRef: React.RefObject<HTMLTextAreaElement | null>;
  /** What an empty chat holds instead of the "no messages" line (Ling's welcome card). */
  emptyState?: React.ReactNode;
}>(({ messages, from, onLoadEarlier, expandedMessages, setExpandedMessages, userMsgRefs, selectedAgent, recipients, pendingPlanAgentId, agentContext, onApprovePlan, onRejectPlan, onEditPlan, onResend, inputRef, emptyState }) => {
  const planProps = useMemo(() => ({ pendingPlanAgentId, agentContext, onApprovePlan, onRejectPlan, onEditPlan, onResend, inputRef }), [pendingPlanAgentId, agentContext, onApprovePlan, onRejectPlan, onEditPlan, onResend, inputRef]);
  // The user's name, as core memory states it — labels their bubbles. Until
  // the real name is learned, the placeholder "Hanli" stands in (Yinyue's
  // persona explains it and asks for the real one).
  const coreName = useUserStore((s) => s.coreName);
  // An app's chat is the app's agent (its skill persona), not "the main agent".
  const skillChat = useSessionStore((s) => s.isSkillSession && !!s.activeSkillName);
  const loading = useChatLoading();
  // The page's place: other places' stretches of a day's session fold.
  const here = useSessionStore((s) => pagePlace(s.isSkillSession ? s.activeSkillName : null));
  const [opened, setOpened] = React.useState<Set<string>>(() => new Set());
  // One toggle for every row (keyed by the row's key), so a row's props
  // stay equal across renders and its memo holds.
  const toggleExpanded = useCallback((key: string) => {
    setExpandedMessages((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }, [setExpandedMessages]);
  const renderRow = (i: number) => {
    // Keys and the floating banner's indexes are positions in the whole
    // history, so they hold as the window grows.
    const msg = messages[i];
    const key = `${msg.timestamp}-${i}-${msg.from || msg.role}-${msg.text.slice(0, 24)}`;
    if (msg.via) return <HandOffRow key={key} msg={msg} />;
    const isUser = msg.role === 'user';
    const isExpanded = expandedMessages.has(key);
    const userMsgIndex = isUser ? i : undefined;
    return (
      <ChatMessageRow
        key={key}
        msg={msg}
        msgKey={key}
        isUser={isUser}
        senderTag={
          isUser && (!msg.from || msg.from === 'user')
            ? (coreName ?? 'Hanli') // a stand-in until the person gives a name; Yinyue explains it (agents/yinyue.md); the phone's is core_identity.dart
            : agentLabel(msg, selectedAgent)
        }
        recipient={isUser ? recipients?.[(msg.to || '').toLowerCase()] : undefined}
        isExpanded={isExpanded}
        onToggle={toggleExpanded}
        userMsgIndex={userMsgIndex}
        userMsgRefs={userMsgRefs}
        showInterrupted={showsInterruptedNote(msg, messages[i + 1])}
        planProps={planProps}
      />
    );
  };
  return (
    <>
      {messages.length === 0 && loading && <ChatSkeleton />}
      {messages.length === 0 && !loading && emptyState}
      {messages.length === 0 && !loading && !emptyState && (
        <div className="self-center mt-12 max-w-md text-center">
          <div className="text-sm font-semibold text-slate-600 dark:text-slate-300">
            {skillChat ? 'No messages yet' : `No messages for ${selectedAgent}`}
          </div>
          <div className="mt-2 text-xs text-slate-500">
            {skillChat ? 'Ask about this app, or tap a suggestion below.' : 'Send a message to this main agent or switch tabs.'}
          </div>
        </div>
      )}
      {from > 0 && (
        <button
          type="button"
          onClick={onLoadEarlier}
          className="self-center my-1 px-3 py-1 rounded-full text-[12px] text-slate-500 dark:text-slate-400 border border-slate-200 dark:border-white/10 hover:bg-slate-50 dark:hover:bg-white/5"
        >
          {`↑ ${from} earlier message${from === 1 ? '' : 's'}`}
        </button>
      )}
      {foldOthers(messages.slice(from), here).map((item) => {
        if (item.kind === 'message') return renderRow(from + item.index);
        const rows = item.indexes.map((j) => from + j);
        const count = rows.length;
        const key = `fold-${messages[rows[0]].timestamp}-${rows[0]}`;
        const expanded = opened.has(key);
        return (
          <React.Fragment key={key}>
            <FoldedStretch
              place={item.place}
              count={count}
              working={rows.some((i) => messages[i].isGenerating)}
              expanded={expanded}
              onToggle={() => setOpened((prev) => {
                const next = new Set(prev);
                if (next.has(key)) next.delete(key);
                else next.add(key);
                return next;
              })}
            />
            {expanded && rows.map(renderRow)}
          </React.Fragment>
        );
      })}
    </>
  );
});
