import { useApproval } from '../lib/chatApproval';
import { picksMode } from '../lib/sessionBar.mts';
/**
 * Chat action callbacks — sendChatMessage, clearChat, plan actions, copyChat.
 * All state is read via getState() — only scrollToBottom and projectRoot are injected.
 */
import { useCallback, useEffect, useRef } from 'react';
import { useSessionStore, effectiveProjectRoot, openSession, pageSkillName } from '../stores/sessionStore';
import { messageLanding } from '../lib/messageLanding.mts';
import { useServerStore } from '../stores/serverStore';
import { useChatStore } from '../stores/chatStore';
import { useUiStore } from '../stores/uiStore';
import { useSuggestionStore } from '../stores/suggestionStore';
import { useInteractionStore } from '../stores/interactionStore';
import { getTransport } from '../lib/transport';
import { modelSource } from '../lib/modelSource.mts';
import { answerAsk } from '../lib/answerAsk';
import { contentBlockSummary } from '../components/chat/utils/content-block';
import type { AskUserAnswer, ChatMessage, ContentBlock } from '../types';
import { sessionApi, usesApi, workspaceApi } from '../lib/endpoints';
import { ApiError, apiErrorMessage, apiPost } from '../lib/api';
import { rememberBang } from '../lib/bangHistory.mts';
import { isRestartCommand, requestRestart } from '../lib/restartCommand.mts';
import { isNewChatCommand, newChatSuggestion } from '../lib/newChatCommand.mts';
import { isSolveCommand, solveSuggestion } from '../lib/solveCommand.mts';
import { startSolve } from '../components/memory/dreamApi.mts';
import { selectRun } from '../lib/selectRun';
import { effortSuggestion, parseEffortCommand, resolveEffort } from '../lib/effortCommand.mts';
import { translate } from '../lib/i18n';
import { effortInForce, effortWord } from '../lib/effortChip.mts';
import { modelInUse } from '../lib/defaultModel.mts';
import { startNewChat } from '../lib/newChat';
import { postToParent } from '../lib/parentFrame';
import { agentMentionLabel, leadingAgentMention, mentionLanguage } from '../lib/chatMentions.mts';
import { turnlessReply } from '../lib/agentTurns.mts';
import { chatAgentOf } from '../lib/sessionMembers.mts';
import { COMPANION_ID, isAgentPresent } from '../lib/agentsMet.mts';
import { newClientId } from '../lib/sentMessage.mts';
import { stillOn } from '../lib/sessionLoad.mts';
import { clearCancelsRun } from '../lib/dayFold.mts';

/** Only the main page moves between sessions; an app's own page, the pet and
 *  a guest's page stay on theirs (the view is set in entries/main.tsx). */
function onMainPage(): boolean {
  return (window as { __LINGGEN_VIEW__?: string }).__LINGGEN_VIEW__ === 'main';
}

/** An answer that came back after an await writes only while its session is
 *  still the one on screen — never into a chat the person moved to. */
function onSession(sid: string | null | undefined): boolean {
  return stillOn(sid, useSessionStore.getState().activeSessionId);
}

/** A message sent while New chat is still being made is that chat's first:
 *  wait for it, and show its (empty) thread before the bubble goes in. */
async function newChatMade(): Promise<void> {
  const making = useSessionStore.getState().newChat;
  if (!making) return;
  const made = await making;
  if (made && useChatStore.getState()._activeSessionId !== made) useChatStore.getState().setActiveSession(made);
}

/** The plain line for an agent that can't answer in this chat. */
function addUnavailableLine(agentId: string): void {
  const agent = useServerStore.getState().agents.find((a) => a.name.toLowerCase() === agentId.toLowerCase());
  const name = agent ? agentMentionLabel(agent, mentionLanguage()) : agentId;
  const ts = new Date();
  useChatStore.getState().addMessage({
    role: 'agent', from: 'system', to: 'user', text: `${name} can't answer here.`,
    timestamp: ts.toLocaleTimeString(), timestampMs: ts.getTime(), isGenerating: false,
  });
}


