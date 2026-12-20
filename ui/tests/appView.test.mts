import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { VIEW_MESSAGE, viewLanding, viewMessage } from '../src/lib/appView.mts';

test('a view reaches a page that is up by message, and loads one that is not', () => {
  assert.equal(viewLanding(false, 'lingtian'), 'load');
  // The repeat launch of the same view: the open frame is told, not reloaded.
  assert.equal(viewLanding(true, 'lingtian'), 'tell');
  assert.equal(viewLanding(true, undefined), 'none');
  assert.equal(viewLanding(false, undefined), 'none');
  assert.deepEqual(viewMessage('lingtian'), { type: 'linggen:view', view: 'lingtian' });
  assert.equal(VIEW_MESSAGE, 'linggen:view');
});

test('the tabs decide a view through the one rule, and a frame that is up keeps its address', () => {
  const tabs = readFileSync(new URL('../src/apps/AppTabs.tsx', import.meta.url), 'utf8');
  assert.match(tabs, /viewLanding\(/);
  // `views` (the frame's `?view=`) changes only for a frame not up yet.
  const sets = [...tabs.matchAll(/setViews\(/g)].length;
  assert.equal(sets, 1, 'one place sets a frame\'s first view');
  assert.match(tabs, /landing === 'load'\) setViews/);
});
