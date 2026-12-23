import { useSessionStore } from '../stores/sessionStore';
import { showChatHome } from './appHost';

/** Show a mission run in the chat, as the main session list selects one.
 *  The one way a page opens a run (the memory screen's links, `/memory:solve`). */
export function selectRun(sessionId: string): void {
  const store = useSessionStore.getState();
  const session = store.allSessions.find((item) => item.id === sessionId);
  // Looked at, not moved into: the page comes back to the chat before it.
  store.setActiveSessionId(sessionId, { remember: false });
  store.setIsMissionSession(true);
  store.setIsSkillSession(false);
  store.setActiveSkillName(null);
  store.setActiveMissionId(session?.mission_id ?? null);
  if (session) store.setSelectedProjectRoot(session.project || session.cwd || session.repo_path || '~');
  showChatHome();
}