export function useChatActions(
  scrollToBottom: () => void,
  runningMainRunIds: Record<string, string>,
  /** When provided, API calls use this instead of selectedProjectRoot from the store. */
  projectRootOverride?: string | null,
) {
  // Use a ref so callbacks don't need to be recreated when the override changes
  const projectRootRef = useRef(projectRootOverride);
  useEffect(() => { projectRootRef.current = projectRootOverride; }, [projectRootOverride]);

  const clearChat = useCallback(async () => {
    const root = effectiveProjectRoot(projectRootRef.current);
    const { activeSessionId: sid, allSessions, appSessions } = useSessionStore.getState();
    const session = [...allSessions, ...appSessions].find((s) => s.id === sid);

    const selectedAgent = chatAgentOf(useServerStore.getState().selectedAgent, useUiStore.getState().sessionMembers);
    const runId = runningMainRunIds[selectedAgent];
    const cancelsRun = clearCancelsRun(session);
    if (runId && cancelsRun) {
      useServerStore.getState().cancelAgentRun(runId);
    }

    const chat = useChatStore.getState();
    const finishDayClear = sid && !cancelsRun ? chat.beginDayClear(sid) : null;
    if (!finishDayClear) chat.clear();
    const interaction = useInteractionStore.getState();
    interaction.setQueuedMessages([]);
    interaction.setActivePlan(null);
    interaction.setPendingPlan(null);
    interaction.setPendingPlanAgentId(null);
    if (sid) interaction.replaceAsks(sid, []);
    try {
      await getTransport().sendClear(root, sid);
      if (finishDayClear) finishDayClear(true);
      else if (onSession(sid)) useChatStore.getState().clear();
    } catch (e) {
      finishDayClear?.(false);
      console.error('Error clearing chat:', e);
    }
  }, [runningMainRunIds]);

  const sendChatMessage = useCallback(async (userMessage: string, targetAgent?: string, images?: string[], opts?: { resend?: boolean; clientId?: string; heard?: boolean; welcomeQuestion?: string }) => {
    if (!userMessage.trim() && !(images && images.length > 0)) return;
    if (isNewChatCommand(userMessage, images)) {
      await startNewChat();
      return;
    }
    if (isSolveCommand(userMessage, images)) {
      const ui = useUiStore.getState();
      try {
        const run = await startSolve();
        ui.addToast({ message: 'Solve started.', variant: 'info' });
        // The run asks its questions there, so it opens where he watches.
        if (run) selectRun(run);
      } catch (e) {
        ui.addToast({ message: e instanceof Error ? e.message : 'Could not start solve.', variant: 'error' });
      }
      return;
    }
    if (isRestartCommand(userMessage, images)) {
      const ui = useUiStore.getState();
      try {
        await requestRestart(apiPost);
        ui.addToast({ message: 'Restart requested. The connection will drop while the engine restarts; reconnecting automatically.', variant: 'info' });
      } catch (e) {
        ui.addToast({ message: `Restart request failed — ${apiErrorMessage(e)}`, variant: 'error' });
      }
      return;
    }
    await newChatMade();
    const root = effectiveProjectRoot(projectRootRef.current);
    const { activeSessionId: sid } = useSessionStore.getState();
    const picked = useServerStore.getState().selectedAgent;
    // A message that opens with `@name` goes to that agent — also when it came
    // from a page through the embed bridge, not the input (`@银月 …`).
    // Only an agent a person may address: never an internal one.
    const addressable = useServerStore.getState().agents.filter((a) => !a.internal);
    // Only an agent the person named or picked is sent; with none, the
    // session's default responder answers (the server decides — this shows
    // who that is).
    const addressed = targetAgent
      || leadingAgentMention(userMessage, addressable)?.agent
      || picked
      || '';
    const agentToUse = addressed || chatAgentOf('', useUiStore.getState().sessionMembers);
    const now = new Date();
    const trimmed = userMessage.trim();
    // The bubble's id, sent with the message: the saved row and its event
    // carry it back, so the bubble is matched to them by id — not by words,
    // which differ once the server drops a leading `@name`.
    const clientId = opts?.clientId || newClientId();
    const ui = useUiStore.getState();
    const chat = useChatStore.getState();

    const effortArg = parseEffortCommand(userMessage, images);
    if (effortArg !== null) {
      if (!sid) { ui.setOverlay('No active conversation.'); return; }
      try {
        const session = [...useSessionStore.getState().allSessions, ...useSessionStore.getState().appSessions].find((item) => item.id === sid);
        const pickedModel = ui.sessionModel;
        const engineDefault = pickedModel ? null : (await sessionApi.defaultModel(sid)).model;
        if (!onSession(sid)) return;
        const model = useServerStore.getState().models.find((item) => item.id === modelInUse(pickedModel, engineDefault));
        const offered = model?.effort ?? [];
        if (!offered.length) { ui.setOverlay(translate('This model offers no thinking levels.') ?? 'This model offers no thinking levels.'); return; }
        const tr = (english: string) => translate(english) ?? english;
        const word = (value: string) => tr(effortWord(value));
        const words = offered.map(word).join(' · ');
        const current = effortInForce(model, session?.effort) ?? offered[0];
        if (!effortArg) { ui.setOverlay(`${tr('Thinking')}: ${word(current)}. ${tr('Available')}: ${words}.`); return; }
        const value = resolveEffort(effortArg, offered, (english) => translate(english) ?? english);
        if (!value) { ui.setOverlay(`${tr('This model does not offer that level.')} ${tr('Available')}: ${words}.`); return; }
        await sessionApi.setEffort(sid, value, agentToUse);
        const update = (item: typeof session) => item?.id === sid ? { ...item, effort: value } : item!;
        useSessionStore.setState((s) => ({ allSessions: s.allSessions.map(update), sessions: s.sessions.map(update), appSessions: s.appSessions.map(update) }));
        if (onSession(sid)) ui.setOverlay(`${tr('Thinking')}: ${word(value)}.`);
      } catch (error) { if (onSession(sid)) ui.setOverlay(`Could not change thinking: ${apiErrorMessage(error)}`); }
      return;
    }

    // A resend's bubble is already on screen from the first try.
    if (!opts?.resend && (trimmed !== '/help' && trimmed !== '/status' && trimmed !== '/clear' && trimmed !== '/compact' && !trimmed.startsWith('/compact ') && !trimmed.startsWith('/model') && !trimmed.startsWith('!'))) {
      chat.addMessage({
        role: 'user', from: 'user', to: agentToUse, text: userMessage, clientId,
        timestamp: now.toLocaleTimeString(), timestampMs: now.getTime(), isGenerating: false,
        ...(images && images.length > 0 ? { images, imageCount: images.length } : {}),
        ...(opts?.heard ? { heard: true } : {}),
      });
      scrollToBottom();
    }

    // ! prefix — direct bash execution (CC-style)
    if (trimmed.startsWith('!') && trimmed.length > 1) {
      rememberBang(trimmed);
      const cmd = trimmed.slice(1);
      const ts = new Date();
      chat.addMessage({
        role: 'user', from: 'user', to: 'system', text: `\`$ ${cmd}\``,
        timestamp: ts.toLocaleTimeString(), timestampMs: ts.getTime(), isGenerating: false,
      });
      scrollToBottom();
      try {
        const data = await workspaceApi.bash(root, cmd, sid, pageSkillName());
        if (!onSession(sid)) return;
        const resultTs = new Date();
        const output = [data.stdout, data.stderr].filter(Boolean).join('\n').trim();
        const exitInfo = data.exit_code !== 0 ? `\n\n(exit code ${data.exit_code})` : '';
        chat.addMessage({
          role: 'agent', from: 'system', to: 'user',
          text: output ? `\`\`\`\n${output}\n\`\`\`${exitInfo}` : `(no output)${exitInfo}`,
          timestamp: resultTs.toLocaleTimeString(), timestampMs: resultTs.getTime(), isGenerating: false,
        });
        scrollToBottom();
      } catch (e) {
        console.error('Bash error:', e);
        if (!onSession(sid)) return;
        const errTs = new Date();
        chat.addMessage({
          role: 'agent', from: 'system', to: 'user',
          text: `Error: ${e instanceof Error ? e.message : String(e)}`, isError: true,
          timestamp: errTs.toLocaleTimeString(), timestampMs: errTs.getTime(), isGenerating: false,
        });
        scrollToBottom();
      }
      return;
    }

    // /model
    if (trimmed === '/model' || trimmed.startsWith('/model ')) {
      const modelArg = trimmed.slice('/model'.length).trim();
      if (!modelArg) { ui.setModelPickerOpen(true); ui.setOverlay(null); }
      else {
        const currentModels = useServerStore.getState().models;
        const valid = currentModels.length === 0 || currentModels.some((m) => m.id === modelArg);
        if (!valid) { ui.setOverlay(`Unknown model: \`${modelArg}\`. Use \`/model\` to see available models.`); }
        else {
          try {
            const { chain } = await usesApi.put({ use: 'chat', choice: modelArg });
            useServerStore.setState({ defaultModels: chain });
            ui.setOverlay(`Switched default model to: \`${modelArg}\``);
          } catch (e) { ui.setOverlay(`Error switching model: ${apiErrorMessage(e)}`); }
        }
      }
      return;
    }

    if (trimmed === '/help') {
      ui.setOverlay([
        '**Commands:**', '- `/help` — Show available commands', '- `/clear` — Clear chat context',
        `- \`${newChatSuggestion.label}\` — ${newChatSuggestion.description}`,
        `- \`${solveSuggestion.label}\` — ${solveSuggestion.description}`,
        `- \`${effortSuggestion.label}\` — ${effortSuggestion.description}`,
        '- `/restart` — Restart the engine and reconnect',
        '- `/compact [focus]` — Compact context (summarize old messages)',
        '- `/status` — Show project status', '- `/model` — List models; `/model <id>` — Switch default model',
        ...(isAgentPresent(useServerStore.getState().agentsMet, COMPANION_ID)
          ? ["- `/mute` / `/unmute` — Yinyue's voice on this Mac off / back on (she still writes)"] : []),
        '- `/plan <task>` — Ask agent to create a plan (read-only)', '- `/image <path>` — Attach an image file',
        '- `!command` — Run a shell command directly',
        '- `@path` — Mention a file', '- `@agent message` — Say it to one agent (`@@agent` stays with it)', '', '**Skills:** Type `/` to see available skills.',
      ].join('\n'));
      return;
    }

    if (trimmed === '/status') {
      try {
        const data = await sessionApi.status(root);
        const modelLines = (data.models || []).map((m) => `- \`${m.id}${m.id === data.default_model ? ' ✓' : ''}\`  (${modelSource(m)}: ${m.model})`);
        const usageLines = (data.model_usage || []).map((entry) => `- \`${entry[0]}\` — ${entry[1]} runs`);
        const fmt = (n: number) => n >= 1_000_000 ? `${(n / 1_000_000).toFixed(1)}M` : n >= 1_000 ? `${(n / 1_000).toFixed(1)}K` : `${n}`;
        const promptTok = data.session_prompt_tokens || 0;
        const completionTok = data.session_completion_tokens || 0;
        const lines = [
          `**Version:** v${data.version || '?'}`, `**Session:** \`${sid || '(none)'}\``,
          `**Workspace:** \`${root}\``, `**Agent:** ${agentToUse}`,
          `**Model:** \`${data.default_model || '(none)'}\``,
        ];
        if (promptTok > 0 || completionTok > 0) lines.push(`**Tokens:** ↑ ${fmt(promptTok)}  ↓ ${fmt(completionTok)}  (total: ${fmt(promptTok + completionTok)})`);
        lines.push('', '**Models:**', ...modelLines, '', '| Metric | Value |', '|--------|-------|',
          `| Sessions | ${data.sessions} |`, `| Total runs | ${data.total_runs} |`,
          `| Completed | ${data.completed_runs} |`, `| Failed | ${data.failed_runs} |`,
          `| Cancelled | ${data.cancelled_runs} |`, `| Active days | ${data.active_days} |`);
        if (usageLines.length > 0) lines.push('', '**Model usage:**', ...usageLines);
        ui.setOverlay(lines.join('\n'));
      } catch (e) {
        ui.setOverlay(e instanceof ApiError ? `Status request failed: ${e.status}` : `Error fetching status: ${e}`);
      }
      return;
    }

    if (trimmed === '/clear') { await clearChat(); return; }

    if (trimmed === '/compact' || trimmed.startsWith('/compact ')) {
      const focus = trimmed.slice('/compact'.length).trim() || undefined;
      const { setAgentStatusText } = useServerStore.getState();
      if (sid) {
        setAgentStatusText((s) => ({ ...s, [sid]: 'Compacting conversation' }));
      }
      try {
        const data = await getTransport().sendCompact(root, sid, agentToUse, focus);
        const clearStatus = () => {
          if (!sid) return;
          setAgentStatusText((s) => { const n = { ...s }; delete n[sid]; return n; });
        };
        clearStatus();
        if (!onSession(sid)) return;
        if (data.compacted) {
          useChatStore.getState().clear(false);
          await useChatStore.getState().fetchSessionState();
          if (!onSession(sid)) return;
          const refs = (data.referenced_files || []) as string[];
          const refsText = refs.length > 0
            ? '\n\n' + refs.map((f: string) => `Referenced file ${f}`).join('\n')
            : '';
          const ts = new Date();
          useChatStore.getState().addMessage({
            role: 'agent', from: 'system', to: 'user',
            text: `Conversation compacted.${refsText}`,
            timestamp: ts.toLocaleTimeString(), timestampMs: ts.getTime(), isGenerating: false,
          });
        } else {
          const ts = new Date();
          useChatStore.getState().addMessage({
            role: 'agent', from: agentToUse, to: 'user', text: 'Nothing to compact.',
            timestamp: ts.toLocaleTimeString(), timestampMs: ts.getTime(), isGenerating: false,
          });
        }
        scrollToBottom();
      } catch (e) {
        if (sid) {
          setAgentStatusText((s) => { const n = { ...s }; delete n[sid]; return n; });
        }
        console.error('Compact error:', e);
      }
      return;
    }

    if (trimmed.startsWith('/user_story ')) {
      await sessionApi.task(root, agentToUse, trimmed.substring(12).trim());
      return;
    }

    try {
      // Optimistic spinner trigger — set the pendingSends flag immediately
      // so ChatPanel renders the busy state before the server's first
      // page_state push lands. Cleared by handleTurnComplete. A new chat has
      // no session id yet — it's flagged once the server returns one.
      if (sid) useServerStore.getState().setPendingSend(sid, true, agentToUse);
      // The hint answered the turn before this one.
      if (sid) useSuggestionStore.getState().clearHint(sid);
      const { isMissionSession, activeMissionId } = useSessionStore.getState();
      const skillName = pageSkillName();
      const sessionModel = useUiStore.getState().sessionModel;
      const data = await getTransport().sendChat({
        project_root: root,
        agent_id: addressed,
        // A mode only once this page picked one; else the engine starts the turn in its default mode.
        ...(sid && useApproval.getState().choices.has(sid)
          && picksMode(useSessionStore.getState().allSessions.find(s => s.id === sid), !!skillName || isMissionSession)
          ? { approval_mode: useApproval.getState().choices.get(sid) } : {}),
        message: userMessage,
        session_id: sid,
        ...(isMissionSession && activeMissionId ? { mission_id: activeMissionId } : {}),
        ...(skillName ? { skill_name: skillName } : {}),
        ...(sessionModel ? { model_id: sessionModel } : {}),
        ...(images && images.length > 0 ? { images } : {}),
        ...(opts?.heard ? { heard: true } : {}),
        ...(opts?.welcomeQuestion ? { welcome_question: opts.welcomeQuestion } : {}),
        followups: true,
        client_id: clientId,
      });
      const landing = messageLanding(sid, data?.session_id, !onMainPage(), data?.status);
      let asked = sid || data?.session_id || null;
      if (landing === 'follow' && sid && data?.session_id) {
        useServerStore.getState().setPendingSend(sid, false);
        useServerStore.getState().setAgentStatusText((prev) => { const next = { ...prev }; delete next[sid]; return next; });
        if (onSession(sid)) {
          useChatStore.getState().removeLastUserMessage(userMessage, agentToUse);
          const dest = data.session_id;
          const store = useSessionStore.getState();
          const found = [...store.allSessions, ...store.sessions].find((s) => s.id === dest);
          // The row may not have been pushed yet: then it opens as a restored
          // session does (eventHandlers/pageState.ts), by its id alone.
          if (found) openSession(found);
          else store.setActiveSessionId(dest);
          asked = dest;
        } else return;
        useSessionStore.getState().fetchSessions();
      } else if (landing === 'adopt' && data?.session_id && onSession(sid)) {
        if (data.status !== 'queued' && !turnlessReply(data.status)) useServerStore.getState().setPendingSend(data.session_id, true, data.agent_id || agentToUse);
        useSessionStore.getState().setActiveSessionId(data.session_id);
        useSessionStore.getState().fetchSessions();
        postToParent({ type: 'linggen-skill-event', event: 'session_created', payload: { sessionId: data.session_id } });
      }
      if (data?.status === 'queued') {
        if (landing !== 'follow' && onSession(asked)) useChatStore.getState().removeLastUserMessage(userMessage, agentToUse);
        return;
      }
      // No turn ran and nothing was kept, so the typed bubble goes. The agent
      // isn't in this app's world yet (`absent`, the skill's `place`) — the
      // page says its own line — or can't answer here (`unavailable`) — a
      // plain status line says so.
      if (data && turnlessReply(data.status)) {
        const at = data.session_id || sid;
        if (sid) useServerStore.getState().setPendingSend(sid, false);
        if (at && at !== sid) useServerStore.getState().setPendingSend(at, false);
        const to = data.agent_id || agentToUse;
        if (onSession(asked)) useChatStore.getState().removeLastUserMessage(userMessage, to);
        if (data.status === 'absent') {
          postToParent({ type: 'linggen-skill-event', event: 'agent_absent', payload: { agent: to, text: userMessage } });
        } else if (onSession(asked)) {
          addUnavailableLine(to);
        }
        return;
      }
      const runningSid = landing === 'follow' ? data?.session_id : sid;
      if (runningSid) {
        useServerStore.getState().setAgentStatusText((prev) => ({ ...prev, [runningSid]: 'Model Loading' }));
      }
      // The server says who took the turn: an `@name` it resolved may not be
      // the agent this surface sent to.
      const ranAs = typeof data?.agent_id === 'string' && data.agent_id ? data.agent_id : agentToUse;
      if (runningSid && (landing === 'follow' || ranAs !== agentToUse)) useServerStore.getState().setPendingSend(runningSid, true, ranAs);
      if (onSession(asked)) useChatStore.getState().upsertGenerating(ranAs, 'Model loading...', 'Model loading...');
    } catch (e) {
      console.error('Error in chat:', e);
      // The send never reached the server (transport rejected: channel
      // not open, request timeout, or reconnect flushed it). No run was
      // started, so the TurnComplete that normally clears the optimistic
      // pendingSend flag will never arrive — clear it here or the
      // spinner ticks forever. markSendFailed also stamps sendFailedAt
      // so the spinner skips its "Worked for Xs" summary.
      if (sid) useServerStore.getState().markSendFailed(sid);
      // Tell an embedding skill page the send was lost so it can retry
      // its own protocol messages (e.g. a boot prompt that raced a
      // daemon restart). Mirrors the session_created bridge event.
      postToParent({ type: 'linggen-skill-event', event: 'send_failed', payload: { text: userMessage } });
      // Hidden boot prompts fail silently; user-typed messages get told —
      // in the chat they were sent from.
      if (!trimmed.startsWith('[HIDDEN]') && onSession(sid)) {
        const ts = new Date();
        // Say which failure this was. "Connection interrupted" used to be
        // printed for every cause, including an attachment the transport
        // could not carry — which sent people looking at their network
        // instead of at the image.
        const reason = String((e as Error)?.message ?? '');
        const text = reason.includes('CompressionStream')
          ? 'Message failed to send — this browser cannot send attachments that large.'
          : reason.startsWith('Control channel') || reason === 'Transport disconnected'
            ? 'Message failed to send — the connection to the server was interrupted.'
            // The server refused it (permission, budget, unknown session). Say
            // what it said rather than blaming the network.
            : `Message failed to send — ${reason}`;
        useChatStore.getState().addMessage({
          role: 'agent', from: 'system', to: 'user',
          text, isError: true,
          timestamp: ts.toLocaleTimeString(), timestampMs: ts.getTime(), isGenerating: false,
          resend: { text: userMessage, agentId: agentToUse, clientId, ...(images && images.length > 0 ? { images } : {}), ...(opts?.heard ? { heard: true } : {}) },
        });
      }
    }
  }, [scrollToBottom, clearChat]);

  /** The failed line's resend button: drop the line, send the same message again. */
  const resendMessage = useCallback((failed: ChatMessage) => {
    if (!failed.resend) return;
    useChatStore.getState().removeMessage(failed);
    const { text, agentId, images, persisted, clientId, heard } = failed.resend;
    // A send that never landed already has its bubble (and keeps its id); a
    // persisted one gets a new one. A spoken line is resent as spoken.
    sendChatMessage(text, agentId, images, { heard, ...(persisted ? {} : { resend: true, clientId }) });
  }, [sendChatMessage]);

  const respondToAskUser = useCallback(async (questionId: string, answers: AskUserAnswer[]) => {
    const sid = useSessionStore.getState().activeSessionId;
    if (!sid || !useInteractionStore.getState().askQueues[sid]?.some((ask) => ask.questionId === questionId)) return;
    await answerAsk(sid, questionId, answers);
  }, []);

  /**
   * Send one plan decision. A failure is shown, never swallowed: a button that
   * does nothing on click is the same bug as a button that isn't there.
   * Resolves true only while the session it was sent for is still open, so
   * the caller's change lands on that session's plan, never another's.
   */
  const sendPlanDecision = useCallback(async (
    type: 'approve' | 'reject' | 'edit',
    extra?: { edited_plan?: string },
  ): Promise<boolean> => {
    const { pendingPlanAgentId: planAgent } = useInteractionStore.getState();
    const root = effectiveProjectRoot(projectRootRef.current);
    const { activeSessionId: sid } = useSessionStore.getState();
    if (!planAgent) {
      useUiStore.getState().addToast({ message: 'No plan is waiting for a decision.', variant: 'error' });
      return false;
    }
    try {
      await getTransport().sendPlanAction({
        type,
        project_root: root,
        agent_id: planAgent,
        session_id: sid,
        ...extra,
      });
      return onSession(sid);
    } catch (e) {
      const reason = String((e as Error)?.message ?? e);
      useUiStore.getState().addToast({ message: `Plan ${type} failed — ${reason}`, variant: 'error' });
      console.error(`Error on plan ${type}:`, e);
      return false;
    }
  }, []);

  const approvePlan = useCallback(async () => {
    if (!await sendPlanDecision('approve')) return;
    // Optimistically mark plan as approved so content stays visible but buttons hide
    useInteractionStore.getState().setPendingPlan((p) => p ? { ...p, status: 'approved' } : null);
  }, [sendPlanDecision]);

  const rejectPlan = useCallback(async () => {
    if (!await sendPlanDecision('reject')) return;
    useInteractionStore.getState().setPendingPlan((p) => p ? { ...p, status: 'rejected' } : null);
  }, [sendPlanDecision]);

  const editPlan = useCallback(async (text: string) => {
    if (!await sendPlanDecision('edit', { edited_plan: text })) return;
    useInteractionStore.getState().setPendingPlan((prev) => prev ? { ...prev, plan_text: text } : prev);
  }, [sendPlanDecision]);

  const copyChat = useCallback(async () => {
    try {
      const root = effectiveProjectRoot(projectRootRef.current);
      const { activeSessionId: sid } = useSessionStore.getState();
      const members = useUiStore.getState().sessionMembers;
      const agent = members.length > 0
        ? members.map((m) => m.id).join(', ')
        : chatAgentOf(useServerStore.getState().selectedAgent, members);
      const msgs = useChatStore.getState().displayMessages;
      const headerLines = [
        'Linggen Agent Chat Export', `Project: ${root || '(none)'}`,
        `Session: ${sid || 'default'}`, `Agents: ${agent}`,
        `ExportedAt: ${new Date().toISOString()}`, '',
      ];
      const body = msgs.map((m) => {
        const from = m.from || m.role;
        const to = m.to ? ` → ${m.to}` : '';
        const lines: string[] = [`[${m.timestamp}] ${from}${to}`];
        if (m.subagentTree && m.subagentTree.length > 0) {
          for (const sa of m.subagentTree) {
            const stats = [];
            if (sa.toolCount > 0) stats.push(`${sa.toolCount} tool uses`);
            if (sa.contextTokens > 0) stats.push(`${(sa.contextTokens / 1000).toFixed(1)}k tokens`);
            lines.push(`  [subagent:${sa.subagentId}] ${sa.task}${stats.length ? ` (${stats.join(', ')})` : ''} — ${sa.status}`);
          }
        }
        // Prefer structured content blocks for tool calls — they carry the
        // arg JSON so the export shows `memory_search("user has a cat")`
        // instead of the bare `Used tool: …`. Fall back to
        // activityEntries when content blocks aren't present (older
        // messages, plan output, etc.).
        const blocks = Array.isArray(m.content) ? m.content : [];
        const toolBlocks = blocks.filter((b) => b.type === 'tool_use');
        if (toolBlocks.length > 0) {
          for (const b of toolBlocks) {
            const summary = b.args ? contentBlockSummary(b as ContentBlock) : '';
            lines.push(summary ? `  > ${b.tool}(${summary})` : `  > ${b.tool || 'Tool'}`);
          }
        } else {
          const entries = Array.isArray(m.activityEntries) ? m.activityEntries : [];
          if (entries.length > 0) { for (const entry of entries) lines.push(`  > ${entry}`); }
          else if (m.activitySummary) { lines.push(`  > ${m.activitySummary}`); }
        }
        if (m.text) lines.push(m.text);
        return lines.join('\n') + '\n';
      }).join('\n');
      await navigator.clipboard.writeText(headerLines.join('\n') + body);
      useUiStore.getState().setCopyChatStatus('copied');
      window.setTimeout(() => useUiStore.getState().setCopyChatStatus('idle'), 1200);
    } catch (e) {
      console.error('Failed to copy chat', e);
      useUiStore.getState().setCopyChatStatus('error');
      window.setTimeout(() => useUiStore.getState().setCopyChatStatus('idle'), 1600);
    }
  }, []);

  return {
    sendChatMessage,
    resendMessage,
    clearChat,
    respondToAskUser,
    approvePlan,
    rejectPlan,
    editPlan,
    copyChat,
  };
}
