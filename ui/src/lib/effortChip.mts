// The chat's thinking effort, as data: the words of its levels and the level in
// force. The engine says what a model offers (`effort` on each model of the
// list, `ModelManager::effort_choices`); nothing here knows a provider or a
// model name. Words are `W` of lib/modelsWords.mts, put into Chinese by the page.
import { W } from './modelsWords.mts';

/** The fixed word of each value the engine can offer, as the Models page says it. */
export const EFFORT_WORD: Record<string, string> = {
  off: W.effortOff, low: W.effortLow, medium: W.effortMedium, high: W.effortHigh, xhigh: W.effortXhigh, max: W.effortMax,
  ultra: W.effortUltra,
};

/** The word of a level, as the Models page says it (an unknown value is its own word). */
export const effortWord = (level: string): string => EFFORT_WORD[level] ?? level;

/** What a model says about thinking: the values it offers and the level it keeps for new chats. */
export interface EffortModel { effort?: string[] | null; remembered_effort?: string | null }

/** The thinking level in force for a conversation on `model` — the ONE place that decides it (the bar's model
 *  pill, `/effort`, and the home page's read-only line all say what this says; tests/effortChip.test.mts locks it).
 *  The conversation's own level when the model offers it, else the level the engine remembers for the model (always
 *  one of its own; its default when none is stored), else its first. Null when the model offers no levels. */
export function effortInForce(model: EffortModel | null | undefined, conversationLevel?: string | null): string | null {
  const offered = model?.effort ?? [];
  if (!offered.length) return null;
  if (conversationLevel && offered.includes(conversationLevel)) return conversationLevel;
  return model?.remembered_effort ?? offered[0];
}
