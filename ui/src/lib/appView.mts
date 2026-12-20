// How a launch that names one of an app's views (a tapped offer's `open`:
// 灵境's `lingtian`, Shifu's `files`) reaches the app's page in the desktop
// app's tabs. A page not up yet loads at `?view=`; a page already up is told
// by message and never reloaded — a reload would restart what the person is
// in the middle of, and the same `?view=` again would change nothing at all.
// What a view means is the page's own (skill-spec § App-mode `linggen:view`).
//
// An app's own chat (`/embed`, framed in the app's page) in a browser opens
// nothing of its own: the app it sits in is told the view through its chat
// bridge (shared/chat-bridge.js, `view`), and another app opens as a browser
// tab, as the main page opens one (lib/appHost.ts `openApp`).

export const VIEW_MESSAGE = 'linggen:view';

/** `load`: open the frame at `?view=`; `tell`: message the frame that is up;
 *  `none`: the launch names no view. */
export function viewLanding(frameUp: boolean, view: string | undefined): 'none' | 'load' | 'tell' {
  if (!view) return 'none';
  return frameUp ? 'tell' : 'load';
}

/** The message an app's page that is up is told a view by. */
export function viewMessage(view: string): { type: string; view: string } {
  return { type: VIEW_MESSAGE, view };
}

/** Where a launch tapped in an app's own chat in a browser goes: the app the
 *  chat sits in (`pinned`) is told the view it names — no reload, no second
 *  tab; any other app, or an outside page, opens as a browser tab. */
export function embedLanding(
  launch: { skill: string; url: string },
  pinned: string,
): { to: 'page'; view: string | undefined } | { to: 'tab' } {
  if (!pinned || launch.skill !== pinned || !launch.url.startsWith('/')) return { to: 'tab' };
  const view = new URLSearchParams(launch.url.split('?')[1] ?? '').get('view') || undefined;
  return { to: 'page', view };
}
