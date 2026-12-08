import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { ContentBlock } from '../src/types.ts';
import { toolArgsText } from '../src/lib/toolArgs.mts';

const row = (tool: string, args: unknown): ContentBlock => ({ type: 'tool_use', tool, args: JSON.stringify(args), status: 'done' });

test('a tool row opens to its whole arguments: what the text side told the voice can be read', () => {
  const told = row('tell_voice', { kind: 'found', text: 'Xiaoman is already in shared memory as your cat.' });
  assert.equal(toolArgsText(told, 'found'), 'kind: found\ntext: Xiaoman is already in shared memory as your cat.');
  assert.equal(toolArgsText(row('text_side', { op: 'remember', what: 'a cat', for: null }), 'remember'), 'op: remember\nwhat: a cat');
});

test('a row whose label says it all, a Bash row and a diff row open to nothing more', () => {
  assert.equal(toolArgsText(row('Read', { file_path: '/a/b.txt' }), '/a/b.txt'), '');
  assert.equal(toolArgsText(row('Look', {}), ''), '');
  assert.equal(toolArgsText(row('Bash', { command: 'ls -la' }), 'ls -la'), '');
  assert.equal(toolArgsText({ ...row('Edit', { file_path: '/a', old_string: 'x', new_string: 'y' }), diffData: { diff_type: 'edit', path: '/a' } }, '/a'), '');
  assert.equal(toolArgsText({ type: 'tool_use', tool: 'Odd', args: 'not json' }, 'not json'), '');
});
