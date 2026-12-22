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

/** Tools that change a file: each finished one keeps a row naming the file.
 *  By name, not by `diffData`: a reloaded call has no diff. */
const FILE_CHANGES = new Set(['Edit', 'Write']);

/** The calls that keep their own row, whatever the scope: the one a person
 *  has to answer, a file's change, and a command whose output is coming in. */
function keepsRow(block: ContentBlock): boolean {
  if (toolStatusLine(block)) return true;
  if (FILE_CHANGES.has(block.tool || '')) return !toolFailed(block);
  return block.status === 'running' && !!block.output?.length;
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
    const indexes = calls.filter((i) => !keepsRow(blocks[i]) && (scope === 'turn' || !isRunning(blocks[i])));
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

/** What a fold holds, most used first: `Bash ×5, Read ×2, Grep`. */
export function foldKinds(blocks: readonly ContentBlock[], fold: ToolFold): string {
  const counts = new Map<string, number>();
  for (const i of fold.indexes) {
    // `mcp__memory__memory_search` reads as `memory_search`.
    const name = (blocks[i].tool || 'Tool').split('__').at(-1)!;
    counts.set(name, (counts.get(name) ?? 0) + 1);
  }
  return [...counts].sort((a, b) => b[1] - a[1]).map(([name, n]) => (n > 1 ? `${name} ×${n}` : name)).join(', ');
}

/** The call whose output shows as it comes: the last one running. */
export const liveCall = (blocks: readonly ContentBlock[]): number =>
  blocks.findLastIndex((b) => b.type === 'tool_use' && isRunning(b));
