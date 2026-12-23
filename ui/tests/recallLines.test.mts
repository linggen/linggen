// node --test ui/tests/*.test.mts (Node strips the types).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseRecallText } from '../src/lib/recallLines.mts';

// Memory's own `recall_line` wrote this file (its test holds it there).
const fixture = readFileSync(new URL('./fixtures/recall-line.txt', import.meta.url), 'utf8');

test('the chip reads the lines memory writes', () => {
  const text = `${fixture}\nNote: a recalled row is wrong if …\n\nNext todo: o1VetVisit move the vet visit — take it, or set it waiting if the person must act.`;
  const { rows, trailer } = parseRecallText(text);
  assert.deepEqual(rows.map((r) => [r.type, r.from, r.host, r.date, r.score, r.id, r.content]), [
    ['decision', 'agent', 'claude-code', '2026-12-02', 0.9, 'o1VetVisit', 'move the vet visit'],
    ['fact', 'user', 'unknown', '2026-11-01', 0.8, 'n2AlexBees', 'Alex keeps bees'],
    ['fact', 'user', 'unknown', '2026-11-01', 0.55, 'p3AlexMove', 'Alex moved to Oslo for a job'],
  ]);
  assert.equal(trailer, 'Note: a recalled row is wrong if …\nNext todo: o1VetVisit move the vet visit — take it, or set it waiting if the person must act.');
});
