import { EFFORT_WORD } from './effortChip.mts';

export function parseEffortCommand(text: string, images?: readonly string[]): string | null {
  if (images?.length || !/^\/effort(?:\s|$)/.test(text.trim())) return null;
  return text.trim().slice('/effort'.length).trim();
}

/** The offered value `input` names: the engine's value, or the level's word as the page shows it — in English, or put
 *  into the person's language by `shown` (the page's own translator, lib/i18n.ts; no second table of words here). */
export function resolveEffort(input: string, offered: readonly string[], shown: (english: string) => string = (word) => word): string | null {
  const word = input.trim().toLowerCase();
  const names = (value: string) => [value, EFFORT_WORD[value] ?? '', shown(EFFORT_WORD[value] ?? '')].map((name) => name.toLowerCase());
  return offered.find((value) => names(value).includes(word)) ?? null;
}

export const effortSuggestion = {
  key: 'cmd-effort', label: '/effort', description: 'Show or change thinking for this chat', isBuiltin: true,
};
