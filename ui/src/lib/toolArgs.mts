import type { ContentBlock } from '../types.ts';

/** A tool row's whole arguments, one `key: value` per line, for any tool
 *  whose row has no widget of its own (Bash shows its command, Edit/Write
 *  their diff). Empty when the row's `label` already says all of it. */
export function toolArgsText(block: ContentBlock, label: string): string {
  if (block.tool === 'Bash' || block.diffData) return '';
  let args: unknown;
  try {
    args = JSON.parse(block.args || '');
  } catch {
    return '';
  }
  if (!args || typeof args !== 'object' || Array.isArray(args)) return '';
  const lines = Object.entries(args as Record<string, unknown>)
    .filter(([, v]) => v !== null && v !== undefined && v !== '')
    .map(([k, v]) => `${k}: ${typeof v === 'string' ? v : JSON.stringify(v)}`);
  if (lines.length === 0) return '';
  const text = lines.join('\n');
  return lines.length === 1 && text.endsWith(`: ${label}`) ? '' : text;
}
