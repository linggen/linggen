import { createContext, useMemo, useState } from 'react';
import type { FoldScope } from '../../lib/toolFold.mts';

interface ToolFoldState {
  scope: FoldScope;
  sessionId: string | null;
  opened: ReadonlySet<string>;
  toggle: (key: string) => void;
}

/** ChatWidget provides it, above both the live and the finished rows, so a
 *  fold the person opened stays open as its reply ends. */
export const ToolFoldContext = createContext<ToolFoldState | null>(null);

export function useToolFoldState(scope: FoldScope, sessionId: string | null): ToolFoldState {
  const [opened, setOpened] = useState<ReadonlySet<string>>(() => new Set());
  return useMemo(() => ({
    scope,
    sessionId,
    opened,
    toggle: (key: string) => setOpened((prev) => {
      const next = new Set(prev);
      if (!next.delete(key)) next.add(key);
      return next;
    }),
  }), [scope, sessionId, opened]);
}
