import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { ContentBlock } from '../src/types.ts';
import { foldKinds, liveCall, shownToolName, toolFolds } from '../src/lib/toolFold.mts';
import { endedCalls, savedToolBlocks } from '../src/lib/toolStatus.mts';

const call = (tool: string, extra: Partial<ContentBlock> = {}): ContentBlock =>
  ({ type: 'tool_use', tool, status: 'done', ...extra });

const look = call('Look');
const analyse = call('Analyse');
const text: ContentBlock = { type: 'text', text: 'Let’s review your lesson.' };
const bash = call('Bash', { output: ['a', 'b', 'c', 'd'] });
const read = call('Read');
const edit = call('Edit', { diffData: { diff_type: 'edit', path: 'notes' } });
const failed = call('Bash', { status: 'failed', isError: true, output: ['boom'] });
const running = call('Bash', { status: 'running', output: ['line 1'] });
const approval = call('Browser', { status: 'running', output: ['Waiting for your OK in the browser — allow example.com?'] });

const stretch = (blocks: ContentBlock[], generating = false) => toolFolds(blocks, 'stretch', generating);
const turn = (blocks: ContentBlock[], generating = false) => toolFolds(blocks, 'turn', generating);
const indexes = (folds: ReturnType<typeof toolFolds>) => folds.map((f) => f.indexes);

// ── a chat: one line per stretch between the agent's words ──

test('finished calls fold together, a command with output too', () => {
  assert.deepEqual(stretch([bash, read, bash]), [{ at: 0, first: 0, indexes: [0, 1, 2], failed: 0, working: false }]);
});

test('the agent’s words part the stretches; a lone call keeps its own line', () => {
  assert.deepEqual(indexes(stretch([bash, read, text, bash, text, read, read])), [[0, 1], [5, 6]]);
});

test('the running call stays below the fold and is the live one', () => {
  const blocks = [bash, read, running];
  assert.deepEqual(indexes(stretch(blocks, true)), [[0, 1]]);
  assert.equal(liveCall(blocks), 2);
  assert.equal(liveCall([bash, read]), -1);
});

test('of calls made together, one still running stays below those that ended', () => {
  const [fold] = stretch([running, bash, read], true);
  assert.equal(fold.at, 0);
  assert.deepEqual(fold.indexes, [1, 2]);
});

test('a failed call folds and is counted', () => {
  assert.equal(stretch([bash, failed, read])[0].failed, 1);
});

test('a changed file keeps its row; a change that failed folds', () => {
  const refused = call('Write', { status: 'failed' });
  assert.deepEqual(indexes(stretch([read, edit, bash, refused])), [[0, 2, 3]]);
});

test('a file changed many times keeps one row, its last change', () => {
  const on = (path: string, tool = 'Edit') => call(tool, { args: JSON.stringify({ path, old_string: 'x' }) });
  assert.deepEqual(indexes(stretch([on('a'), on('a'), on('b', 'Write'), on('a'), read])), [[0, 1, 4]]);
  // The change running now stands by itself below the last finished one.
  assert.deepEqual(indexes(stretch([on('a'), on('a'), on('a'), { ...on('a'), status: 'running' }], true)), [[0, 1]]);
});

test('a call waiting for the person never folds', () => {
  const asking = call('Bash', { status: 'running' }); // its permission card is open
  assert.deepEqual(indexes(stretch([read, bash, asking], true)), [[0, 1]]);
  assert.deepEqual(indexes(stretch([read, bash, approval], true)), [[0, 1]]);
});

test('a reload folds as the live reply did once it ended', () => {
  const live = [read, bash, edit, failed, { ...running, id: 'cut' }];
  const saved = savedToolBlocks(live.map((b) => ({ tool: b.tool!, args: '{}', status: b.status })), 'row');
  assert.deepEqual(stretch(saved), stretch(endedCalls(live)!));
  assert.deepEqual(turn(saved), turn(endedCalls(live)!));
  // Read mid-run, the running call is still running.
  const midRun = savedToolBlocks(live.map((b) => ({ tool: b.tool!, status: b.status })), 'row', true);
  assert.deepEqual(stretch(midRun), stretch(live));
});

test('a call on its own line is named as in a fold', () => {
  assert.deepEqual([shownToolName('mcp__memory__memory_add'), shownToolName('Bash'), shownToolName()], ['memory_add', 'Bash', 'Tool']);
});

test('the kinds, most used first, without a server’s prefix', () => {
  const blocks = [read, bash, call('mcp__memory__memory_search'), bash];
  assert.equal(foldKinds(blocks, stretch(blocks)[0]), 'Bash ×2, Read, memory_search');
});

// ── an app's panel: one line for the whole reply ──

test('one fold spans tool calls on either side of the agent’s words', () => {
  assert.deepEqual(turn([look, text, analyse, call('Finding'), text, look]),
    [{ at: 0, first: 0, indexes: [0, 2, 3, 5], failed: 0, working: false }]);
});

test('refused and failed calls still count, once each', () => {
  const refused = call('Look', { status: 'failed', isError: true, summary: 'Permission denied by user' });
  const [fold] = turn([refused, analyse, call('Finding', { isError: true })]);
  assert.deepEqual([fold.indexes, fold.failed], [[0, 1, 2], 2]);
});

test('browser approvals, coming output and changed files stay outside the fold', () => {
  assert.deepEqual(turn([look, text, approval, running, edit, analyse], true),
    [{ at: 0, first: 0, indexes: [0, 5], failed: 0, working: true }]);
  assert.deepEqual(turn([text, approval, running, edit], true), []);
});

test('the working fold grows in place and stays working between calls', () => {
  const next = call('Finding', { status: 'running' });
  assert.deepEqual(turn([text, look], true), [{ at: 1, first: 1, indexes: [1], failed: 0, working: true }]);
  assert.deepEqual(turn([text, look, next], true), [{ at: 1, first: 1, indexes: [1, 2], failed: 0, working: true }]);
  // A history snapshot taken mid-run can carry a running call without a live bubble.
  assert.equal(turn([next])[0].working, true);
});
