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

/** The permission mode for this session: on its folder, or on every folder while the all-folders grant (`*`) is on. */
export function pickSessionMode(value: string) {
  const ui = useUiStore.getState();
  ui.setSessionMode(value);
  suppressPermissionSync();
  const sessionId = useSessionStore.getState().activeSessionId;
  if (!sessionId) return;
  if (ui.sessionAllMode) {
    ui.setSessionAllMode(value);
    sessionApi.setPermission(sessionId, '*', value).catch(() => {});
    return;
  }
  sessionApi.setPermission(sessionId, sessionFolder(sessionId), value).catch(() => {});
}

/** Scope: the mode on every folder (`*`), or back to this folder only. The engine's `*` grant replaces every other
 *  grant (engine permission/store.rs set_path_mode), so "off" sets `*` to chat and then the folder to the mode again. */
export async function setSessionAllFolders(on: boolean) {
  const ui = useUiStore.getState();
  const sessionId = useSessionStore.getState().activeSessionId;
  if (!sessionId) return;
  const mode = ui.sessionMode ?? 'read';
  suppressPermissionSync();
  ui.setSessionAllMode(on ? mode : null);
  try {
    if (on) {
      await sessionApi.setPermission(sessionId, '*', mode);
      return;
    }
    await sessionApi.setPermission(sessionId, '*', 'chat');
    await sessionApi.setPermission(sessionId, sessionFolder(sessionId), mode);
  } catch (error) {
    ui.setSessionAllMode(on ? null : mode);
    toastFailure(error);
  }
}

function sessionFolder(sessionId: string): string {
  const meta = useSessionStore.getState().allSessions.find((s) => s.id === sessionId);
  return meta?.cwd || meta?.project || '~/';
}
