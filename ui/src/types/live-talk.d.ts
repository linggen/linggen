declare module '@linggen/live-talk' {
  import type { TalkMode, TalkSnapshot } from '../lib/talkView.mts';
  import type { PageState, UiEvent } from '../types';

  export interface TalkController {
    view(): TalkSnapshot;
    subscribe(listener: (snapshot: TalkSnapshot) => void): () => void;
    updatePage(page: PageState): void;
    event(item: UiEvent): void;
    start(mode: TalkMode): Promise<TalkSnapshot>;
    switchMode(mode: TalkMode): Promise<TalkSnapshot>;
    toggleMute(): TalkSnapshot;
    resume(): TalkSnapshot;
    end(): Promise<TalkSnapshot>;
  }

  export function createLiveTalk(options: {
    sessionId: string;
    app?: string;
    language: string;
    consent: () => boolean | Promise<boolean>;
    chat: { project_root: string; model_id?: string };
  }, dependencies: {
    post: (path: string, body: unknown, budgetMs?: number) => Promise<{ status: number; body: unknown }>;
  }): TalkController;
}
