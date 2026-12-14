// node --test ui/tests/*.test.mts (Node strips the types).
// A note the engine writes at a turn's start (`memory-start`, `memory-recall`)
// is stored BEFORE the turn's own rows, but its event reaches the page AFTER
// the "Loading model…" placeholder opened. The placeholder (no run yet) was
// stamped then; the run's first event claims it later. The claim is the
// moment the page learns which run the bubble is, so the bubble takes that
// time — after every note that came in meanwhile — and the notes stay above
// the turn live, after a sync, and once the turn is done.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { bindRuns, claimForRun } from '../src/lib/runBinding.mts';
import { sortByTime } from '../src/lib/timeOrder.mts';
import type { ChatMessage } from '../src/types.ts';

const SEC = 1000;
const T = 1_797_258_000 * SEC; // a real session's clock, in ms

const placeholder = (ts: number): ChatMessage => ({
  role: 'agent', from: 'ling', to: 'user', text: 'Loading model: x', timestamp: '', timestampMs: ts,
  isGenerating: true, isThinking: true,
});
const note = (from: string, ts: number, extra: Partial<ChatMessage> = {}): ChatMessage => ({
  role: 'agent', from, to: 'ling', text: `[${from}]`, timestamp: '', timestampMs: ts, ...extra,
});
const claimed = (rows: ChatMessage[], runId: string, now: number): ChatMessage[] =>
  claimForRun(rows, rows.findIndex((m) => m.isGenerating && !m.runId), runId, now);
/** What the chat draws: bind runs, then the one time order (computeDisplay). */
const shown = (rows: ChatMessage[]) => sortByTime(bindRuns(rows)).map((m) => m.from);

for (const sender of ['memory-start', 'memory-recall']) {
  test(`${sender}: live, the note stays above the turn that opened before it`, () => {
    // placeholder 0.0s, note 0.4s, the run's first event (claim) 1.2s.
    const rows = claimed([placeholder(T), note(sender, T + 400)], 'r1', T + 1200);
    assert.deepEqual(shown(rows), [sender, 'ling']);
  });

  test(`${sender}: after a sync, the second-floored saved note stays above the bubble`, () => {
    // The placeholder opened at :14.9; the engine stored the note at :15 (a
    // saved row carries whole seconds) and the run's rows at :15 too.
    const saved = [
      note(sender, T + 15 * SEC, { rowOrder: 900 }),
      { ...note('ling', T + 15 * SEC, { rowOrder: 902 }), runId: 'r1', text: 'done', to: 'user' },
    ];
    const bubble = claimed([placeholder(T + 14_900)], 'r1', T + 15_300)[0];
    const done = { ...bubble, isGenerating: false, content: [{ type: 'text' as const, id: 'w', text: 'done' }] };
    assert.deepEqual(shown([...saved, done]), [sender, 'ling']);
    // Still running: the bubble shows below the note as well.
    assert.deepEqual(shown([...saved, { ...bubble, seenSaved: 0 }]), [sender, 'ling']);
  });
}

test('a placeholder claimed takes the claim time and a run it already has is kept', () => {
  const [bubble] = claimed([placeholder(T)], 'r1', T + 1200);
  assert.equal(bubble.timestampMs, T + 1200);
  assert.deepEqual({ run: bubble.runId, live: bubble.live }, { run: 'r1', live: true });
  const again = claimForRun([bubble], 0, 'r1', T + 9000);
  assert.equal(again[0].timestampMs, T + 1200);
});

test('the person\'s message that began the turn stays above its bubble', () => {
  const user: ChatMessage = { role: 'user', from: 'user', to: 'ling', text: 'hi', timestamp: '', timestampMs: T - 200 };
  const rows = claimed([user, placeholder(T), note('memory-recall', T + 300)], 'r1', T + 900);
  assert.deepEqual(shown(rows), ['user', 'memory-recall', 'ling']);
});
