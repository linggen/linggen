// `/memory:solve` — the chat's door to the memory solve, the same run the task
// wall's 「让 Ling 处理」 starts (`components/memory/dreamApi.mts` startSolve,
// the built-in `memory-solve` mission). Named as Claude Code's plugin names it
// (`/linggen:solve`'s job). A standalone command, never a prefix.
export function isSolveCommand(text: string, images?: readonly string[]): boolean {
  return text.trim() === '/memory:solve' && !images?.length;
}

export const solveSuggestion = {
  key: 'cmd-solve', label: '/memory:solve', description: 'Go through the memory rows to check, with you watching', isBuiltin: true,
};
