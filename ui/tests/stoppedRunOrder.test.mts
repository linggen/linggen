// node --test ui/tests/*.test.mts (Node strips the types).
// Seen 2026-12-22: a run stopped mid-tool and the next message sent within the
// same second. A load brings the message back stamped in whole seconds, before
// the stopped run's bubble (stamped in ms), so the bubble was drawn under it.
// The real merge (messageUtils.mergeChatMessages), then what computeDisplay
// does: bind the runs, sort by the one time order.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import { bindRuns, sealedSegment } from '../src/lib/runBinding.mts';
import { sortByTime } from '../src/lib/timeOrder.mts';
import type { ChatMessage, ContentBlock } from '../src/types.ts';

// The app's own modules import each other without `.ts`, and are ES modules
// whatever package.json says, as Vite reads them.
registerHooks({
  resolve: (specifier, context, next) => {
    if (!specifier.startsWith('.')) return next(specifier, context);
    const named = /\.m?ts$/.test(specifier) ? specifier : `${specifier}.ts`;
    return { ...next(named, context), format: 'module-typescript' };
  },
});
const { mergeChatMessages } = await import('../src/lib/messageUtils.ts');

const SEC = 1_797_258_000_000; // one whole second of a real clock, in ms

const call = (id: string, status: ContentBlock['status']): ContentBlock =>
  ({ type: 'tool_use', id, tool: 'Bash', status, timestampMs: 1 });
const sent = (text: string, timestampMs: number, over: Partial<ChatMessage> = {}): ChatMessage =>
  ({ role: 'user', from: 'user', to: 'ling', text, timestamp: '', timestampMs, clientId: `c-${text}`, ...over });
const bubble = (runId: string, id: string, timestampMs: number, over: Partial<ChatMessage> = {}): ChatMessage => ({
  role: 'agent', from: 'ling', to: 'user', text: '', timestamp: '', timestampMs,
  runId, live: true, seenSaved: 0, content: [call(id, 'failed')], ...over,
});
const saved = (runId: string, id: string, rowOrder: number, over: Partial<ChatMessage> = {}): ChatMessage => ({
  role: 'agent', from: 'ling', to: 'user', text: '', timestamp: '', timestampMs: SEC,
  runId, content: [call(id, 'failed')], rowOrder, ...over,
});
const shown = (msgs: ChatMessage[]) =>
  sortByTime(bindRuns(msgs)).map((m) => m.text || (m.content || []).map((b) => b.id).join(','));

test('a stopped run stays above the message sent in the same second', () => {
  const live = [
    sent('first', SEC + 100),
    bubble('a', 'stopped', SEC + 300),
    sent('second', SEC + 900),
    bubble('b', 'drawn', SEC + 1200, { isGenerating: true }),
  ];
  assert.deepEqual(shown(live), ['first', 'stopped', 'second', 'drawn']);
  const load = [
    sent('first', SEC, { rowOrder: 0 }),
    saved('a', 'stopped', 1, { interrupted: true, runEndedMs: SEC }),
    sent('second', SEC, { rowOrder: 2 }),
  ];
  const once = mergeChatMessages(load, live);
  assert.deepEqual(shown(once), ['first', 'stopped', 'second', 'drawn']);
  assert.deepEqual(shown(mergeChatMessages(load, once)), ['first', 'stopped', 'second', 'drawn']);
});

test('work sealed by a message in the same second stays above it', () => {
  const run = bubble('a', 'before', SEC + 300, { isGenerating: true });
  const live = [
    sent('first', SEC + 100),
    sealedSegment(run),
    sent('joined', SEC + 600),
    bubble('a', 'after', SEC + 800, { isGenerating: true }),
  ];
  const load = [
    sent('first', SEC, { rowOrder: 0 }),
    saved('a', 'before', 1),
    sent('joined', SEC, { rowOrder: 2 }),
    saved('a', 'after', 3),
  ];
  assert.deepEqual(shown(mergeChatMessages(load, live)), ['first', 'before', 'joined', 'after']);
});

test('a run still going keeps its own time, its rows loaded or not', () => {
  const live = [sent('first', SEC + 100), bubble('a', 'running', SEC + 300, { isGenerating: true })];
  const load = [sent('first', SEC, { rowOrder: 0 }), saved('a', 'running', 1)];
  const merged = mergeChatMessages(load, live);
  assert.equal(merged.find((m) => m.live)?.rowOrder, undefined);
  assert.deepEqual(shown(merged), ['first', 'running']);
});
