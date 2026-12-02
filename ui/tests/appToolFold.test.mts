import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { ContentBlock } from '../src/types.ts';
import { appToolFold } from '../src/lib/appToolFold.mts';

const call = (tool: string, extra: Partial<ContentBlock> = {}): ContentBlock =>
  ({ type: 'tool_use', tool, status: 'done', ...extra });

const look = call('Look');
const analyse = call('Analyse');
const text: ContentBlock = { type: 'text', text: 'Let’s review your lesson.' };

test('one fold spans tool calls on either side of the agent’s words', () => {
  const turn = [look, text, analyse, call('Finding'), text, look];
  assert.deepEqual(appToolFold(turn, true, false), { indexes: [0, 2, 3, 5], failed: 0, working: false });
});

test('refused and failed calls still count, once each', () => {
  const refused = call('Look', { status: 'failed', isError: true, summary: 'Permission denied by user' });
  const failed = call('Finding', { isError: true });
  assert.deepEqual(appToolFold([refused, analyse, failed], true, false), { indexes: [0, 1, 2], failed: 2, working: false });
});

test('questions, plans, browser approvals and tool widgets stay outside the fold', () => {
  const question: ContentBlock = { type: 'text', text: 'Which word should we review?' };
  const plan: ContentBlock = { type: 'text', text: '{"type":"plan","plan":{}}' };
  const approval = call('Browser', { status: 'running', output: ['Waiting for your OK in the browser — allow example.com?'] });
  const output = call('Bash', { output: ['hello'] });
  const edit = call('Edit', { diffData: { diff_type: 'edit', path: 'notes' } });
  assert.deepEqual(appToolFold([look, question, approval, plan, output, edit, analyse], true, true), {
    indexes: [0, 6], failed: 0, working: true,
  });
  assert.equal(appToolFold([question, plan, approval, output, edit], true, true), undefined);
});

test('the working fold grows in place and stays working between calls', () => {
  const first = appToolFold([text, look], true, true);
  const running = call('Finding', { status: 'running' });
  assert.deepEqual(first, { indexes: [1], failed: 0, working: true });
  assert.deepEqual(appToolFold([text, look, running], true, true), { indexes: [1, 2], failed: 0, working: true });
  // A history snapshot taken mid-run can carry a running call without a live bubble.
  assert.equal(appToolFold([running], true, false)?.working, true);
});

test('outside the app panel nothing folds', () => {
  assert.equal(appToolFold([look, text, analyse], false, false), undefined);
});
