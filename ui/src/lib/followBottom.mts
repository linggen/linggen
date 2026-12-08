// Whether a chat list keeps following new output down to its bottom.
// The one place that decides it: useAutoScroll asks here after every scroll
// the reader made, by any means — wheel, trackpad, touch, the scrollbar, the
// keyboard, find-in-page. A scroll the list made itself is not asked.

/** How close to the bottom counts as "at the bottom", in pixels. */
export const BOTTOM_PX = 30;

export interface ReaderScroll {
  /** Following before this scroll. */
  following: boolean;
  /** scrollTop before and after the scroll. */
  fromTop: number;
  top: number;
  /** Distance from the bottom after the scroll. */
  fromBottom: number;
}

export function followsAfter({ following, fromTop, top, fromBottom }: ReaderScroll): boolean {
  // Moved up and is now away from the bottom: they are reading; stop.
  // (Content shrinking under a reader at the bottom also lowers scrollTop,
  // but leaves them at the bottom, so it does not stop the follow.)
  if (top < fromTop && fromBottom > BOTTOM_PX) return false;
  // Moved down to the bottom: follow again.
  if (top > fromTop && fromBottom <= BOTTOM_PX) return true;
  return following;
}
