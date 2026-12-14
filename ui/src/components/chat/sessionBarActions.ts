/**
 * What the chat bar's controls do: each one the single caller of its store
 * change and API call (the bar, `/effort` and `/new` do not repeat them). A
 * session lives in `allSessions`, `sessions` and — an app's own — `appSessions`;
 * `patchSession` is the one place that changes it in all of them.
 */
import { chatAgentOf, withMemberModel } from '../../lib/sessionMembers.mts';
import { useServerStore } from '../../stores/serverStore';
import { useUiStore } from '../../stores/uiStore';
import { useSessionStore } from '../../stores/sessionStore';
import { suppressPermissionSync } from '../../lib/eventDispatcher';
import { apiErrorMessage } from '../../lib/api';
import { sessionApi } from '../../lib/endpoints';
import type { SessionInfo } from '../../types';

/** Change one session's fields wherever the page keeps it. */
function patchSession(sessionId: string, fields: Partial<SessionInfo>) {
  const patch = (item: SessionInfo) => (item.id === sessionId ? { ...item, ...fields } : item);
  useSessionStore.setState((s) => ({ allSessions: s.allSessions.map(patch), sessions: s.sessions.map(patch), appSessions: s.appSessions.map(patch) }));
}

const findSession = (sessionId: string): SessionInfo | undefined => {
  const s = useSessionStore.getState();
  return [...s.allSessions, ...s.appSessions].find((item) => item.id === sessionId);
};

const toastFailure = (error: unknown) => useUiStore.getState().addToast({ variant: 'error', message: apiErrorMessage(error) });

/** The model of the member this chat speaks with (null = follow the default); each member keeps its own. */
export function pickSessionModel(value: string | null) {
  const ui = useUiStore.getState();
  ui.setSessionModel(value);
  const sessionId = useSessionStore.getState().activeSessionId;
  if (!sessionId) return;
  const agent = chatAgentOf(useServerStore.getState().selectedAgent, ui.sessionMembers);
  const members = withMemberModel(ui.sessionMembers, agent, value);
  ui.setSessionMembers(members);
  patchSession(sessionId, { agents: members, effort: null });
  sessionApi.setModel(useSessionStore.getState().selectedProjectRoot || '', sessionId, value ?? '', agent).catch(() => {});
}

/** Make this model the default (Settings → Models → Default model shows the same one). */
export function makeDefaultModel(modelId: string) {
  useServerStore.getState().setDefaultModel(modelId).catch(toastFailure);
}

/** This conversation's thinking level only (the model's own default is Settings' to change). */
export function pickSessionEffort(sessionId: string, value: string) {
  const previous = findSession(sessionId)?.effort ?? null;
  patchSession(sessionId, { effort: value || null });
  const ui = useUiStore.getState();
  const agent = chatAgentOf(useServerStore.getState().selectedAgent, ui.sessionMembers);
  sessionApi.setEffort(sessionId, value, agent).catch((error) => {
    patchSession(sessionId, { effort: previous });
    toastFailure(error);
  });
}

/** May a failed model call be answered by another model in this session? */
export function setSessionFallback(sessionId: string, allowed: boolean) {
  patchSession(sessionId, { model_fallback: allowed });
  sessionApi.setModelFallback(sessionId, allowed).catch((error) => {
    patchSession(sessionId, { model_fallback: !allowed });
    toastFailure(error);
  });
}

/** Coding (guidance, and programs run in its folder without asking) on or off; only a kind of session that takes a work tag has it. */
export function setSessionCoding(sessionId: string, on: boolean) {
  const previous = findSession(sessionId)?.work ?? null;
  const work: SessionInfo['work'] = on ? 'code' : null;
  patchSession(sessionId, { work });
  sessionApi.setWork(sessionId, work ?? 'none').catch((error) => {
    patchSession(sessionId, { work: previous });
    toastFailure(error);
  });
}

/** The permission mode for this session's folder. */
export function pickSessionMode(value: string) {
  useUiStore.getState().setSessionMode(value);
  suppressPermissionSync();
  const sessionId = useSessionStore.getState().activeSessionId;
  if (!sessionId) return;
  const meta = useSessionStore.getState().allSessions.find((s) => s.id === sessionId);
  const cwd = meta?.cwd || meta?.project || '~/';
  sessionApi.setPermission(sessionId, cwd, value).catch(() => {});
}
