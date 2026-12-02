// node --test ui/tests/*.test.mts
// The thinking level in force for a conversation: one function; the bar, /effort and the home page agree.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { EFFORT_WORD, effortInForce } from '../src/lib/effortChip.mts';

const sonnet = { effort: ['low', 'medium', 'high', 'xhigh', 'max'], remembered_effort: 'high' };
const noMemory = { effort: ['low', 'medium', 'high'] };

test('the level in force is the conversation\'s own when the model offers it', () => {
  assert.equal(effortInForce(sonnet, 'xhigh'), 'xhigh');
});

test('else the level the engine remembers for the model, else its first', () => {
  assert.equal(effortInForce(sonnet, null), 'high');
  assert.equal(effortInForce(sonnet, undefined), 'high');
  assert.equal(effortInForce(noMemory, null), 'low');
});

test('a kept level the model does not offer is not in force (and not erased: the caller keeps it)', () => {
  assert.equal(effortInForce(noMemory, 'xhigh'), 'low');
  assert.equal(effortInForce(sonnet, 'ultra'), 'high');
});

test('a model that offers none, or no model, has no level', () => {
  for (const model of [{ effort: [] }, {}, { effort: null }, null, undefined]) assert.equal(effortInForce(model, 'high'), null);
});

test('the level in force is decided in this one file', () => {
  const found: string[] = [];
  const walk = (dir: URL) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const at = new URL(entry.name + (entry.isDirectory() ? '/' : ''), dir);
      if (entry.isDirectory()) walk(at);
      else if (/\.(tsx?|mts)$/.test(entry.name) && readFileSync(at, 'utf8').includes('remembered_effort')) found.push(at.pathname.split('/src/')[1]);
    }
  };
  walk(new URL('../src/', import.meta.url));
  // The wire types name the field; `lib/effortChip.mts` is the only code that reads it.
  assert.deepEqual(found.filter((file) => file !== 'types.ts' && !file.startsWith('types/')), ['lib/effortChip.mts']);
});

test('every value has its Chinese word, short', () => {
  const zh: Record<string, string> = new Function(
    readFileSync(new URL('../src/lib/strings-zh.ts', import.meta.url), 'utf8').replace(/^export const ZH[^=]*=/m, 'return '),
  )();
  const said = Object.values(EFFORT_WORD).map((word) => zh[word]);
  assert.deepEqual(said, ['不思考', '低', '中', '高', '超高', '最高', '极限']);
  assert.equal(zh['Thinking'], '思考');
});
