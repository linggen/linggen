import { create } from 'zustand';

export const approvalLabels = { ask: 'Ask', auto: 'Auto', full: 'Full Access' } as const;
export type ApprovalMode = keyof typeof approvalLabels;

// A pick lives in this page only: a fresh page starts from the engine's
// default (`agent.default_approval_mode`, page state `default_approval_mode`),
// never from an elevated choice kept from before. The host checks identity
// and turn origin again before taking a page's mode.
export const useApproval = create<{
  choices: ReadonlyMap<string, ApprovalMode>;
  pick: (session: string, mode: ApprovalMode) => void;
}>((set) => ({
  choices: new Map(),
  pick: (session, mode) => set(({ choices }) => ({ choices: new Map(choices).set(session, mode) })),
}));
