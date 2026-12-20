// How a launch that names one of an app's views (a tapped offer's `open`:
// 灵境's `lingtian`, Shifu's `files`) reaches the app's page in the desktop
// app's tabs. A page not up yet loads at `?view=`; a page already up is told
// by message and never reloaded — a reload would restart what the person is
// in the middle of, and the same `?view=` again would change nothing at all.
// What a view means is the page's own (skill-spec § App-mode `linggen:view`).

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
