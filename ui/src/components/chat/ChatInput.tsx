import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Send, Square, X, FolderOpen, FileText, CornerDownRight, Pencil } from 'lucide-react';
import { cn } from '../../lib/cn';
import { modelSource } from '../../lib/modelSource.mts';
import { useSessionStore } from '../../stores/sessionStore';
import { useInteractionStore } from '../../stores/interactionStore';
import { useServerStore } from '../../stores/serverStore';
import { MarkdownContent } from './MarkdownContent';
import { TodoPanel } from './TodoPanel';
import { SuggestionRow } from './SuggestionRow';
import { useSuggestionStore } from '../../stores/suggestionStore';
import { normalizeAgentKey } from '../../lib/messageUtils';
import type {
  AgentInfo,
  ChatMessage,
  FileEntry,
  ModelInfo,
  Plan,
  QueuedChatItem,
  SkillInfo,
} from '../../types';
import { workspaceApi } from '../../lib/endpoints';
import { readImageForSend } from '../../lib/imageEncode';
import { steerQueued, takeQueued as takeQueuedMessage } from './queuedActions';
import { useYinyuePrefill } from '../../hooks/useYinyuePrefill';
import { useAgentPresent } from '../../hooks/useAgentPresent';
import { useAddressable } from '../../hooks/useAddressable';
import { COMPANION_ID } from '../../lib/agentsMet.mts';
import { language } from '../../lib/i18n';
import { switchDraft } from '../../lib/chatDrafts.mts';
import { useUiStore } from '../../stores/uiStore';
import { replyAddressee } from '../../lib/replyTo.mts';
import { bangCompletion, readBangHistory, typingBang } from '../../lib/bangHistory.mts';
import { isRestartCommand, restartSuggestion } from '../../lib/restartCommand.mts';
import { isNewChatCommand, newChatSuggestion } from '../../lib/newChatCommand.mts';
import { isSolveCommand, solveSuggestion } from '../../lib/solveCommand.mts';
import { effortSuggestion, parseEffortCommand } from '../../lib/effortCommand.mts';
import { chatAgentOf } from '../../lib/sessionMembers.mts';
import { pagePlace, placeName, queuedHere, stopLabel, waitingFrom } from '../../lib/dayFold.mts';
import {
  agentMatches,
  agentMentionLabel,
  completeAgentMention,
  completeFileMention,
  dropLeadingAgentMention,
  isBareMention,
  leadingAgentMention,
  mentionLanguage,
  mentionInProgress,
  typedAddress,
  addressIn,
} from '../../lib/chatMentions.mts';

/** Her voice switches — offered only once she is there. */
const voiceCommands: [string, string][] = [
  ['/mute', "Mute Yinyue's voice on this Mac"],
  ['/unmute', "Turn Yinyue's voice back on"],
];

export interface ChatInputProps {
  projectRoot?: string | null;
  selectedAgent: string;
  setSelectedAgent: (value: string) => void;
  skills: SkillInfo[];
  agents: AgentInfo[];
  mainAgentIds: string[];
  isRunning?: boolean;
  onSendMessage: (message: string, targetAgent?: string, images?: string[]) => void;
  onCancelAgentRun?: (runId: string) => void | Promise<void>;
  selectedMainRunningRunId?: string;
  /** The running turn stands in another place (a day's session): its
   *  name, shown on Stop — which still stops it. */
  stopPlace?: string | null;
  activePlan?: Plan | null;
  visibleQueued: QueuedChatItem[];
  /** The thread, read for who holds the table (the `@Yinyue` pre-fill). */
  chatMessages?: ChatMessage[];
  /** The session this chat shows. A skill page's embedded chat has its own;
   *  the app's global store is empty there, so the queue's ✕ did nothing. */
  sessionId?: string | null;
  /** Whose draft this box holds (lib/chatDrafts `boxSlot`): the session, or
   *  '' for a chat still being made. */
  draftSlot: string;
  /** The question open in this chat (AskUser), if any. Words typed while it
   *  is open ARE its answer — the "Other" text — never a message queued
   *  behind it (his, 2026-09-23). A page tap takes another path and waits. */
  openQuestion?: import('../../types').PendingAskUser | null;
  onAnswerQuestion?: (questionId: string, answers: import('../../types').AskUserAnswer[]) => void;
  overlay?: string | null;
  onDismissOverlay?: () => void;
  inputRef: React.RefObject<HTMLTextAreaElement | null>;
  modelPickerOpen?: boolean;
  models?: ModelInfo[];
  defaultModels?: string[];
  onSwitchModel?: (modelId: string) => void;
  mobile?: boolean;
  voiceBar?: React.ReactNode;
  talkButton?: React.ReactNode;
}

