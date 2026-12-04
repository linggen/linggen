// node --test ui/tests/*.test.mts
// How the Memory tab words counts and dates.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { namedRows, rowCount, rowWord, textAndLog, tierLabel, uiLocale } from '../src/components/memory/memoryFormat.mts';

test('the stored core tier is named About you', () => {
  assert.equal(tierLabel('core'), 'About you');
});

test('a count says "1 row", never "1 rows"', () => {
  assert.equal(rowCount(0), '0 rows');
  assert.equal(rowCount(1), '1 row');
  assert.equal(rowCount(2), '2 rows');
});

test('dates follow the page language, and the browser when there is no page', () => {
  assert.equal(uiLocale(), undefined);
  const doc = { documentElement: { lang: 'zh-Hans' } };
  Object.defineProperty(globalThis, 'document', { value: doc, configurable: true });
  assert.equal(uiLocale(), 'zh-CN');
  assert.equal(rowWord('fixed'), '修复');
  assert.equal(rowWord('unknown'), 'unknown');
  doc.documentElement.lang = 'en';
  assert.equal(uiLocale(), undefined);
  assert.equal(rowWord('fixed'), 'fixed');
  delete (globalThis as { document?: unknown }).document;
});

test('a row to check is its own text, its dated lines, and the rows they name', () => {
  const content = 'Alex keeps two hives\nby the river\n[2026-12-04] two or four? one subject with Hq2vX81mPa, comparison open (see a1B2c3D4e5)';
  const { text, log } = textAndLog(content);
  assert.equal(text, 'Alex keeps two hives\nby the river');
  assert.equal(log.length, 1);
  assert.deepEqual(namedRows(log, 'a1B2c3D4e5'), ['Hq2vX81mPa']);
  assert.deepEqual(textAndLog('no doubt here'), { text: 'no doubt here', log: [] });
});
