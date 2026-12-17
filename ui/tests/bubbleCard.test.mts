import { test } from 'node:test';
import assert from 'node:assert/strict';
import { shownInOpenChat } from '../src/lib/bubbleCard.mts';

test('hides the bubble card when the question belongs to the open chat', () => {
  assert.equal(shownInOpenChat('sess-1', 'sess-1'), true);
});

test('keeps the bubble card for a different chat or when no chat is open', () => {
  assert.equal(shownInOpenChat('sess-1', 'sess-2'), false);
  assert.equal(shownInOpenChat('sess-1', null), false);
  assert.equal(shownInOpenChat('sess-1', undefined), false);
});

test('keeps the bubble card when the question session is unknown or empty', () => {
  assert.equal(shownInOpenChat(null, 'sess-1'), false);
  assert.equal(shownInOpenChat(undefined, 'sess-1'), false);
  assert.equal(shownInOpenChat(null, null), false);
  assert.equal(shownInOpenChat('', ''), false);
});
