import { test } from 'node:test';
import assert from 'node:assert/strict';
import { BOTTOM_PX, followsAfter } from '../src/lib/followBottom.mts';

test('a reader who scrolls up by any means stops the follow', () => {
  // A scrollbar drag or a key press fires no wheel event; only the move counts.
  assert.equal(followsAfter({ following: true, fromTop: 1000, top: 800, fromBottom: 200 }), false);
});

test('a small move up that stays at the bottom keeps following', () => {
  assert.equal(followsAfter({ following: true, fromTop: 1000, top: 990, fromBottom: 10 }), true);
});

test('content shrinking under a reader at the bottom keeps following', () => {
  assert.equal(followsAfter({ following: true, fromTop: 1000, top: 900, fromBottom: 0 }), true);
});

test('scrolling back down to the bottom follows again; part way does not', () => {
  assert.equal(followsAfter({ following: false, fromTop: 800, top: 990, fromBottom: BOTTOM_PX }), true);
  assert.equal(followsAfter({ following: false, fromTop: 800, top: 900, fromBottom: 100 }), false);
});

test('a scroll that does not move keeps the state', () => {
  assert.equal(followsAfter({ following: false, fromTop: 800, top: 800, fromBottom: 0 }), false);
});
