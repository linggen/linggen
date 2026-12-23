// Which session a page opens by itself on load: the chat the person was in
// last, never a run they only looked at (a memory solve, a delegated task).
// The engine marks a run's session `run: true` until the person types there
// (engine `session_spec::hands`); from then on it is their chat.

export interface ReopenableSession {
  id: string;
  run?: boolean;
}

/** Whether opening `session` makes it the chat this page comes back to. */
export function isRemembered(session: ReopenableSession | null | undefined): boolean {
  return !session?.run;
}

/** The session to open on load: the one kept from last time, else the newest
 *  that is a chat; with nothing but runs, the newest of those. */
export function chatToReopen<S extends ReopenableSession>(sessions: readonly S[], saved: string | null): S | undefined {
  const chats = sessions.filter(isRemembered);
  return chats.find((s) => s.id === saved) ?? chats[0] ?? sessions[0];
}
