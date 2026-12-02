import { EFFORT_WORD } from './effortChip.mts';

const chinese: Record<string, string> = {
  off: '不思考', low: '低', medium: '中', high: '高', xhigh: '超高', max: '最高', ultra: '极限',
};

export function parseEffortCommand(text: string, images?: readonly string[]): string | null {
  if (images?.length || !/^\/effort(?:\s|$)/.test(text.trim())) return null;
  return text.trim().slice('/effort'.length).trim();
}

export function resolveEffort(input: string, offered: readonly string[]): string | null {
  const word = input.trim().toLowerCase();
  return offered.find((value) => value.toLowerCase() === word || EFFORT_WORD[value]?.toLowerCase() === word || chinese[value] === word) ?? null;
}

export const effortSuggestion = {
  key: 'cmd-effort', label: '/effort', description: 'Show or change thinking for this chat', isBuiltin: true,
};
