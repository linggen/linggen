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
};

/** Where the page stands: the home chat (no app's, no mission's — on a fresh
 *  Mac, no session yet), whether it holds rows yet, and whether a turn runs there. */
export type WelcomeAt = { home: boolean; empty: boolean; busy: boolean };

/** What the welcome draws here: the card in the empty chat, the questions
 *  under her greeting's thread (never in an empty one), or nothing. */
export function welcomeDraws(view: WelcomeView | null | undefined, at: WelcomeAt): 'card' | 'questions' | null {
  if (!view || !at.home) return null;
  if (view.stage === 'welcome') return at.empty ? 'card' : null;
  if (view.stage === 'asking' && !at.empty && !at.busy && questionsLeft(view).length > 0) return 'questions';
  return null;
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
