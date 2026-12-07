// Ring for Ling's welcome greeting: when the page sees a welcome she can
// answer, and when a sign-in from a chat card has just finished. The engine
// decides whether it is due and starts it once (src/server/welcome.rs); this
// only keeps one ring in flight.
import { welcomeApi } from './endpoints';
import { useSessionStore } from '../stores/sessionStore';

let ringing = false;

/** Ring from the chat the page shows: she greets there, where the card stood. */
export function ringWelcome(): void {
  if (ringing) return;
  ringing = true;
  const shown = useSessionStore.getState().activeSessionId;
  welcomeApi.greet(shown).catch(() => {}).finally(() => { ringing = false; });
}
