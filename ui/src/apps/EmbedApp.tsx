/**
 * Embed entry — chat-only surface for skill iframes and VS Code extension.
 * Pinned to a single session; no header, sidebar, settings, or missions.
 *
 * URL params:
 *   session  — pinned session id (skill iframe path)
 *   skill    — bound skill name (marks the session as skill-session)
 *   project  — VS Code project root (auto-creates/resumes a "VS Code" session)
 *   hide_toolbar — 1 to hide the compact toolbar (when parent provides its own chrome)
 *   params   — JSON: the values the page's sessions are bound to (`mount(el, {params})`);
 *              every new chat here carries them, and the list shows only sessions bound so
 */
import React, { useCallback, useEffect, useMemo, useRef } from 'react';
import { pageImages, pageSender } from '../lib/chatImage.mts';
import { chatAgentOf, defaultResponder, memberModel, type SessionMember } from '../lib/sessionMembers.mts';
import { Plus } from 'lucide-react';
import { ChatWidget } from '../components/chat';
import { AppToolFolds } from '../components/chat/appToolFolds';
import { ToastContainer } from '../components/ToastContainer';
import { useSessionStore } from '../stores/sessionStore';
import { useServerStore, isSessionBusy } from '../stores/serverStore';
import { useChatStore } from '../stores/chatStore';
import { useInteractionStore } from '../stores/interactionStore';
import { useUiStore } from '../stores/uiStore';
import { useUserStore } from '../stores/userStore';
import { useSuggestionStore } from '../stores/suggestionStore';
import type { SessionInfo } from '../types';
import { useChatActions } from '../hooks/useChatActions';
import { useRunInfo } from '../hooks/useRunInfo';
import { useRunningElsewhere } from '../hooks/useRunningElsewhere';
import { pagePlace, workingIn } from '../lib/dayFold.mts';
import { waitingHere } from '../lib/askQueue.mts';
import { postToParent, fromParent } from '../lib/parentFrame';
import { lastRefusal, openModelsSettings, resendOnOwnModel } from '../lib/ownModel';
import { pageAgent, setPageAgent } from '../lib/pageAgent';
import { boundTo, parseBinding } from '../lib/sessionBinding.mts';
import { startNewChat } from '../lib/newChat';
import { startPresenceBeat } from '../lib/presence';
import { isOldClaude } from '../lib/oldClaude.mts';

const params = new URLSearchParams(window.location.search);
const pinnedSession = params.get('session') || '';
const pinnedSkill = params.get('skill') || '';
const pinnedModel = params.get('model') || '';
// A page on a test save must never start or open a chat on the main one.
const pinnedParams = parseBinding(params.get('params'));
// The skill's own agent (the page's `mount({ agentId })`): its hidden reports
// go to it, and its stream is the one the page's turn handlers hear.
setPageAgent(params.get('agent') || '');
const vscProject = params.get('project') || '';
const hideToolbar = params.get('hide_toolbar') === '1';

/** The session list as soon as page_state has filled it, or empty after `ms`. */
function sessionsOnceLoaded(ms: number): Promise<SessionInfo[]> {
  const now = useSessionStore.getState().allSessions;
  if (now.length > 0) return Promise.resolve(now);
  return new Promise((resolve) => {
    const done = (list: SessionInfo[]) => {
      clearTimeout(timer);
      unsubscribe();
      resolve(list);
    };
    const timer = setTimeout(() => done([]), ms);
    const unsubscribe = useSessionStore.subscribe((s) => {
      if (s.allSessions.length > 0) done(s.allSessions);
    });
  });
}

/** Detect remote/tunnel mode (blob iframe with injected instance meta tag). */
const isRemoteMode = typeof document !== 'undefined' && !!document.querySelector('meta[name="linggen-instance"]');

