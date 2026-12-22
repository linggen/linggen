/**
 * The chat's one time order. Saved rows carry their place in the session's
 * history (`rowOrder`): rows saved in the same second — a message a running
 * turn took in and the reply around it — keep the order the engine stored
 * them in, whatever order a merge produced them in. A saved time is whole
 * seconds; a finished live bubble that took its saved rows' place
 * (`runBinding.placedByRows`) still has its own ms, so it is compared by the
 * second too — else it fell under the next message sent in that second.
 * Anything else that ties keeps its place in the list. Rows with no time go
 * last.
 */
import type { ChatMessage } from '../types.ts';

/** The time a row sorts by: whole seconds once it has a stored place. */
const sortTime = (m: ChatMessage): number => {
  const ms = m.timestampMs ?? 0;
  return m.rowOrder == null ? ms : Math.floor(ms / 1000) * 1000;
};

export function sortByTime(messages: readonly ChatMessage[]): ChatMessage[] {
  return messages
    .map((msg, index) => ({ msg, index }))
    .sort((a, b) => {
      const ta = sortTime(a.msg);
      const tb = sortTime(b.msg);
      if (ta <= 0 && tb <= 0) return a.index - b.index;
      if (ta <= 0) return 1;
      if (tb <= 0) return -1;
      if (ta !== tb) return ta - tb;
      const ra = a.msg.rowOrder;
      const rb = b.msg.rowOrder;
      if (ra != null && rb != null && ra !== rb) return ra - rb;
      return a.index - b.index;
    })
    .map((entry) => entry.msg);
}
