// node --test ui/tests/*.test.mts
// The browser extension's "always asks" (browser-extension/src/floor.js), for every way an agent can act.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { floorFor, hardFloorCategory } from '../../browser-extension/src/floor.js';

const plain = { name: '', submits: '', secret: false, writes: false };

test('names, in English by whole words and in Chinese anywhere', () => {
  assert.equal(hardFloorCategory('Post'), 'posting');
  assert.equal(hardFloorCategory('Postpone'), null);
  assert.equal(hardFloorCategory('Two-factor code'), 'security');
  assert.equal(hardFloorCategory('立即购买'), 'payment');
  assert.equal(hardFloorCategory('删除这条'), 'destructive');
  assert.equal(hardFloorCategory('发布'), 'posting');
  assert.equal(hardFloorCategory('搜索'), null);
});

test('a click by point is judged by what stands there', () => {
  assert.equal(floorFor({ op: 'click', found: { ...plain, name: 'Buy now' } }), 'payment');
  assert.equal(floorFor({ op: 'click', found: { ...plain, name: 'Next page' } }), null);
  assert.equal(floorFor({ op: 'click', found: null }), 'unclear');
  // Something laid over the target the agent named: both are heard.
  assert.equal(floorFor({ op: 'click', ref: 'Next', found: { ...plain, name: 'Delete account' } }), 'destructive');
});

test('Enter is judged by the button it presses, and asks where one writes', () => {
  const enter = { op: 'key', keys: 'Enter' };
  assert.equal(floorFor({ ...enter, found: { ...plain, submits: 'Pay 20.00' } }), 'payment');
  assert.equal(floorFor({ ...enter, found: { ...plain, submits: 'Search' } }), null);
  assert.equal(floorFor({ ...enter, found: { ...plain, writes: true } }), 'posting');
  assert.equal(floorFor({ op: 'key', keys: 'Ctrl+Enter', found: { ...plain, writes: true } }), 'posting');
  assert.equal(floorFor({ op: 'key', keys: 'Space', found: { ...plain, name: 'Send' } }), 'posting');
  assert.equal(floorFor({ op: 'key', keys: 'ArrowDown', found: { ...plain, name: 'Send' } }), null);
});

test('typing asks by the field it goes into', () => {
  assert.equal(floorFor({ op: 'type', found: { ...plain, secret: true } }), 'security');
  assert.equal(floorFor({ op: 'click', found: { ...plain, secret: true } }), null);
  assert.equal(floorFor({ op: 'type', found: { ...plain, name: 'Search', submits: 'Buy' } }), null);
  assert.equal(floorFor({ op: 'type', found: null }), 'unclear');
});

test('no way of acting reaches the page with no floor: click, type and key all hand it to the gate', () => {
  const control = readFileSync(new URL('../../browser-extension/src/modules/control.js', import.meta.url), 'utf8');
  for (const op of ['opClick', 'opType', 'opKey']) {
    const body = control.split(`async function ${op}(`)[1].split('\nasync function ')[0];
    assert.match(body, /gateAction\(\{[^}]*floor\b/s, op);
  }
});