export const ChatInput: React.FC<ChatInputProps> = ({
  projectRoot,
  selectedAgent,
  setSelectedAgent,
  skills,
  agents,
  mainAgentIds,
  isRunning,
  onSendMessage,
  onCancelAgentRun,
  selectedMainRunningRunId,
  stopPlace,
  activePlan,
  visibleQueued,
  chatMessages,
  sessionId,
  draftSlot,
  openQuestion,
  onAnswerQuestion,
  overlay,
  onDismissOverlay,
  inputRef,
  modelPickerOpen,
  models: modelsList,
  defaultModels: defaultModelsList,
  onSwitchModel,
  mobile,
  voiceBar,
  talkButton,
}) => {
  const [chatInput, setChatInput] = useState('');
  const hintSessionId = useSessionStore((s) => s.activeSessionId);
  const nextPrompt = useSuggestionStore((s) => (hintSessionId ? s.hints[hintSessionId] : undefined));
  // Each attachment keeps an id, so removing one from the middle keeps the
  // other previews' identity (they were keyed by index).
  const [pendingImages, setPendingImages] = useState<{ id: number; data: string }[]>([]);
  const nextImageId = useRef(0);
  const addImage = (data: string) => setPendingImages((prev) => [...prev, { id: nextImageId.current++, data }]);
  // The grey hint, CC-style: desktop only — a phone keyboard has no Tab, so
  // there the hint stays in the row.
  const hint = !mobile && !isRunning && chatInput === '' && pendingImages.length === 0 ? nextPrompt : undefined;
  const [showSkillDropdown, setShowSkillDropdown] = useState(false);
  const [skillFilter, setSkillFilter] = useState('');
  const [showAgentDropdown, setShowAgentDropdown] = useState(false);
  const [agentFilter, setAgentFilter] = useState('');
  const [showFileDropdown, setShowFileDropdown] = useState(false);
  const [fileFilter, setFileFilter] = useState('');
  const [fileBrowsePath, setFileBrowsePath] = useState('');
  const [fileEntries, setFileEntries] = useState<FileEntry[]>([]);
  const [fileEntriesLoading, setFileEntriesLoading] = useState(false);
  const [fileSearchMode, setFileSearchMode] = useState(false);
  // An `@` opening the message may address an agent, so its dropdown offers
  // the main agents above any files.
  const [mentionAtStart, setMentionAtStart] = useState(false);
  const searchTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [selectedSuggestionIndex, setSelectedSuggestionIndex] = useState(0);
  const [activeSkillHint, setActiveSkillHint] = useState<string | null>(null);

  // The agents a person may address — main agents, less any the spec marks
  // `internal` (run by the engine only).
  const mainAgents = useAddressable(useMemo(
    () => agents.filter((a) => mainAgentIds.includes(normalizeAgentKey(a.name))),
    [agents, mainAgentIds],
  ));
  const mentionLang = useMemo(() => mentionLanguage(), []);
  // Whom this message goes to, shown as a chip before the words; empty, the
  // chat's default answers (the placeholder names who).
  const [addressee, setAddressee] = useState('');
  // A draft belongs to its session (lib/chatDrafts): when the chat moves to
  // another, what the box holds stays there and the next one's shows — in
  // this same box, during render, so no Enter in between sends it elsewhere.
  const [heldSlot, setHeldSlot] = useState(draftSlot);
  if (heldSlot !== draftSlot) {
    const next = switchDraft(heldSlot, draftSlot, { text: chatInput, images: pendingImages, addressee });
    setHeldSlot(draftSlot);
    setChatInput(next.text);
    setPendingImages(next.images);
    setAddressee(next.addressee);
  }
  const labelOf = (id: string) => {
    const agent = mainAgents.find((a) => a.name.toLowerCase() === id);
    return agent ? agentMentionLabel(agent, mentionLang) : id.charAt(0).toUpperCase() + id.slice(1);
  };
  const members = useUiStore((s) => s.sessionMembers);
  const defaultId = chatAgentOf(selectedAgent, members);
  const defaultName = labelOf(defaultId);
  const zh = language() === 'zh-Hans';
  // After the person addresses Yinyue, or she replies, the box opens with
  // her chip — for ~10 minutes (see useYinyuePrefill).
  const yinyueHere = useAgentPresent(COMPANION_ID);
  const prefillSpent = useYinyuePrefill(
    chatMessages ?? [],
    mainAgents.map((a) => a.name),
    yinyueHere && mainAgents.some((a) => a.name.toLowerCase() === COMPANION_ID),
    chatInput,
    addressee,
    setAddressee,
  );
  const manyAddressable = mainAgents.length > 1;
  // A tap on a speaker's name in the thread (ChatMessageList): their chip, the box focused.
  const replyTo = useUiStore((s) => s.replyTo);
  useEffect(() => {
    if (!replyTo) return;
    useUiStore.getState().setReplyTo(null);
    const to = replyAddressee(replyTo, mainAgents);
    if (!to) return;
    setAddressee(to);
    inputRef.current?.focus();
  }, [replyTo]); // eslint-disable-line react-hooks/exhaustive-deps
  // An `@name` still in the words — at their start or end, a near spelling
  // too (`提示一下。@yingyue`) — and whom the message so goes to. One that
  // names nobody is no address: the default's chip shows who answers.
  const inWords = addressee ? undefined : addressIn(chatInput, mainAgents);
  const inferred = !manyAddressable || !inWords ? '' : 'agent' in inWords ? inWords.agent : defaultId;
  /** The words as typed, with a finished leading `@name ` taken into the
   *  chip; returns the words the box now holds. */
  const setWords = (val: string, composing = false): string => {
    // Never mid-composition (a pinyin IME): the next change after it commits.
    const typed = composing ? undefined : typedAddress(val, mainAgents);
    if (typed) setAddressee(typed.agent);
    const words = typed ? typed.rest : val;
    setChatInput(words);
    return words;
  };

  const resizeInput = () => {
    if (!inputRef.current) return;
    inputRef.current.style.height = '0px';
    const full = inputRef.current.scrollHeight;
    const next = Math.min(full, 220);
    inputRef.current.style.height = `${next}px`;
    // The box grows to fit what's in it, so its own scrollbar is meaningless
    // until it stops growing. Left on, a placeholder that wraps in a narrow
    // composer draws a scrollbar beside an empty field.
    inputRef.current.style.overflowY = full > 220 ? 'auto' : 'hidden';
  };

  useEffect(() => {
    resizeInput();
    // isRunning changes the button row, which changes the box's width — and a
    // width the height was never re-measured for is a mis-sized box for the
    // rest of the turn.
  }, [chatInput, isRunning, selectedMainRunningRunId]); // eslint-disable-line react-hooks/exhaustive-deps

  const send = () => {
    if (!chatInput.trim() && pendingImages.length === 0) return;
    // An address in the words is taken out of them, as the chip's is.
    const named = inWords && 'agent' in inWords ? inWords : undefined;
    const userMessage = named && !isRestartCommand(named.words) && !isNewChatCommand(named.words) && !isSolveCommand(named.words) ? named.words : chatInput.trim();
    // An address with nothing said: keep it, send nothing.
    if (pendingImages.length === 0 && (!userMessage || isBareMention(userMessage, mainAgents))) return;
    const imagesToSend = pendingImages.length > 0 ? pendingImages.map((img) => img.data) : undefined;
    // The chip, else whom the words name; an `@token` naming nobody goes
    // to the default by name, so it never passes as addressed.
    const chip = addressee || named?.agent || (inWords ? defaultId : '');
    setChatInput('');
    setAddressee('');
    prefillSpent(); // the next floor state refills the box
    setPendingImages([]);
    setShowSkillDropdown(false);
    setShowAgentDropdown(false);
    setShowFileDropdown(false);
    setActiveSkillHint(null);
    setFileFilter('');
    setFileBrowsePath('');
    setFileEntries([]);

    // `@@agent` moves the chat to that agent; `@agent` / `@银月` addresses it
    // for this message only — the chat stays with whom it was with.
    const mention = leadingAgentMention(userMessage, mainAgents);
    const mentionAgent = chip || mention?.agent;
    if (!chip && mention?.sticky) setSelectedAgent(mention.agent);

    // Who the message is for, as this chat shows it — but only an agent the
    // person named or picked goes to the server; otherwise the session's
    // default responder answers there.
    const shownAgent = mentionAgent || selectedAgent;
    const targetAgent = mentionAgent || useServerStore.getState().selectedAgent || undefined;
    if (!isRestartCommand(chatInput, imagesToSend) && !isNewChatCommand(chatInput, imagesToSend) && !isSolveCommand(chatInput, imagesToSend) && parseEffortCommand(chatInput, imagesToSend) === null && openQuestion && onAnswerQuestion && userMessage && !imagesToSend
        && (!mentionAgent || chip === normalizeAgentKey(openQuestion.agentId))
        && normalizeAgentKey(openQuestion.agentId) === normalizeAgentKey(shownAgent)) {
      onAnswerQuestion(openQuestion.questionId, openQuestion.questions.map((_, i) => ({
        question_index: i, selected: [], custom_text: i === 0 ? userMessage : null,
      })));
      window.setTimeout(resizeInput, 0);
      return;
    }
    onSendMessage(userMessage, targetAgent, imagesToSend);
    window.setTimeout(resizeInput, 0);
  };

  const handlePaste = async (e: React.ClipboardEvent) => {
    const items = e.clipboardData?.items;
    if (!items) return;
    for (const item of Array.from(items)) {
      if (item.type.startsWith('image/')) {
        e.preventDefault();
        const file = item.getAsFile();
        if (file) {
          addImage(await readImageForSend(file));
        }
      }
    }
  };

  const handleDrop = async (e: React.DragEvent) => {
    const files = e.dataTransfer?.files;
    if (!files) return;
    for (const file of Array.from(files)) {
      if (file.type.startsWith('image/')) {
        e.preventDefault();
        addImage(await readImageForSend(file));
      }
    }
  };

  const handleDragOver = (e: React.DragEvent) => {
    if (e.dataTransfer?.types?.includes('Files')) {
      e.preventDefault();
    }
  };

  const fetchFileEntries = useCallback(async (browsePath: string) => {
    if (!projectRoot) return;
    setFileEntriesLoading(true);
    try {
      const entries = await workspaceApi.files<FileEntry>(projectRoot, browsePath);
      entries.sort((a, b) => (a.isDir !== b.isDir ? (a.isDir ? -1 : 1) : a.name.localeCompare(b.name)));
      setFileEntries(entries);
    } catch {
      setFileEntries([]);
    } finally {
      setFileEntriesLoading(false);
    }
  }, [projectRoot]);

  const searchFiles = useCallback((query: string) => {
    if (!projectRoot) return;
    if (searchTimeoutRef.current) clearTimeout(searchTimeoutRef.current);
    searchTimeoutRef.current = setTimeout(async () => {
      setFileEntriesLoading(true);
      try {
        setFileEntries(await workspaceApi.searchFiles<FileEntry>(projectRoot, query));
      } catch {
        setFileEntries([]);
      } finally {
        setFileEntriesLoading(false);
      }
    }, query ? 150 : 0);
  }, [projectRoot]);

  const filteredFileEntries = useMemo(() => {
    // In search mode, entries are already filtered by the backend
    if (fileSearchMode) return fileEntries;
    let entries = fileEntries;
    if (fileFilter) {
      entries = entries.filter((e) => e.name.toLowerCase().includes(fileFilter.toLowerCase()));
    }
    // Hide dotfiles unless filter starts with "."
    if (!fileFilter.startsWith('.')) {
      entries = entries.filter((e) => !e.name.startsWith('.'));
    }
    return entries;
  }, [fileEntries, fileFilter, fileSearchMode]);

  // Agents a leading `@partial` could address (only in search mode — a path
  // with `/` is never an agent's name).
  const leadAgents = useMemo(
    () => (mentionAtStart ? mainAgents.filter((a) => agentMatches(a, fileFilter)) : []),
    [mainAgents, mentionAtStart, fileFilter],
  );
  // Without a project root (a skill page's chat) there are no files to find:
  // the `@` dropdown is agents only, and closed when none match.
  const fileRows = projectRoot && !mentionAtStart ? filteredFileEntries : [];
  const mentionRowCount = leadAgents.length + fileRows.length;
  const fileDropdownVisible = showFileDropdown && (mentionAtStart ? leadAgents.length > 0 : !!projectRoot);

  const closeFileDropdown = () => {
    setShowFileDropdown(false);
    setFileFilter('');
    setFileBrowsePath('');
    setFileSearchMode(false);
  };

  const applyLeadAgent = (agent: AgentInfo) => {
    // Whoever is picked — the default too — becomes the chip, so the box
    // always shows whom the message goes to.
    setAddressee(agent.name.toLowerCase());
    setChatInput(dropLeadingAgentMention(chatInput));
    closeFileDropdown();
    inputRef.current?.focus();
  };

  const currentSession = useSessionStore((s) => sessionId || s.activeSessionId);
  // A message never cancels an open question: Steer waits until it is answered.
  const questionOpen = useInteractionStore((s) => (s.askQueues[currentSession ?? '']?.length ?? 0) > 0);
  // In the day a waiting message names the place it was sent from: only
  // that page may change it (lib/dayFold.mts `queuedHere`).
  const here = useSessionStore((s) => pagePlace(s.isSkillSession ? s.activeSkillName : null));
  const offerSteer = (item: QueuedChatItem) => item.steerable && !questionOpen;

  /** Take one message off the server queue (it never runs); resolves to it. */
  const takeQueued = async (item: QueuedChatItem) => {
    const activeSessionId = sessionId || useSessionStore.getState().activeSessionId;
    if (!activeSessionId) return null;
    return takeQueuedMessage(activeSessionId, item.agent_id || selectedAgent, item);
  };
  const skillSuggestions = useMemo(() => {
    const suggestions: {
      key: string;
      label: string;
      description?: string;
      skillName?: string;
      argumentHint?: string | null;
      isBuiltin: boolean;
    }[] = [];

    const builtinCommands: [string, string][] = [
      ['/help', 'Show available commands'],
      ['/clear', 'Clear chat context'],
      ['/compact', 'Compact context (summarize old messages)'],
      ['/status', 'Show project status'],
      ['/model', 'Switch default model'],
      ...(yinyueHere ? voiceCommands : []),
      ['/image', 'Attach an image file'],
    ];

    for (const suggestion of [restartSuggestion, newChatSuggestion, solveSuggestion, effortSuggestion]) {
      if (!skillFilter || suggestion.label.slice(1).includes(skillFilter) || suggestion.description.toLowerCase().includes(skillFilter)) {
        suggestions.push(suggestion);
      }
    }

    for (const [cmd, desc] of builtinCommands) {
      const name = cmd.slice(1);
      if (skillFilter === '' || name.includes(skillFilter) || desc.toLowerCase().includes(skillFilter)) {
        suggestions.push({ key: `cmd-${name}`, label: cmd, description: desc, isBuiltin: true });
      }
    }

    skills
      .filter((skill) =>
        skill.name.toLowerCase().includes(skillFilter) ||
        skill.description.toLowerCase().includes(skillFilter)
      )
      .forEach((skill) => {
        suggestions.push({
          key: `skill-${skill.name}`,
          label: `/${skill.name}`,
          description: skill.description,
          skillName: skill.name,
          argumentHint: skill.argument_hint,
          isBuiltin: false,
        });
      });

    return suggestions;
  }, [skills, skillFilter, yinyueHere]);
  // The list is open only while something matches: with nothing to pick,
  // Enter sends what was typed.
  const slashOpen = showSkillDropdown && skillSuggestions.length > 0;
  // A phone keyboard has no Tab. The ghost sits behind the field, so it only
  // shows once `!` is typed — the empty-field hint stays the model's line.
  const bangFull = !mobile && !slashOpen && !showAgentDropdown && !fileDropdownVisible
    ? bangCompletion(readBangHistory(), chatInput)
    : undefined;
  const bashMode = typingBang(chatInput);

  const applySuggestion = useCallback((suggestion: typeof skillSuggestions[number]) => {
    const beforeSlash = chatInput.substring(0, chatInput.lastIndexOf('/'));
    setChatInput(`${beforeSlash}${suggestion.label} `);
    setShowSkillDropdown(false);
    if (!suggestion.isBuiltin && suggestion.argumentHint) {
      setActiveSkillHint(suggestion.argumentHint);
    }
  }, [chatInput]);

  return (
    <>
      {(overlay || modelPickerOpen) && (
        <div className="absolute bottom-[4.5rem] left-2 right-2 z-20 bg-slate-50 dark:bg-[#141414] border border-slate-200 dark:border-white/10 rounded-lg shadow-xl max-h-[60%] overflow-y-auto">
          <div className="flex items-center justify-between px-3 py-1.5 border-b border-slate-100 dark:border-white/5 text-[11px] text-slate-400 dark:text-slate-500">
            <span>{modelPickerOpen ? 'Select a model' : 'Press Esc to dismiss'}</span>
            <button onClick={onDismissOverlay} className="hover:text-slate-600 dark:hover:text-slate-300 transition-colors">
              <X size={12} />
            </button>
          </div>
          {modelPickerOpen ? (
            <div className="py-1">
              {(modelsList || []).length === 0 ? (
                <div className="px-3 py-2 text-xs text-slate-400 italic">No models configured</div>
              ) : (
                (modelsList || []).map((m) => {
                  const isDefault = (defaultModelsList || []).includes(m.id);
                  return (
                    <button
                      key={m.id}
                      onClick={() => onSwitchModel?.(m.id)}
                      className={cn(
                        'w-full px-3 py-2 text-left text-xs flex items-center gap-2 transition-colors',
                        isDefault
                          ? 'bg-blue-500/10 text-blue-600 dark:text-blue-400'
                          : 'hover:bg-slate-100 dark:hover:bg-white/5 text-slate-700 dark:text-slate-300'
                      )}
                    >
                      <span className="font-mono">{m.id}</span>
                      <span className="text-slate-400 dark:text-slate-500">({modelSource(m)}: {m.model})</span>
                      {isDefault && <span className="ml-auto text-[11px] font-medium uppercase tracking-wider text-blue-500">active</span>}
                    </button>
                  );
                })
              )}
            </div>
          ) : overlay ? (
            <div className="px-3 py-2 text-xs text-slate-700 dark:text-slate-200 markdown-body">
              <MarkdownContent text={overlay} />
            </div>
          ) : null}
        </div>
      )}
      <div className="sticky bottom-0 z-10 p-2 border-t border-slate-200 dark:border-white/5 space-y-2 bg-slate-50 dark:bg-white/[0.02]">
        {visibleQueued.length > 0 && (
          <div className="px-2 py-1.5 text-[12px] rounded-md border border-amber-300/40 bg-amber-50/80 dark:bg-amber-500/10 dark:border-amber-500/20">
            <div className="flex items-center gap-1.5 text-amber-600 dark:text-amber-400 font-medium select-none">
              <span className="w-1.5 h-1.5 rounded-full bg-amber-500 animate-pulse" />
              <span className="flex-1">{`${visibleQueued.length} message${visibleQueued.length > 1 ? 's' : ''} queued — agent is busy`}</span>
            </div>
            <div className="mt-1 space-y-0.5 text-amber-700 dark:text-amber-300/80">
              {visibleQueued.map((item) => queuedHere(item, here) ? (
                <div key={item.id} className="group flex items-center gap-1 pl-3">
                  <span className="flex-1 truncate">{item.preview}</span>
                  {offerSteer(item) && (
                    <button
                      onClick={() => steerQueued(item)}
                      className="shrink-0 inline-flex items-center gap-0.5 text-[10px] font-semibold px-1.5 py-0.5 rounded bg-amber-200/60 dark:bg-amber-500/20 hover:bg-amber-300/70 dark:hover:bg-amber-500/35 transition-colors"
                      title="Send this message now, into the running turn"
                    >
                      <CornerDownRight size={10} /> Steer
                    </button>
                  )}
                  <button
                    onClick={async () => {
                      const taken = await takeQueued(item);
                      if (!taken) return;
                      // Back in the input for the person to change and send again;
                      // a draft already there is kept above it.
                      setChatInput((draft) => (draft.trim() ? `${draft}\n\n${taken.message ?? ''}` : taken.message ?? ''));
                      for (const image of taken.images ?? []) addImage(image);
                      inputRef.current?.focus();
                    }}
                    className="shrink-0 p-0.5 rounded opacity-60 hover:opacity-100 hover:bg-amber-200/60 dark:hover:bg-amber-500/25 transition-opacity"
                    title="Edit: take this message out of the queue and back into the input"
                  >
                    <Pencil size={10} />
                  </button>
                  <button
                    onClick={() => { void takeQueued(item); }}
                    className="shrink-0 p-0.5 rounded opacity-60 hover:opacity-100 hover:bg-amber-200/60 dark:hover:bg-amber-500/25 transition-opacity"
                    title="Remove this message from the queue"
                  >
                    <X size={10} />
                  </button>
                </div>
              ) : (
                <div key={item.id} className="flex items-center gap-1 pl-3">
                  <span className="flex-1 truncate">{item.preview}</span>
                  <span className="shrink-0 text-[10px] opacity-70">{waitingFrom(placeName(item.place ?? '', skills))}</span>
                </div>
              ))}
            </div>
          </div>
        )}
        {activePlan && activePlan.items && activePlan.items.length > 0 && (
          <TodoPanel plan={activePlan} />
        )}
        {pendingImages.length > 0 && (
          <div className="flex gap-1.5 px-2 py-1.5 flex-wrap">
            {pendingImages.map((img, idx) => (
              <div key={img.id} className="relative group">
                <img
                  src={`data:image/png;base64,${img.data}`}
                  alt={`Pending ${idx + 1}`}
                  className="w-16 h-16 object-cover rounded-md border border-slate-200 dark:border-white/10"
                />
                <button
                  onClick={() => setPendingImages(prev => prev.filter((p) => p.id !== img.id))}
                  className="absolute -top-1.5 -right-1.5 w-5 h-5 rounded-full bg-red-500 text-white flex items-center justify-center opacity-0 group-hover:opacity-100 transition-opacity"
                  title="Remove image"
                >
                  <X size={10} />
                </button>
              </div>
            ))}
          </div>
        )}
        {activeSkillHint && !slashOpen && (() => {
          const skillMatch = chatInput.match(/^\/([a-zA-Z0-9_-]+)\s*/);
          const skillName = skillMatch?.[1] || '';
          const subcommands = activeSkillHint.split('|').map(s => s.trim()).filter(Boolean);
          return (
            <div className="bg-white dark:bg-[#141414] border border-slate-200 dark:border-white/10 rounded-lg shadow-xl max-h-52 overflow-y-auto">
              <div className="px-3 py-1.5 text-[11px] text-slate-500 border-b border-slate-200 dark:border-white/10">
                {`/${skillName} • Click a command or type it after /${skillName}`}
              </div>
              {subcommands.map((cmd) => {
                const colonIdx = cmd.indexOf(':');
                const cmdText = colonIdx >= 0 ? cmd.substring(0, colonIdx).trim() : cmd;
                const desc = colonIdx >= 0 ? cmd.substring(colonIdx + 1).trim() : '';
                const cmdName = cmdText.split(/\s/)[0];
                return (
                  <button
                    key={cmd}
                    onClick={() => {
                      setChatInput(`/${skillName} ${cmdName} `);
                      setActiveSkillHint(null);
                      inputRef.current?.focus();
                    }}
                    className="w-full px-3 py-2 text-left text-xs hover:bg-slate-100 dark:hover:bg-white/5 border-b border-slate-200 dark:border-white/5 last:border-none"
                  >
                    <span className="font-mono font-bold text-blue-500">{cmdText}</span>
                    {desc && <span className="text-slate-500 dark:text-slate-400 ml-2">{desc}</span>}
                  </button>
                );
              })}
            </div>
          );
        })()}
        <SuggestionRow
          skills={skills}
          hidden={!!isRunning || chatInput.trim() !== '' || pendingImages.length > 0}
          hinted={!mobile}
          onPick={(text) => onSendMessage(text)}
        />
        {voiceBar}
        <div data-testid="chat-input" data-busy={isRunning ? 'true' : 'false'} data-bash={bashMode ? 'true' : undefined}
          className={cn(
            'flex gap-2 p-1.5 rounded-xl border relative items-end',
            bashMode
              ? 'bg-amber-50 border-amber-400 dark:bg-amber-950/50 dark:border-amber-500/50'
              : 'bg-white border-slate-300/80 dark:bg-black/20 dark:border-white/10',
          )}>
          {slashOpen && (
            <div className="absolute bottom-full left-0 right-0 mb-2 bg-white dark:bg-[#141414] border border-slate-200 dark:border-white/10 rounded-lg shadow-xl max-h-52 overflow-y-auto z-[70]">
              <div className="px-3 py-2 text-[11px] text-slate-500 border-b border-slate-200 dark:border-white/10">
                Commands &amp; Skills • Type to filter
              </div>
              {skillSuggestions.map((item, idx) => (
                  <button
                    key={item.key}
                    onClick={() => applySuggestion(item)}
                    className={cn(
                      'w-full px-3 py-2 text-left text-xs border-b border-slate-200 dark:border-white/5 last:border-none',
                      idx === selectedSuggestionIndex
                        ? 'bg-blue-500/10 text-blue-600'
                        : 'hover:bg-slate-100 dark:hover:bg-white/5'
                    )}
                  >
                    <div className={cn('font-bold', item.key.startsWith('cmd-') ? 'text-amber-500' : 'text-blue-500')}>{item.label}</div>
                    {item.description && <div className="text-slate-500 text-[11px]">{item.description}</div>}
                  </button>
                ))}
              {skillSuggestions.length === 0 && (
                <div className="p-3 text-[11px] text-slate-500 italic">No matching commands or skills</div>
              )}
            </div>
          )}
          {showAgentDropdown && (
            <div className="absolute bottom-full left-0 right-0 mb-2 bg-white dark:bg-[#141414] border border-slate-200 dark:border-white/10 rounded-lg shadow-xl max-h-48 overflow-y-auto z-[70]">
              {mainAgents
                .filter((agent) => agent.name.toLowerCase().includes(agentFilter))
                .map((agent) => (
                  <button
                    key={agent.name}
                    onClick={() => {
                      setChatInput(completeAgentMention(chatInput, agent.name));
                      setShowAgentDropdown(false);
                      setSelectedAgent(agent.name.toLowerCase());
                    }}
                    className="w-full px-3 py-2 text-left hover:bg-slate-100 dark:hover:bg-white/5 text-xs border-b border-slate-200 dark:border-white/5 last:border-none"
                  >
                    <div className="font-bold text-purple-500">@@{agent.name.charAt(0).toUpperCase() + agent.name.slice(1)}</div>
                    <div className="text-slate-500 text-[11px]">{agent.description}</div>
                  </button>
                ))}
            </div>
          )}
          {fileDropdownVisible && (
            <div className="absolute bottom-full left-0 right-0 mb-2 bg-white dark:bg-[#141414] border border-slate-200 dark:border-white/10 rounded-lg shadow-xl max-h-56 overflow-y-auto z-[70]">
              {leadAgents.map((agent, idx) => {
                const label = agentMentionLabel(agent, mentionLang);
                const others = [agent.name.charAt(0).toUpperCase() + agent.name.slice(1), ...(agent.aliases ?? [])].filter((n) => n.toLowerCase() !== label.toLowerCase());
                return (
                  <button
                    key={`agent-${agent.name}`}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => applyLeadAgent(agent)}
                    className={cn(
                      'w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-white/5 text-xs border-b border-slate-200 dark:border-white/5 last:border-none flex items-center gap-2',
                      idx === selectedSuggestionIndex && 'bg-blue-500/10'
                    )}
                  >
                    <span className="w-5 h-5 rounded-full bg-purple-500/15 text-purple-600 dark:text-purple-300 flex items-center justify-center text-[11px] font-semibold shrink-0">
                      {label.charAt(0)}
                    </span>
                    <span className="font-semibold text-purple-600 dark:text-purple-300">@{label}</span>
                    {others.length > 0 && <span className="text-slate-400 text-[11px]">{others.join(' · ')}</span>}
                    <span className="text-slate-500 text-[11px] truncate min-w-0 flex-1">{agent.description}</span>
                  </button>
                );
              })}
              {projectRoot && !fileSearchMode && fileBrowsePath && (
                <div className="px-3 py-1.5 text-[11px] text-slate-500 dark:text-slate-400 border-b border-slate-200 dark:border-white/5 font-mono truncate">
                  {fileBrowsePath}
                </div>
              )}
              {!projectRoot ? null : fileEntriesLoading ? (
                <div className="p-3 text-[11px] text-slate-500 italic">Loading...</div>
              ) : filteredFileEntries.length === 0 ? (
                leadAgents.length === 0 && <div className="p-3 text-[11px] text-slate-500 italic">No matching files</div>
              ) : (
                filteredFileEntries.map((entry) => (
                  <button
                    key={entry.path}
                    onClick={() => {
                      if (entry.isDir) {
                        // Navigate into directory
                        const newPath = fileSearchMode ? entry.path + '/' : fileBrowsePath + entry.name + '/';
                        setChatInput(completeFileMention(chatInput, newPath, false));
                        setFileBrowsePath(newPath);
                        setFileFilter('');
                        setFileSearchMode(false);
                        setSelectedSuggestionIndex(0);
                        fetchFileEntries(newPath);
                      } else {
                        // Complete file mention
                        const fullPath = fileSearchMode ? entry.path : fileBrowsePath + entry.name;
                        setChatInput(completeFileMention(chatInput, fullPath, true));
                        setShowFileDropdown(false);
                        setFileFilter('');
                        setFileBrowsePath('');
                        setFileSearchMode(false);
                      }
                    }}
                    className={cn(
                      'w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-white/5 text-xs border-b border-slate-200 dark:border-white/5 last:border-none flex items-center gap-2',
                      leadAgents.length + filteredFileEntries.indexOf(entry) === selectedSuggestionIndex && 'bg-blue-500/10'
                    )}
                  >
                    {entry.isDir ? (
                      <FolderOpen size={13} className="text-amber-500 shrink-0" />
                    ) : (
                      <FileText size={13} className="text-slate-400 shrink-0" />
                    )}
                    {fileSearchMode ? (
                      <span className="font-mono truncate">{entry.path}</span>
                    ) : (
                      <span className={entry.isDir ? 'font-semibold' : ''}>{entry.name}</span>
                    )}
                  </button>
                ))
              )}
            </div>
          )}
          {!addressee && inferred && (
            <span data-testid="chat-addressee" data-inferred="true" data-no-i18n
              title={zh ? `发给 ${labelOf(inferred)}` : `To ${labelOf(inferred)}`}
              className={cn('shrink-0 self-end mb-1.5 inline-flex items-center rounded-full border border-dashed border-purple-400/50 text-purple-600/80 dark:text-purple-300/80 px-2 py-0.5 font-medium', mobile ? 'text-[14px]' : 'text-[12px]')}>
              @{labelOf(inferred)}
            </span>
          )}
          {addressee && (
            <span data-testid="chat-addressee" data-no-i18n
              className={cn('shrink-0 self-end mb-1.5 inline-flex items-center gap-0.5 rounded-full bg-purple-500/10 text-purple-600 dark:text-purple-300 pl-2 pr-1 py-0.5 font-medium', mobile ? 'text-[14px]' : 'text-[12px]')}>
              @{labelOf(addressee)}
              <button type="button" onClick={() => { setAddressee(''); inputRef.current?.focus(); }}
                className="rounded-full p-0.5 opacity-60 hover:opacity-100 hover:bg-purple-500/15" title={zh ? '移除' : 'Remove'} aria-label={zh ? '移除' : 'Remove'}>
                <X size={11} />
              </button>
            </span>
          )}
          <div className="relative flex-1 min-w-0">
          {bangFull && (
            <div
              aria-hidden
              className={cn(
                'pointer-events-none absolute inset-0 overflow-hidden whitespace-pre leading-5',
                mobile ? 'px-2 py-2.5 text-[16px]' : 'px-1.5 py-1.5 text-[14px]',
              )}
            >
              <span className="invisible">{chatInput}</span>
              <span data-testid="bang-hint" className="text-amber-700/45 dark:text-amber-200/40">{bangFull.slice(chatInput.length)}</span>
            </div>
          )}
          <textarea
            ref={inputRef}
            data-testid="chat-textarea"
            value={chatInput}
            onPaste={handlePaste}
            onDrop={handleDrop}
            onDragOver={handleDragOver}
            onChange={(e) => {
              const val = setWords(e.target.value, (e.nativeEvent as InputEvent).isComposing);

              const mention = mentionInProgress(val);
              if (mention) {
                setShowAgentDropdown(mention.kind === 'agent');
                setShowFileDropdown(mention.kind !== 'agent');
                setMentionAtStart(mention.kind === 'lead-agent');
                setShowSkillDropdown(false);
                setSelectedSuggestionIndex(0);
                if (mention.kind === 'agent') {
                  setAgentFilter(mention.filter);
                } else if (mention.kind === 'lead-agent') {
                  setFileFilter(mention.filter);
                  setFileSearchMode(true);
                  setFileBrowsePath('');
                } else if (mention.kind === 'file-browse') {
                  setFileFilter(mention.filter);
                  setFileSearchMode(false);
                  if (mention.dir !== fileBrowsePath || fileEntries.length === 0) {
                    setFileBrowsePath(mention.dir);
                    fetchFileEntries(mention.dir);
                  }
                } else {
                  setFileFilter(mention.query);
                  setFileSearchMode(true);
                  setFileBrowsePath('');
                  searchFiles(mention.query);
                }
                return;
              }

              // Skill dropdown: a `/` that starts a word (input start or after a
              // space) and has no space after it yet. A `/` inside a word — a
              // URL, a file path — is just text.
              const lastSlash = val.lastIndexOf('/');
              if (lastSlash >= 0 && (lastSlash === 0 || /\s/.test(val[lastSlash - 1])) && !/\s/.test(val.slice(lastSlash))) {
                // Only trigger skill dropdown if the `/` is not part of a file path (i.e. after `@`)
                const atIdx = val.lastIndexOf('@');
                if (atIdx < 0 || lastSlash < atIdx) {
                  setSkillFilter(val.substring(lastSlash + 1).toLowerCase());
                  setShowSkillDropdown(true);
                  setShowAgentDropdown(false);
                  setShowFileDropdown(false);
                  setSelectedSuggestionIndex(0);
                  return;
                }
              }

              // No dropdown — but check for skill argument hint
              setShowSkillDropdown(false);
              setShowAgentDropdown(false);
              setShowFileDropdown(false);

              // Show argument hint when user typed "/skillname " (skill + space, no subcommand yet)
              const skillMatch = val.match(/^\/([a-zA-Z0-9_-]+)(\s*)(.*)$/);
              if (skillMatch && skillMatch[2]) {
                const afterSkill = skillMatch[3].trim();
                if (!afterSkill) {
                  // Just "/skillname " — show hint
                  const matched = skills.find(
                    (s) => s.name.toLowerCase() === skillMatch[1].toLowerCase() && s.argument_hint
                  );
                  setActiveSkillHint(matched?.argument_hint ?? null);
                } else {
                  // User started typing subcommand — hide hint
                  setActiveSkillHint(null);
                }
              } else {
                setActiveSkillHint(null);
              }
            }}
            onKeyDown={(e) => {
              // Ignore Enter during IME composition (e.g. Chinese pinyin input)
              if (e.key === 'Enter' && (e.nativeEvent.isComposing || e.keyCode === 229)) return;
              // Tab or → takes the grey hint into the input; Enter then sends it.
              // The model's hint shows only on an empty input, so → has nothing
              // else to do. A `!` hint shows after what was typed, and → still
              // moves the caret when it is not already at the end.
              const atEnd = e.currentTarget.selectionStart === chatInput.length
                && e.currentTarget.selectionEnd === chatInput.length;
              if (bangFull && atEnd && !e.shiftKey && (e.key === 'Tab' || e.key === 'ArrowRight')) {
                e.preventDefault();
                setChatInput(bangFull);
                return;
              }
              if (hint && ((e.key === 'Tab' && !e.shiftKey) || e.key === 'ArrowRight')) {
                e.preventDefault();
                setChatInput(hint);
                return;
              }
              // Backspace at the very start of the words takes the chip off.
              if (e.key === 'Backspace' && addressee && e.currentTarget.selectionStart === 0 && e.currentTarget.selectionEnd === 0) {
                e.preventDefault();
                setAddressee('');
                return;
              }
              // Skill dropdown keyboard nav
              if (slashOpen) {
                if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
                  e.preventDefault();
                  const delta = e.key === 'ArrowDown' ? 1 : -1;
                  setSelectedSuggestionIndex((prev) => (prev + delta + skillSuggestions.length) % skillSuggestions.length);
                  return;
                }
                if (e.key === 'Enter') {
                  // Typed in full already: Enter runs it instead of completing it.
                  const typed = chatInput.trim().split(/\s+/).pop();
                  if (skillSuggestions.some((item) => item.label === typed)) {
                    e.preventDefault();
                    setShowSkillDropdown(false);
                    send();
                    return;
                  }
                  e.preventDefault();
                  const selected = skillSuggestions[selectedSuggestionIndex];
                  if (selected) applySuggestion(selected);
                  return;
                }
              }

              // `@` dropdown keyboard nav: agents (leading `@` only), then files
              if (fileDropdownVisible && mentionRowCount > 0) {
                if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
                  e.preventDefault();
                  const delta = e.key === 'ArrowDown' ? 1 : -1;
                  setSelectedSuggestionIndex((prev) => (prev + delta + mentionRowCount) % mentionRowCount);
                  return;
                }
                const agent = leadAgents[selectedSuggestionIndex];
                if (agent && (e.key === 'Enter' || e.key === 'Tab')) {
                  e.preventDefault();
                  applyLeadAgent(agent);
                  return;
                }
                const entry = fileRows[selectedSuggestionIndex - leadAgents.length];
                if (e.key === 'Enter' || (e.key === 'Tab' && entry?.isDir)) {
                  e.preventDefault();
                  if (!entry) return;
                  if (entry.isDir) {
                    const newPath = fileSearchMode ? entry.path + '/' : fileBrowsePath + entry.name + '/';
                    setChatInput(completeFileMention(chatInput, newPath, false));
                    setFileBrowsePath(newPath);
                    setFileFilter('');
                    setFileSearchMode(false);
                    setSelectedSuggestionIndex(0);
                    fetchFileEntries(newPath);
                  } else {
                    const fullPath = fileSearchMode ? entry.path : fileBrowsePath + entry.name;
                    setChatInput(completeFileMention(chatInput, fullPath, true));
                    setShowFileDropdown(false);
                    setFileFilter('');
                    setFileBrowsePath('');
                    setFileSearchMode(false);
                  }
                  return;
                }
              }

              // Agent dropdown keyboard nav
              if (showAgentDropdown) {
                const filteredAgents = mainAgents.filter((a) => a.name.toLowerCase().includes(agentFilter));
                if (filteredAgents.length > 0) {
                  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
                    e.preventDefault();
                    const delta = e.key === 'ArrowDown' ? 1 : -1;
                    setSelectedSuggestionIndex((prev) => (prev + delta + filteredAgents.length) % filteredAgents.length);
                    return;
                  }
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    const agent = filteredAgents[selectedSuggestionIndex];
                    if (!agent) return;
                    setChatInput(completeAgentMention(chatInput, agent.name));
                    setShowAgentDropdown(false);
                    setSelectedAgent(agent.name.toLowerCase());
                    return;
                  }
                }
              }

              // Send on Enter (only when no dropdown open)
              if (e.key === 'Enter' && !e.shiftKey && !slashOpen && !showAgentDropdown && !fileDropdownVisible) {
                e.preventDefault();
                send();
              }
              if (e.key === 'Escape') {
                if (overlay && onDismissOverlay) {
                  onDismissOverlay();
                }
                setShowSkillDropdown(false);
                setShowAgentDropdown(false);
                setShowFileDropdown(false);
              }
            }}
            placeholder={hint ? `${hint}   ⇥ Tab / →` : manyAddressable && !addressee ? (zh ? `发给 ${defaultName}` : `To ${defaultName}`)
              : mobile || addressee ? "Message..." : "Message... (/f files, / skills, Shift+Enter newline)"}
            rows={1}
            className={cn(
              "relative w-full bg-transparent border-none outline-none resize-none leading-5 overflow-y-hidden",
              bashMode && "text-amber-950 dark:text-amber-100",
              mobile ? "px-2 py-2.5 text-[16px] min-h-[42px] max-h-[160px]" : "px-1.5 py-1.5 text-[14px] min-h-[34px] max-h-[200px]",
            )}
          />
          </div>
          {isRunning && selectedMainRunningRunId && onCancelAgentRun && (
            <button
              onClick={() => onCancelAgentRun(selectedMainRunningRunId)}
              className={cn(
                "rounded-lg bg-red-500 text-white flex items-center justify-center gap-1 hover:bg-red-600 transition-colors",
                mobile ? "h-10" : "h-8",
                stopPlace ? "px-2 max-w-[45%] text-[12px] font-medium" : mobile ? "w-10" : "w-8",
              )}
              title={stopPlace ? stopLabel(stopPlace) : "Stop agent"}
            >
              <Square size={mobile ? 14 : 12} fill="currentColor" className="shrink-0" />
              {stopPlace && <span className="truncate">{stopLabel(stopPlace)}</span>}
            </button>
          )}
          {talkButton}
          <button
            onClick={send}
            className={cn(
              "rounded-lg bg-blue-600 text-white flex items-center justify-center hover:bg-blue-500 transition-colors",
              mobile ? "w-10 h-10" : "w-8 h-8",
            )}
            title="Send"
          >
            <Send size={mobile ? 16 : 14} />
          </button>
        </div>
      </div>
    </>
  );
};
