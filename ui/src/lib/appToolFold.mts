import type { ContentBlock } from '../types.ts';
import { toolFailed, toolStatusLine } from './toolStatus.mts';

type ToolFold = {
  indexes: number[];
  failed: number;
  working: boolean;
};

/** One fold at the first eligible tool row. Everything else keeps its place.
 *  Questions and plans have their own render paths; tool rows with an inline
 *  widget or live prompt also stay visible. */
export function appToolFold(
  blocks: readonly ContentBlock[],
  enabled: boolean,
  generating: boolean,
): ToolFold | undefined {
  if (!enabled) return;
  const fold: ToolFold = { indexes: [], failed: 0, working: generating };
  blocks.forEach((block, i) => {
    if (block.type !== 'tool_use' || block.diffData || toolStatusLine(block)) return;
    if (block.tool === 'Bash' && block.output?.length) return;
    fold.indexes.push(i);
    if (toolFailed(block)) fold.failed++;
    if (block.status === 'running') fold.working = true;
  });
  return fold.indexes.length ? fold : undefined;
}
