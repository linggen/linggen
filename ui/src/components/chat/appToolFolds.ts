import { createContext } from 'react';

/** Only EmbedApp enables this. State lives above both the live and finished rows. */
export const AppToolFolds = createContext<{
  sessionId: string | null;
  opened: ReadonlySet<string>;
  toggle: (key: string) => void;
} | null>(null);
