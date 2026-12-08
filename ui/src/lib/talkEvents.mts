import type { PageState, UiEvent } from '../types/uiEvents';

// The chat dispatcher is the only source. Global-only pushes do not replace
// scoped state; a scoped push without takes_talk withdraws the offer.
let page: PageState | null = null;
const pages = new Set<() => void>();
const events = new Set<(event: UiEvent) => void>();

let scope: string | undefined;
export function scopeTalkPage(session: string | null, app: string | null) {
  const next = JSON.stringify([session, app]);
  if (next === scope) return;
  scope = next;
  page = null;
  pages.forEach(listener => listener());
}

export const talkPage = () => page;
export function watchTalkPage(listener: () => void) {
  pages.add(listener);
  return () => { pages.delete(listener); };
}
export function watchTalkEvents(listener: (event: UiEvent) => void) {
  events.add(listener);
  return () => { events.delete(listener); };
}
export function dispatchTalkEvent(event: UiEvent) {
  if (event.kind === 'page_state' && event.data?.session_id) {
    page = event.data;
    pages.forEach(listener => listener());
  }
  events.forEach(listener => listener(event));
}
