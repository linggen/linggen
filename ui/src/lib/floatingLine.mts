// Which of the person's lines the chat's sticky "You: …" banner names
// (components/chat/useFloatingUserMessage.ts reads the rows; this decides).
// The nearest row whose top has gone under the banner's band at the top of
// the list. A list not scrolled at all has nothing above its top: a short
// chat's first line sits in that band, and naming it drew the line twice.

export const BANNER_HEIGHT = 48;

export interface LineRow {
  index: number;
  top: number;
}

/** The index of the line to name, or -1 for no banner. */
export function nearestLineAbove(scrollTop: number, listTop: number, rows: Iterable<LineRow>): number {
  if (scrollTop <= 0) return -1;
  const threshold = listTop + BANNER_HEIGHT;
  let best = -1;
  let bestTop = -Infinity;
  for (const row of rows) {
    if (row.top < threshold && row.top > bestTop) {
      bestTop = row.top;
      best = row.index;
    }
  }
  return best;
}
