import { create } from 'zustand';

export const approvalLabels = { ask: 'Ask', auto: 'Auto', full: 'Full Access' } as const;
export type ApprovalMode = keyof typeof approvalLabels;

// A fresh page never restores an elevated choice. The host independently
// checks identity and turn origin before accepting a local preference.
export const useApproval = create<{
  choices: ReadonlyMap<string, ApprovalMode>;
  pick: (session: string, mode: ApprovalMode) => void;
}>((set) => ({
  choices: new Map(),
  pick: (session, mode) => set(({ choices }) => ({ choices: new Map(choices).set(session, mode) })),
}));

export function localChat(id: string | null | undefined, creator?: string) {
  return !!id && creator === 'user' && ['localhost', '127.0.0.1', '[::1]'].includes(location.hostname);
}
