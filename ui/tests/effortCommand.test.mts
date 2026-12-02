import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import { readFileSync } from 'node:fs';
import { parseEffortCommand, resolveEffort } from '../src/lib/effortCommand.mts';

const offered = ['low', 'medium', 'high', 'xhigh'];
test('effort command parses alone and with a level', () => {
  assert.equal(parseEffortCommand('/effort'), '');
  assert.equal(parseEffortCommand(' /effort high '), 'high');
  assert.equal(parseEffortCommand('/effortless'), null);
  assert.equal(parseEffortCommand('/effort', ['image']), null);
});
test('effort accepts engine values and displayed English and Chinese words', () => {
  assert.equal(resolveEffort('medium', offered), 'medium');
  assert.equal(resolveEffort('High effort', offered), 'high');
  assert.equal(resolveEffort('高', offered), 'high');
  assert.equal(resolveEffort('超高', offered), 'xhigh');
  assert.equal(resolveEffort('unknown', offered), null);
  assert.equal(resolveEffort('max', offered), null);
});
test('home card does not guess effort or maintain its own levels', () => {
  const source = readFileSync(new URL('../src/components/ModelsCard.tsx', import.meta.url), 'utf8');
  assert.doesNotMatch(source, /\[\s*['"]low['"]\s*,\s*['"]medium['"]\s*,\s*['"]high['"]/);
  assert.doesNotMatch(source, /supportsReasoningEffort|gpt-\(\\d\+\)|deepseek-reasoner/i);
});
