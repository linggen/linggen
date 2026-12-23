import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { chatToReopen, isRemembered } from '../src/lib/reopenChat.mts';

const read = (file: string) => readFileSync(new URL(`../src/${file}`, import.meta.url), 'utf8');

// 2026-12-23: a page opened a memory solve, stood on it for three days, and a
// line meant for the chat was typed there.
test('a page comes back to the chat, not to a run it had open', () => {
  const run = { id: 'solve', run: true };
  const day = { id: 'day' };
  const older = { id: 'older' };
  assert.equal(chatToReopen([run, day, older], 'solve')?.id, 'day', 'kept by an older page');
  assert.equal(chatToReopen([run, day, older], 'older')?.id, 'older');
  assert.equal(chatToReopen([run, day], null)?.id, 'day');
  assert.equal(chatToReopen([run], null)?.id, 'solve', 'nothing else to show');
  assert.equal(chatToReopen([], 'x'), undefined);
});

test("a run the person typed in is their chat: the engine's mark is gone", () => {
  assert.equal(isRemembered({ id: 'solve' }), true);
  assert.equal(isRemembered({ id: 'solve', run: true }), false);
  assert.equal(isRemembered(undefined), true, 'a chat just made, not listed yet');
});

test('opening a run keeps the chat to come back to, and the load asks the one rule', () => {
  assert.match(read('lib/selectRun.ts'), /setActiveSessionId\(sessionId, \{ remember: false \}\)/);
  assert.match(read('lib/eventHandlers/pageState.ts'), /chatToReopen\(ps\.all_sessions, /);
  assert.match(read('stores/sessionStore.ts'), /isRemembered\(/);
});

test('a line typed in a mission\'s session is not sent as the mission\'s', () => {
  assert.doesNotMatch(read('hooks/useChatActions.ts'), /mission_id/);
});
