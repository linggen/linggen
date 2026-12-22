/**
 * Presenter-only chat widget. The enclosing App (MainApp / EmbedApp /
 * ConsumerApp) owns the WebRTC transport lifecycle; this component only
 * reads from stores and renders.
 */
import React, { useCallback, useMemo } from 'react';
import { chatAgentOf } from '../../lib/sessionMembers.mts';
import { ChatPanel } from './ChatPanel';
import { ToolFoldContext, useToolFoldState } from './toolFoldState';
import type { FoldScope } from '../../lib/toolFold.mts';
import { useChatActions } from '../../hooks/useChatActions';
import { useRunInfo } from '../../hooks/useRunInfo';
import { useAutoScroll } from '../../hooks/useAutoScroll';
import { useSessionStore } from '../../stores/sessionStore';
import { useServerStore, isSessionBusy } from '../../stores/serverStore';
import { useChatStore } from '../../stores/chatStore';
import { useUiStore } from '../../stores/uiStore';
import { useInteractionStore } from '../../stores/interactionStore';
import { buildSubagentInfos } from '../../lib/messageUtils';
import { usesApi } from '../../lib/endpoints';

export interface ChatWidgetProps {
  /** Session to connect to. Null/undefined = no session (events from all sessions are accepted). */
  sessionId?: string | null;
  projectRoot?: string;
  mode?: 'full' | 'compact' | 'mobile';
  voiceVisible?: boolean;
  /** Sit flush in the shell rather than as a card (ChatPanel `flush`). */
  flush?: boolean;
  /** How far one line of folded tool calls reaches (lib/toolFold.mts). */
  foldScope?: FoldScope;
  /** The shell's right-sidebar toggle, placed in the chat's top row. */
}

export const ChatWidget: React.FC<ChatWidgetProps> = ({
  sessionId,
  projectRoot,
  mode,
  voiceVisible,
  flush,
  foldScope = 'stretch',
}) => {
  const toolFolds = useToolFoldState(foldScope, sessionId || null);
  // --- Stores ---
  const displayMessages = useChatStore((s) => s.displayMessages);
  const agents = useServerStore((s) => s.agents);
  const models = useServerStore((s) => s.models);
  const skills = useServerStore((s) => s.skills);
  const picked = useServerStore((s) => s.selectedAgent);
  const sessionMembers = useUiStore((s) => s.sessionMembers);
  // The member this chat speaks with: the person's pick, else the session's
  // default responder.
  const selectedAgent = chatAgentOf(picked, sessionMembers);
  const memberIds = useMemo(() => sessionMembers.map((m) => m.id), [sessionMembers]);
  const agentContext = useServerStore((s) => s.agentContext);
  const defaultModels = useServerStore((s) => s.defaultModels);
  const cancellingRunIds = useServerStore((s) => s.cancellingRunIds);
  const tokensPerSec = useServerStore((s) => s.tokensPerSec);
  const isRunning = useServerStore((s) => isSessionBusy(s, sessionId || null));
  const agentTreesByProject = useServerStore((s) => s.agentTreesByProject);
  const selectedProjectRoot = useSessionStore((s) => s.selectedProjectRoot);

  const queuedMessages = useInteractionStore((s) => s.queuedMessages);
  const pendingPlan = useInteractionStore((s) => s.pendingPlan);
  const pendingPlanAgentId = useInteractionStore((s) => s.pendingPlanAgentId);
  const pendingAskUser = useInteractionStore((s) => sessionId ? s.askQueues[sessionId]?.[0] ?? null : null);
  const activePlan = useInteractionStore((s) => s.activePlan);
  const verboseMode = useUiStore((s) => s.verboseMode);
  const overlay = useUiStore((s) => s.overlay);
  const modelPickerOpen = useUiStore((s) => s.modelPickerOpen);

  // --- Auto-scroll ---
  const { chatEndRef, scrollToBottom, showScrollButton } = useAutoScroll(sessionId);

  // --- Run info ---
  const { runningMainRunIds, runningRunIdBySession } = useRunInfo();

  // --- Derived ---
  const effectiveRoot = projectRoot || selectedProjectRoot;

  // --- Chat actions ---
  const {
    sendChatMessage,
    respondToAskUser,
    approvePlan,
    rejectPlan,
    editPlan,
    resendMessage,
  } = useChatActions(scrollToBottom, runningMainRunIds, effectiveRoot);

  const effectiveSessionId = sessionId || null;

  const mainAgentIds = useMemo(() => agents.map((a) => a.name.toLowerCase()), [agents]);
  const agentTree = useMemo(
    () => agentTreesByProject[effectiveRoot] || {},
    [agentTreesByProject, effectiveRoot],
  );
  const subagents = useMemo(
    () => buildSubagentInfos(agentTree, mainAgentIds),
    [agentTree, mainAgentIds],
  );

  // --- Model switcher ---
  const switchModel = useCallback(async (modelId: string) => {
    try {
      const { chain } = await usesApi.put({ use: 'chat', choice: modelId });
      useServerStore.setState({ defaultModels: chain });
      useUiStore.getState().setModelPickerOpen(false);
      useUiStore.getState().setOverlay(`Switched to: \`${modelId}\``);
    } catch (e) {
      useUiStore.getState().setOverlay(`Error switching model: ${e}`);
      useUiStore.getState().setModelPickerOpen(false);
    }
  }, []);

  return (
    <ToolFoldContext.Provider value={toolFolds}>
      <ChatPanel
        chatMessages={displayMessages}
        queuedMessages={queuedMessages}
        chatEndRef={chatEndRef}
        projectRoot={effectiveRoot}
        sessionId={effectiveSessionId}
        selectedAgent={selectedAgent}
        memberIds={memberIds}
        setSelectedAgent={useServerStore.getState().setSelectedAgent}
        skills={skills}
        agents={agents}
        mainAgents={agents}
        subagents={subagents}
        runningMainRunIds={runningMainRunIds}
        runningRunIdBySession={runningRunIdBySession}
        cancellingRunIds={cancellingRunIds}
        onCancelRun={(id) => useServerStore.getState().cancelAgentRun(id)}
        onCancelAgentRun={(id) => useServerStore.getState().cancelAgentRun(id)}
        isRunning={isRunning}
        onSendMessage={sendChatMessage}
        activePlan={activePlan}
        pendingPlan={pendingPlan}
        pendingPlanAgentId={pendingPlanAgentId}
        agentContext={agentContext}
        onApprovePlan={approvePlan}
        onRejectPlan={rejectPlan}
        onEditPlan={editPlan}
        onResend={resendMessage}
        pendingAskUser={pendingAskUser}
        onRespondToAskUser={(questionId, answers) => {
          if (sessionId === useSessionStore.getState().activeSessionId) void respondToAskUser(questionId, answers);
        }}
        verboseMode={verboseMode}
        overlay={overlay}
        onDismissOverlay={() => { useUiStore.getState().setOverlay(null); useUiStore.getState().setModelPickerOpen(false); }}
        modelPickerOpen={modelPickerOpen}
        models={models}
        defaultModels={defaultModels}
        tokensPerSec={tokensPerSec}
        onSwitchModel={switchModel}
        mobile={mode === 'mobile'}
        voiceVisible={voiceVisible}
        flush={flush}
        scrollToBottom={scrollToBottom}
        showScrollButton={showScrollButton}
      />
    </ToolFoldContext.Provider>
  );
};