export const EmbedApp: React.FC = () => {
  // Narrow reads: a whole-store subscription re-rendered the embed on every
  // token-rate tick while a reply streamed.
  const sessions = useSessionStore((s) => s.sessions);
  const activeSessionId = useSessionStore((s) => s.activeSessionId);
  const agents = useServerStore((s) => s.agents);
  // A person picks only an agent a person may address.
  const addressable = useMemo(() => agents.filter((a) => !a.internal), [agents]);
  // The picker lists the session's members; before they are known, the
  // agents a person may address (any of them joins when picked).
  const sessionMembers = useUiStore((s) => s.sessionMembers);
  const memberList: SessionMember[] = useMemo(
    () => (sessionMembers.length > 0 ? sessionMembers : addressable.map((a) => ({ id: a.name.toLowerCase() }))),
    [sessionMembers, addressable],
  );
  const selectedAgent = useServerStore((s) => s.selectedAgent);
  const projectStore = useSessionStore.getState();
  const agentStore = useServerStore.getState();

  const isRunning = useServerStore((s) => isSessionBusy(s, activeSessionId));

  // Only this surface opts in. A skill session opened in MainApp still shows every tool row.
  const foldAppTools = useSessionStore((s) => {
    if (!pinnedSession || !pinnedSkill || vscProject || !s.activeSessionId || s.isMissionSession) return false;
    if (!s.isSkillSession || s.activeSkillName !== pinnedSkill) return false;
    const session = s.allSessions.find((item) => item.id === s.activeSessionId)
      ?? s.appSessions.find((item) => item.id === s.activeSessionId);
    return session?.work !== 'code' && session?.creator !== 'mission' && session?.creator !== 'external';
  });
  const [opened, setOpened] = React.useState<Set<string>>(() => new Set());
  const toolFolds = useMemo(() => foldAppTools ? {
    opened,
    sessionId: activeSessionId,
    toggle: (key: string) => setOpened((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    }),
  } : null, [foldAppTools, opened, activeSessionId]);

  // An app's chat lists its skill's sessions bound exactly as this one.
  const boundParams = useSessionStore((s) => s.boundParams);
  const [skillSessions, setSkillSessions] = React.useState<SessionInfo[]>([]);
  const listed = useMemo(
    () => (pinnedSkill ? boundTo(skillSessions, boundParams) : sessions).filter((session) => !isOldClaude(session)),
    [skillSessions, boundParams, sessions],
  );
  const loadSkillSessions = useCallback(async (): Promise<SessionInfo[]> => {
    if (!pinnedSkill) return [];
    try {
      const r = await fetch(`/api/skill-sessions?skill=${encodeURIComponent(pinnedSkill)}`);
      const list: SessionInfo[] = (await r.json())?.sessions ?? [];
      setSkillSessions(list);
      useSessionStore.setState({ appSessions: list });
      return list;
    } catch {
      return [];
    }
  }, []);
  const newChat = useCallback(() => {
    if (!pinnedSkill) return projectStore.createSession();
    return startNewChat();
  }, [projectStore]);

  // Both the toolbar and /new change the active id through startNewChat.
  useEffect(() => {
    if (pinnedSkill && activeSessionId) void loadSkillSessions();
  }, [activeSessionId, loadSkillSessions]);

  // An app's chat beats as that app: typing here never reaches the app page's
  // own beat, and the engine keeps the time each app is in use from both.
  useEffect(() => (pinnedSkill ? startPresenceBeat(pinnedSkill) : undefined), []);

  // A question waiting here — a permission card or hers — is told to the page
  // (`asking`), so a page that keeps this chat out of sight shows it: a card
  // in a closed column is never answered (lib/askQueue.mts `waitingHere`).
  const asking = useInteractionStore((s) => {
    const { waiting, permission } = waitingHere(activeSessionId ? s.askQueues[activeSessionId] : undefined, pagePlace(pinnedSkill));
    return waiting ? (permission ? 'permission' : 'question') : '';
  });
  const toldAsking = useRef('');
  useEffect(() => {
    if (!activeSessionId || asking === toldAsking.current) return;
    toldAsking.current = asking;
    const payload = { sessionId: activeSessionId, waiting: asking !== '', permission: asking === 'permission' };
    postToParent({ type: 'linggen-skill-event', event: 'asking', payload });
  }, [asking, activeSessionId]);

  // --- Run info + chat actions (for clipboard bridge) ---
  const { runningMainRunIds, runningRunIdBySession } = useRunInfo();
  // In the day the running turn may stand in another place: say where.
  const runningAtName = useRunningElsewhere(activeSessionId ? runningRunIdBySession[activeSessionId] : undefined);
  const scrollToBottomNoop = useCallback(() => {}, []);
  const { clearChat, sendChatMessage } = useChatActions(scrollToBottomNoop, runningMainRunIds);

  // --- Init: pin session or auto-create VS Code session ---
  const initRef = useRef(false);
  useEffect(() => {
    if (initRef.current) return;
    initRef.current = true;

    // Skill-bound iframe: session created by SDK wrapper.
    // Clear selectedProjectRoot in memory so API calls use the session's cwd.
    if (pinnedSession) {
      useSessionStore.setState({
        activeSessionId: pinnedSession,
        selectedProjectRoot: '',
        boundParams: pinnedParams,
        ...(pinnedSkill ? { isSkillSession: true, activeSkillName: pinnedSkill } : {}),
      });
      // Honor the model the host skill pinned (?model=…). useChatActions reads
      // uiStore.sessionModel at send time; without this the run silently falls
      // back to the engine default and the selector shows "Default (…)".
      if (pinnedModel) useUiStore.getState().setSessionModel(pinnedModel);
      const cs = useChatStore.getState();
      cs.setActiveSession(pinnedSession);
      cs.fetchSessionState();
      // The session's members, and the model it keeps for the one this chat
      // speaks with. page_state omits all_sessions for embed views, so read
      // them from the skill-sessions endpoint (the one list that reaches an
      // embed). A host-pinned ?model= still wins.
      if (pinnedSkill) {
        loadSkillSessions().then((list) => {
          const sess = list.find((s) => s.id === pinnedSession);
          const members: SessionMember[] = sess?.agents ?? [];
          useUiStore.getState().setSessionMembers(members);
          const model = memberModel(members, chatAgentOf(useServerStore.getState().selectedAgent, members));
          if (model && !pinnedModel) useUiStore.getState().setSessionModel(model);
          // Opened straight on a bound session, no `params` given: its own
          // binding is this chat's — a new chat here stays on that save.
          if (Object.keys(pinnedParams).length === 0 && sess?.params && Object.keys(sess.params).length > 0) {
            useSessionStore.setState({ boundParams: { ...sess.params } });
          }
        });
      }
      return;
    }

    // VS Code compact mode: auto-create/resume project session.
    if (!vscProject) return;
    useSessionStore.getState().setSelectedProjectRoot(vscProject);
    (async () => {
      try {
        // The session list arrives with the first page_state event, not over
        // HTTP; give it a moment before deciding there is no VS Code session.
        const sessionList = await sessionsOnceLoaded(3000);
        const existing = sessionList.find(
          (s) => s.title?.startsWith('VS Code') && (s.project ?? s.repo_path) === vscProject,
        );
        if (existing) {
          useSessionStore.getState().setActiveSessionId(existing.id);
        } else {
          const createResp = await fetch('/api/sessions', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ project_root: vscProject, title: 'VS Code' }),
          });
          const created = await createResp.json();
          useSessionStore.getState().setActiveSessionId(created.id);
        }
      } catch (e) {
        console.error('Embed session init error:', e);
      }
    })();
  }, [loadSkillSessions]);

  // The chat shows the active session's own messages: switched to another
  // session (the list, a New chat), it moves to that session's bucket and
  // loads it — its events never land in the first one's.
  useEffect(() => {
    const cs = useChatStore.getState();
    if (!activeSessionId || cs._activeSessionId === activeSessionId) return;
    cs.setActiveSession(activeSessionId);
    const interaction = useInteractionStore.getState();
    interaction.setQueuedMessages([]);
    interaction.setActivePlan(null);
    interaction.setPendingPlan(null);
    interaction.setPendingPlanAgentId(null);
    cs.fetchSessionState();
  }, [activeSessionId]);

  // --- Clipboard + skill command bridge (postMessage from parent page) ---
  const clearChatRef = useRef(clearChat);
  const sendChatMessageRef = useRef(sendChatMessage);
  useEffect(() => { clearChatRef.current = clearChat; sendChatMessageRef.current = sendChatMessage; }, [clearChat, sendChatMessage]);

  useEffect(() => {
    // Apply VS Code dark theme only outside skill iframes (skill pages follow system scheme).
    const applyCompactTheme = !pinnedSkill;
    if (applyCompactTheme) {
      document.documentElement.setAttribute('data-compact', '');
    }
    const handleMessage = (e: MessageEvent) => {
      // A VS Code webview frames us from its own scheme; nobody else may.
      const trusted = fromParent(e) || e.origin.startsWith('vscode-webview:');
      if (!trusted || e.data?.type !== 'linggen-clipboard') return;
      const sel = window.getSelection();
      const text = sel?.toString();
      switch (e.data.action) {
        case 'copy': if (text) navigator.clipboard.writeText(text).catch(() => {}); break;
        // The selection goes only once the clipboard holds it.
        case 'cut': if (text) navigator.clipboard.writeText(text).then(() => { document.execCommand('delete'); }, () => {}); break;
        case 'selectAll': document.execCommand('selectAll'); break;
      }
    };
    const handleCopy = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key === 'c' && !e.shiftKey && !e.altKey) {
        const sel = window.getSelection();
        const text = sel?.toString();
        if (text) { e.preventDefault(); navigator.clipboard.writeText(text).catch(() => {}); }
      }
    };
    const handleSkillCommand = (e: MessageEvent) => {
      // Only the skill page that frames us, on our own origin, may make the chat send.
      if (!fromParent(e) || e.data?.type !== 'linggen-skill') return;
      const { action, payload } = e.data;
      switch (action) {
        case 'send': {
          // `heard`: the page's microphone heard it (shared/chat-bridge.js send).
          sendChatMessageRef.current(payload?.text || '', undefined, undefined, payload?.heard === true ? { heard: true } : undefined);
          break;
        }
        case 'send_hidden': {
          const hiddenText = payload?.text || '';
          // A page's report is for the skill's own agent — never whoever
          // `@@name` last left the chat with.
          if (hiddenText) sendChatMessageRef.current(`[HIDDEN] ${hiddenText}`, pageAgent() || undefined);
          break;
        }
        case 'add_message': {
          // A page's own turn, shown here only: its pictures as thumbnails, and
          // `from` (an agent id, e.g. 'yinyue') labels whose it is.
          const isUser = payload?.role === 'user';
          const images = pageImages(payload?.images);
          useChatStore.getState().addMessage({
            role: isUser ? 'user' as const : 'agent' as const,
            from: pageSender(payload?.from) ?? (isUser ? 'user' : 'assistant'),
            to: '',
            text: payload?.text || '',
            timestamp: new Date().toLocaleTimeString(),
            timestampMs: Date.now(),
            isGenerating: false,
            ...(images.length ? { images } : {}),
          });
          break;
        }
        case 'clear':
          clearChatRef.current();
          break;
        case 'use_own_model': {
          // The page's card for a refused turn (chat.useOwnModel): Settings →
          // Models, and once a model is added the refused turn goes again.
          openModelsSettings();
          const row = lastRefusal();
          if (row) {
            void resendOnOwnModel(row, (failed) => {
              useChatStore.getState().removeMessage(failed);
              if (failed.resend) sendChatMessageRef.current(failed.resend.text, failed.resend.agentId);
            }, new AbortController().signal);
          }
          break;
        }
        case 'set_suggestions': {
          // The page's buttons for what is on screen (chat.setSuggestions).
          const sid = useSessionStore.getState().activeSessionId;
          useSuggestionStore.getState().setPage(sid, payload?.items);
          break;
        }
      }
    };
    window.addEventListener('message', handleSkillCommand);
    window.addEventListener('message', handleMessage);
    document.addEventListener('keydown', handleCopy);
    // Tell the parent skill page we can now receive posted messages — its
    // chat-bridge queues sends until it sees life from this iframe.
    postToParent({ type: 'linggen-skill-event', event: 'ready', payload: {} });
    return () => {
      window.removeEventListener('message', handleSkillCommand);
      window.removeEventListener('message', handleMessage);
      document.removeEventListener('keydown', handleCopy);
      if (applyCompactTheme) {
        document.documentElement.removeAttribute('data-compact');
      }
    };
  }, []);

  // --- Remote mode: gate rendering until transport is connected ---
  const connectionStatus = useUserStore((s) => s.connectionStatus);
  if (isRemoteMode && connectionStatus === 'disconnected') {
    return (
      <div className="h-screen flex items-center justify-center bg-white dark:bg-[#0b0e14]">
        <div className="text-center space-y-4">
          <div className="inline-block animate-spin rounded-full h-10 w-10 border-4 border-slate-200 dark:border-slate-700 border-t-emerald-500" />
          <p className="text-slate-500 dark:text-slate-400 text-sm">Connecting to linggen server…</p>
        </div>
      </div>
    );
  }

  return (
    <>
      <ToastContainer />
      <div className="flex flex-col h-screen bg-slate-100/70 dark:bg-[#0a0a0a] text-slate-900 dark:text-slate-200 font-sans overflow-hidden">
        {!hideToolbar && (
          <div className="flex items-center gap-1.5 px-2 py-1 border-b border-slate-200 dark:border-white/10 bg-white dark:bg-[#0f0f0f] flex-shrink-0">
            <select
              value={selectedAgent}
              onChange={(e) => agentStore.setSelectedAgent(e.target.value)}
              title="Who this chat speaks with — the session's members"
              className="text-xs bg-slate-100 dark:bg-white/5 border border-slate-200 dark:border-white/10 rounded px-1.5 py-0.5 text-slate-700 dark:text-slate-300 outline-none max-w-[5rem]"
            >
              <option value="">{defaultResponder(memberList)}</option>
              {memberList.map((m) => <option key={m.id} value={m.id}>{m.id}</option>)}
            </select>
            <select
              value={activeSessionId || ''}
              onChange={(e) => { projectStore.setActiveSessionId(e.target.value || null); projectStore.setIsMissionSession(false); }}
              className="text-xs bg-slate-100 dark:bg-white/5 border border-slate-200 dark:border-white/10 rounded px-1.5 py-0.5 text-slate-700 dark:text-slate-300 outline-none flex-1 min-w-0 truncate"
            >
              {listed.length === 0 && <option value="">No sessions</option>}
              {listed.map((s) => <option key={s.id} value={s.id}>{s.title || s.id.slice(0, 8)}</option>)}
            </select>
            <button
              onClick={() => { void newChat(); }}
              title="New chat session"
              className="p-0.5 rounded hover:bg-slate-200 dark:hover:bg-white/10 text-slate-500 hover:text-slate-700 dark:hover:text-slate-300 transition-colors flex-shrink-0"
            >
              <Plus size={14} />
            </button>
            <span className={`text-[11px] flex-shrink-0 ${isRunning ? 'text-green-500' : 'text-slate-400'}`}>
              {isRunning ? (runningAtName ? workingIn(runningAtName) : 'Running') : 'Idle'}
            </span>
          </div>
        )}

        <div className="flex-1 min-h-0">
          <AppToolFolds.Provider value={toolFolds}>
            <ChatWidget
              sessionId={activeSessionId}
              projectRoot={useSessionStore.getState().selectedProjectRoot}
              mode="compact"
            />
          </AppToolFolds.Provider>
        </div>
      </div>

      <style>{`
        html[data-compact] { --vsc-bg: #1e1e1e; --vsc-sidebar: #252526; --vsc-input: #3c3c3c; --vsc-border: #3c3c3c; --vsc-fg: #cccccc; --vsc-fg-muted: #858585; --vsc-accent: #0e639c; color-scheme: dark; }
        html[data-compact] .dark\\:bg-\\[\\#0a0a0a\\] { background-color: var(--vsc-bg) !important; }
        html[data-compact] .dark\\:bg-\\[\\#0f0f0f\\] { background-color: var(--vsc-sidebar) !important; }
        html[data-compact] .dark\\:bg-white\\/\\[0\\.02\\] { background-color: var(--vsc-sidebar) !important; }
        html[data-compact] .dark\\:bg-white\\/5 { background-color: rgba(255,255,255,0.03) !important; }
        html[data-compact] .dark\\:bg-black\\/20 { background-color: var(--vsc-input) !important; }
        html[data-compact] .dark\\:bg-black\\/30 { background-color: var(--vsc-input) !important; }
        html[data-compact] .dark\\:border-white\\/5, html[data-compact] .dark\\:border-white\\/10 { border-color: var(--vsc-border) !important; }
        html[data-compact] section { border-radius: 0 !important; border: none !important; }
        html[data-compact] .dark\\:text-slate-200 { color: var(--vsc-fg) !important; }
        html[data-compact] .dark\\:text-slate-300 { color: #d4d4d4 !important; }
        html[data-compact] .dark\\:text-slate-400 { color: #969696 !important; }
        html[data-compact] .text-slate-500 { color: #969696 !important; }
        html[data-compact] .text-slate-400 { color: #969696 !important; }
        html[data-compact] .text-slate-600 { color: #b0b0b0 !important; }
        html[data-compact] select, html[data-compact] input, html[data-compact] textarea { color: var(--vsc-fg) !important; background-color: var(--vsc-input) !important; border-color: var(--vsc-border) !important; font-size: 13px !important; }
        html[data-compact] ::placeholder { color: var(--vsc-fg-muted) !important; opacity: 1 !important; }
        html[data-compact] body { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif; font-size: 13px; color: var(--vsc-fg); }
        html[data-compact] .custom-scrollbar::-webkit-scrollbar-thumb { background: rgba(121,121,121,0.4); border-radius: 0; }
        html[data-compact] .custom-scrollbar::-webkit-scrollbar-thumb:hover { background: rgba(121,121,121,0.7); }
        html[data-compact] .custom-scrollbar::-webkit-scrollbar-track { background: transparent; }
        html[data-compact] .dark\\:bg-\\[\\#141414\\] { background-color: var(--vsc-sidebar) !important; }
        html[data-compact] .dark\\:border-amber-500\\/20, html[data-compact] .dark\\:border-amber-500\\/10 { border-color: var(--vsc-border) !important; }
        html[data-compact] .dark\\:bg-amber-500\\/5 { background-color: rgba(255,255,255,0.03) !important; }
        html[data-compact] .dark\\:bg-amber-500\\/10 { background-color: rgba(255,255,255,0.05) !important; }
        html[data-compact] .dark\\:text-amber-400 { color: #cca700 !important; }
        html[data-compact] .dark\\:text-amber-300 { color: #ddb700 !important; }
        html[data-compact] .dark\\:text-amber-300\\/80 { color: rgba(221,183,0,0.8) !important; }
        html[data-compact] .dark\\:hover\\:border-amber-500\\/40:hover { border-color: #cca700 !important; }
        html[data-compact] .dark\\:hover\\:bg-amber-500\\/5:hover { background-color: rgba(255,255,255,0.05) !important; }
        html[data-compact] .dark\\:border-amber-500\\/30 { border-color: rgba(204,167,0,0.4) !important; }
        html[data-compact] .dark\\:border-blue-500\\/20, html[data-compact] .dark\\:border-blue-500\\/10 { border-color: var(--vsc-border) !important; }
        html[data-compact] .dark\\:bg-blue-500\\/5 { background-color: rgba(255,255,255,0.03) !important; }
        html[data-compact] .dark\\:text-blue-400 { color: #569cd6 !important; }
        html[data-compact] .dark\\:hover\\:border-blue-500\\/40:hover { border-color: #569cd6 !important; }
        html[data-compact] .dark\\:bg-blue-500 { background-color: var(--vsc-accent) !important; border-color: var(--vsc-accent) !important; }
        html[data-compact] .dark\\:hover\\:bg-blue-600:hover { background-color: #1177bb !important; }
        html[data-compact] .dark\\:bg-white\\/5 { background-color: var(--vsc-input) !important; border-color: var(--vsc-border) !important; }
        html[data-compact] .dark\\:hover\\:bg-white\\/10:hover { background-color: rgba(255,255,255,0.08) !important; }
        html[data-compact] .dark\\:hover\\:border-red-500\\/40:hover { border-color: #f14c4c !important; }
        html[data-compact] .dark\\:hover\\:text-red-400:hover { color: #f14c4c !important; }
        html[data-compact] .dark\\:hover\\:border-slate-400\\/30:hover { border-color: var(--vsc-fg-muted) !important; }
        html[data-compact] .dark\\:hover\\:text-slate-400:hover { color: #b0b0b0 !important; }
        html[data-compact] .dark\\:hover\\:text-slate-300:hover { color: #d4d4d4 !important; }
        html[data-compact] .dark\\:hover\\:text-amber-400:hover { color: #cca700 !important; }
        html[data-compact] .dark\\:hover\\:border-amber-500\\/30:hover { border-color: rgba(204,167,0,0.4) !important; }
        html[data-compact] .dark\\:bg-amber-600 { background-color: #b8860b !important; }
        html[data-compact] .dark\\:hover\\:bg-amber-700:hover { background-color: #996f0a !important; }
        html[data-compact] section { border-radius: 2px !important; border: 1px solid var(--vsc-border) !important; }
        html[data-compact] .rounded-xl { border-radius: 2px !important; }
        html[data-compact] .rounded-lg { border-radius: 2px !important; }
        html[data-compact] .rounded-md { border-radius: 2px !important; }
        html[data-compact] .shadow-sm { box-shadow: none !important; }
        html[data-compact] .shadow-xl { box-shadow: 0 2px 8px rgba(0,0,0,0.36) !important; }
        html[data-compact] .dark\\:text-green-300 { color: #89d185 !important; }
        html[data-compact] .dark\\:text-blue-300 { color: #569cd6 !important; }
        html[data-compact] .dark\\:text-amber-300 { color: #cca700 !important; }
        html[data-compact] .dark\\:text-indigo-300 { color: #b4a0ff !important; }
        html[data-compact] .dark\\:text-slate-600 { color: #5a5a5a !important; }
        html[data-compact] .dark\\:text-slate-500 { color: #6e6e6e !important; }
        html[data-compact] .dark\\:focus\\:border-amber-500\\/40:focus { border-color: var(--vsc-accent) !important; }
        html[data-compact] .dark\\:focus\\:border-blue-500\\/40:focus { border-color: var(--vsc-accent) !important; }
        html[data-compact] .dark\\:bg-white\\/\\[0\\.02\\] { background-color: var(--vsc-sidebar) !important; }
        html[data-compact] .dark\\:hover\\:bg-white\\/5:hover { background-color: rgba(255,255,255,0.06) !important; }
        html[data-compact] .markdown-body { color: var(--vsc-fg, #ccc) !important; }
        html[data-compact] .markdown-body code { background: rgba(255,255,255,0.1) !important; color: #d4d4d4 !important; }
        html[data-compact] .markdown-body pre { background: rgba(255,255,255,0.06) !important; }
        html[data-compact] .markdown-body pre code { color: #c9d1d9 !important; }
        html[data-compact] .markdown-body th, html[data-compact] .markdown-body td { border-color: rgba(255,255,255,0.15) !important; color: #d4d4d4 !important; }
        html[data-compact] .markdown-body th { background: rgba(255,255,255,0.06) !important; }
        html[data-compact] .markdown-body hr { border-top-color: rgba(255,255,255,0.12) !important; }
        html[data-compact] .markdown-body blockquote { border-left-color: rgba(59,130,246,0.5) !important; color: #b4becd !important; }
        html[data-compact] .markdown-body h1, html[data-compact] .markdown-body h2, html[data-compact] .markdown-body h3, html[data-compact] .markdown-body h4 { color: #e0e0e0 !important; }
        html[data-compact] .hljs { color: #c9d1d9 !important; background: transparent !important; }
        html[data-compact] .hljs-doctag, html[data-compact] .hljs-keyword, html[data-compact] .hljs-template-tag, html[data-compact] .hljs-template-variable, html[data-compact] .hljs-type, html[data-compact] .hljs-variable.language_ { color: #ff7b72 !important; }
        html[data-compact] .hljs-title, html[data-compact] .hljs-title.class_, html[data-compact] .hljs-title.function_ { color: #d2a8ff !important; }
        html[data-compact] .hljs-attr, html[data-compact] .hljs-attribute, html[data-compact] .hljs-literal, html[data-compact] .hljs-meta, html[data-compact] .hljs-number, html[data-compact] .hljs-operator, html[data-compact] .hljs-variable, html[data-compact] .hljs-selector-attr, html[data-compact] .hljs-selector-class, html[data-compact] .hljs-selector-id { color: #79c0ff !important; }
        html[data-compact] .hljs-regexp, html[data-compact] .hljs-string { color: #a5d6ff !important; }
        html[data-compact] .hljs-built_in, html[data-compact] .hljs-symbol { color: #ffa657 !important; }
        html[data-compact] .hljs-comment, html[data-compact] .hljs-code, html[data-compact] .hljs-formula { color: #8b949e !important; }
        html[data-compact] .hljs-name, html[data-compact] .hljs-quote, html[data-compact] .hljs-selector-tag, html[data-compact] .hljs-selector-pseudo { color: #7ee787 !important; }
        html[data-compact] .hljs-subst { color: #c9d1d9 !important; }
        html[data-compact] .hljs-addition { color: #aff5b4 !important; background-color: #033a16 !important; }
        html[data-compact] .hljs-deletion { color: #ffdcd7 !important; background-color: #67060c !important; }
      `}</style>
    </>
  );
};
