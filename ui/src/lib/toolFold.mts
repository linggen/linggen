import type { ContentBlock } from '../types.ts';
import { toolFailed, toolStatusLine } from './toolStatus.mts';

/** How far one fold reaches. `turn`: an app's panel, one line for all the
 *  calls of a reply. `stretch`: every other chat, one line for the finished
 *  calls between two pieces of the agent's words. */
export type FoldScope = 'turn' | 'stretch';

export interface ToolFold {
  /** The block whose place the line takes. */
  at: number;
  /** The first call the fold reaches over: it names the fold as it grows. */
  first: number;
  indexes: number[];
  failed: number;
  working: boolean;
}

/** Tools that change a file: by name, not by `diffData`, for a reloaded call
 *  has no diff. */
const FILE_CHANGES = new Set(['Edit', 'Write']);

/** The file a call changed, or null: it changes none, or it failed. */
function changedFile(block: ContentBlock): string | null {
  if (!FILE_CHANGES.has(block.tool || '') || toolFailed(block)) return null;
  try {
    const args = JSON.parse(block.args || '');
    return args.file_path || args.path || block.args;
  } catch {
    return block.args || '';
  }
}

/** The calls of a group that keep their own row, whatever the scope: the one a
 *  person has to answer, a command whose output is coming in, and each changed
 *  file's last change (one row a file, however often it was changed). */
function rowsKept(blocks: readonly ContentBlock[], calls: readonly number[]): Set<number> {
  const lastChange = new Map<string, number>();
  const kept = new Set<number>();
  for (const i of calls) {
    const block = blocks[i];
    const file = changedFile(block);
    if (toolStatusLine(block) || (isRunning(block) && (file !== null || block.output?.length))) kept.add(i);
    else if (file !== null) lastChange.set(file, i);
  }
  for (const i of lastChange.values()) kept.add(i);
  return kept;
}

const isRunning = (block: ContentBlock) => block.status === 'running';

/** The groups of calls a scope folds over, as indexes into `blocks`. */
function reaches(blocks: readonly ContentBlock[], scope: FoldScope): number[][] {
  const groups: number[][] = [[]];
  blocks.forEach((block, i) => {
    if (block.type === 'tool_use') groups.at(-1)!.push(i);
    else if (scope === 'stretch') groups.push([]);
  });
  return groups.filter((g) => g.length);
}

/** The one place that says which tool rows of a reply fold into a line; every
 *  other row keeps its place. `blocks` are the ones on screen: text the page
 *  hides must not part a stretch. */
export function toolFolds(blocks: readonly ContentBlock[], scope: FoldScope, generating: boolean): ToolFold[] {
  return reaches(blocks, scope).flatMap((calls) => {
    const kept = rowsKept(blocks, calls);
    const indexes = calls.filter((i) => !kept.has(i) && (scope === 'turn' || !isRunning(blocks[i])));
    // A finished call that stands alone already is one line, and says more.
    if (indexes.length < (scope === 'turn' ? 1 : 2)) return [];
    const running = calls.find((i) => isRunning(blocks[i]));
    return [{
      // Calls made together end in any order: one still running stays below.
      at: scope === 'stretch' && running !== undefined ? Math.min(indexes[0], running) : indexes[0],
      first: calls[0],
      indexes,
      failed: indexes.filter((i) => toolFailed(blocks[i])).length,
      working: scope === 'turn' && (generating || indexes.some((i) => isRunning(blocks[i]))),
    }];
  });
}

/** A tool's name as a person reads it, on its own line and in a fold:
 *  `mcp__memory__memory_search` is `memory_search`. */
export const shownToolName = (tool?: string): string => (tool || 'Tool').split('__').at(-1)!;

/** What a fold holds, most used first: `Bash ×5, Read ×2, Grep`. */
export function foldKinds(blocks: readonly ContentBlock[], fold: ToolFold): string {
  const counts = new Map<string, number>();
  for (const i of fold.indexes) {
    const name = shownToolName(blocks[i].tool);
    counts.set(name, (counts.get(name) ?? 0) + 1);
  }
  return [...counts].sort((a, b) => b[1] - a[1]).map(([name, n]) => (n > 1 ? `${name} ×${n}` : name)).join(', ');
}

/** The call whose output shows as it comes: the last one running. */
export const liveCall = (blocks: readonly ContentBlock[]): number =>
  blocks.findLastIndex((b) => b.type === 'tool_use' && isRunning(b));
