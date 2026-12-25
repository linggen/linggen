// node --test ui/tests/*.test.mts (Node strips the types).
// An app is called what its SKILL.md declares for the page's language; the
// page holds no name of its own (doc/skill-spec.md § App skills).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { appLabel, launcherApps } from '../src/apps/appLabel.mts';
import { placeName } from '../src/lib/dayFold.mts';

const dice = { name: 'dice', app: { launcher: 'web', title: 'Dice', titles: { 'zh-Hans': '骰子' } } };

test('the declared name for the language, else the title, else the skill name', () => {
  assert.equal(appLabel(dice, 'zh-Hans'), '骰子');
  assert.equal(appLabel(dice, 'en'), 'Dice');
  assert.equal(appLabel({ name: 'dj', app: { title: 'DJ' } }, 'zh-Hans'), 'DJ');
  assert.equal(appLabel({ name: 'plain' }, 'zh-Hans'), 'plain');
});

test("the page's own language decides, in every list and fold", () => {
  assert.equal(appLabel(dice), 'Dice');
  (globalThis as { document?: unknown }).document = { documentElement: { lang: 'zh-Hans' } };
  try {
    assert.deepEqual(launcherApps([dice]).map((a) => appLabel(a)), ['骰子']);
    assert.equal(placeName('dice', [dice]), '骰子');
  } finally {
    delete (globalThis as { document?: unknown }).document;
  }
});

test('one place reads the declared names', () => {
  const src = new URL('../src/', import.meta.url);
  const readers = (readdirSync(src, { recursive: true }) as string[])
    .filter((f) => /\.(ts|tsx|mts)$/.test(f) && /app\??\.titles?\b/.test(readFileSync(new URL(f, src), 'utf8')));
  assert.deepEqual(readers, ['apps/appLabel.mts']);
});
