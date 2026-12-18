/** Recent `!` shell commands, newest first, kept in this browser. */

export const BANG_HISTORY_KEY = 'linggen.bangHistory';
export const BANG_HISTORY_LIMIT = 20;

type Store = { getItem(key: string): string | null; setItem(key: string, value: string): void };

/** The field is a shell command once it starts with `!`, even before the rest is typed. */
export function typingBang(text: string): boolean {
  return text.trimStart().startsWith('!');
}

/** The line as he would type it again, or nothing when it is not a command. */
export function bangCommand(text: string): string | null {
  const trimmed = text.trim();
  if (!trimmed.startsWith('!') || trimmed.slice(1).trim() === '') return null;
  return trimmed;
}

/** Newest first, a repeat moved to the front, capped. */
export function rememberBangList(history: readonly string[], text: string): string[] {
  const cmd = bangCommand(text);
  if (!cmd) return history.slice();
  return [cmd, ...history.filter((item) => item !== cmd)].slice(0, BANG_HISTORY_LIMIT);
}

/**
 * The stored command `typed` is the start of, when there is more to fill in.
 * `!` offers the newest; `! cd` offers the newest that starts that way.
 */
export function bangCompletion(history: readonly string[], typed: string): string | undefined {
  if (!typed.startsWith('!')) return undefined;
  return history.find((item) => item.startsWith(typed) && item.length > typed.length);
}

function browserStore(): Store | null {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage;
  } catch {
    return null;
  }
}

export function readBangHistory(storage: Store | null = browserStore()): string[] {
  if (!storage) return [];
  try {
    const parsed = JSON.parse(storage.getItem(BANG_HISTORY_KEY) ?? '[]');
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((item): item is string => typeof item === 'string' && bangCommand(item) === item)
      .slice(0, BANG_HISTORY_LIMIT);
  } catch {
    return [];
  }
}

export function rememberBang(text: string, storage: Store | null = browserStore()): string[] {
  const next = rememberBangList(readBangHistory(storage), text);
  if (storage && bangCommand(text)) {
    try { storage.setItem(BANG_HISTORY_KEY, JSON.stringify(next)); } catch { /* a private window may refuse */ }
  }
  return next;
}
