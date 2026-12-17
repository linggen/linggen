// Ling's welcome at the Mac's first open, as this page draws it. The engine
// decides who is new and how far the welcome went (src/server/welcome.rs,
// page_state `welcome`); this only maps its answer to a place on the page.

/** The three questions, by the engine's ids — held to its list by a Rust test. */
export const QUESTION_IDS = ['different', 'what_can_i_do', 'yinyue'] as const;
export type QuestionId = typeof QUESTION_IDS[number];

/** Each question's words, in English; the page sends them in its own language. */
export const QUESTION_WORDS: Record<QuestionId, string> = {
  different: 'How is Linggen different from other AI?',
  what_can_i_do: 'What can I do with it?',
  yinyue: 'Who is Yinyue?',
};

export type WelcomeView = {
  stage: 'welcome' | 'asking' | 'over';
  asked: QuestionId[];
  /** A model has a sign-in or a key. */
  can_speak: boolean;
  /** Round two's enrollment key, when this account is enrolled. */
  key?: string;
  /** The name field stands under her greeting. */
  ask_name?: boolean;
  /** The survey choices stand under her greeting. */
  ask_survey?: boolean;
  /** Today's starter tip, once the first-meeting day has passed. */
  tip?: TipView;
};

/** One typed destination a starter tip can open (server::welcome::Door). */
export type TipDoor = { kind: 'app'; skill: string } | { kind: 'pair' } | { kind: 'chat_gpt' };

/** Today's starter tip, as the engine selected it. */
export type TipView = {
  topic: string;
  door: TipDoor;
  /** A trial account: the turn needs an explicit request. */
  needs_request: boolean;
};

/** The survey's closed vocabulary — the site's STEP_ENUMS.purpose, held to
 *  the engine's telemetry::Purpose list by a Rust test. */
export const PURPOSE_IDS = [
  'everyday', 'work', 'learning', 'health', 'money', 'music', 'story', 'explore', 'other',
] as const;
export type PurposeId = typeof PURPOSE_IDS[number];

/** Each purpose's control label, in English; the page shows it in its own language. */
export const PURPOSE_WORDS: Record<PurposeId, string> = {
  everyday: 'Everyday help',
  work: 'Work and projects',
  learning: 'Learning and languages',
  health: 'Health',
  money: 'Personal finances',
  music: 'Music',
  story: 'Exploring Lingjing',
  explore: 'Just looking around',
  other: 'Something else',
};

/** Where a tip's one tap goes: an app page, the phone pairing settings, or
 *  the models settings. Navigation only — it approves nothing. */
export function tipDoorPath(door: TipDoor): { app?: string; settings?: 'phone' | 'models' } {
  if (door.kind === 'app') return { app: door.skill };
  if (door.kind === 'pair') return { settings: 'phone' };
  return { settings: 'models' };
}

/** Where the page stands: the home chat (no app's, no mission's — on a fresh
 *  Mac, no session yet), whether it holds rows yet, and whether a turn runs there. */
export type WelcomeAt = { home: boolean; empty: boolean; busy: boolean };

/** What the welcome draws here: the card in the empty chat, the questions
 *  under her greeting's thread (never in an empty one), the round-two
 *  controls (name field, survey) under it, or nothing. */
export function welcomeDraws(view: WelcomeView | null | undefined, at: WelcomeAt): 'card' | 'questions' | null {
  if (!view || !at.home) return null;
  if (view.stage === 'welcome') return at.empty ? 'card' : null;
  if (view.stage === 'asking' && !at.empty && !at.busy && questionsLeft(view).length > 0) return 'questions';
  return null;
}

/** Whether the round-two controls stand under her greeting: the name field
 *  or the survey while she is asking, or the day's tip — which the engine
 *  (server/welcome.rs `tip_eligible`) gives only once those are done, also
 *  after the welcome is over — once the thread has rows. */
export function asksUnderGreeting(view: WelcomeView | null | undefined, at: WelcomeAt): boolean {
  if (!view || !at.home || at.empty || at.busy) return false;
  if (view.tip) return true;
  return view.stage === 'asking' && (!!view.ask_name || !!view.ask_survey);
}

/** The questions not asked yet, in order. */
export function questionsLeft(view: WelcomeView): QuestionId[] {
  return QUESTION_IDS.filter((q) => !view.asked.includes(q));
}

/** Whether the page rings for her greeting: a welcome she can answer, in the
 *  home chat. The engine decides again; a second ring starts nothing. */
export function ringsGreeting(view: WelcomeView | null | undefined, home: boolean): boolean {
  return !!view && view.stage === 'welcome' && view.can_speak && home;
}

/** The two a newcomer is sent to first (the story where Yinyue is found, and
 *  the lessons), then the rest in the tab bar's order. A display order, not
 *  a second list of apps. */
const FIRST = ['lingjing', 'lingyu'];
export function welcomeOrder<T extends { name: string }>(apps: T[]): T[] {
  const first = FIRST.flatMap((n) => apps.filter((a) => a.name === n));
  return [...first, ...apps.filter((a) => !FIRST.includes(a.name))];
}
