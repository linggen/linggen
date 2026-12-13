// node --test ui/tests/*.test.mts (Node strips the types).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { nearestLineAbove } from '../src/lib/floatingLine.mts';

test('a list not scrolled names nothing, even a line in the top band', () => {
  assert.equal(nearestLineAbove(0, 100, [{ index: 0, top: 110 }]), -1);
});

test('a scrolled list names the nearest line gone under the band', () => {
  const rows = [{ index: 0, top: -400 }, { index: 2, top: 90 }, { index: 4, top: 600 }];
  assert.equal(nearestLineAbove(500, 100, rows), 2);
});

test('a scrolled list with every line below the band names nothing', () => {
  assert.equal(nearestLineAbove(500, 100, [{ index: 1, top: 300 }]), -1);
});
