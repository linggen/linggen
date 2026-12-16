import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { translateFrom } from '../src/lib/i18nMatch.mts';
import { FALLBACK_LINE, FALLBACK_STATUS, fallbackLine, fallbackStatus } from '../src/lib/modelFallbackLine.mts';

const ZH: Record<string, string> = new Function(
  readFileSync(new URL('../src/lib/strings-zh.ts', import.meta.url), 'utf8').replace(/^export const ZH[^=]*=/m, 'return '),
)();
const english = () => null;
const chinese = (text: string) => translateFrom(ZH, text);
const facts = {
  preferred_model: 'chatgpt-d9291edcdf',
  actual_model: 'own-953c28c584',
  preferred_name: 'gpt-6.1-terra',
  actual_name: 'deepseek-flash',
  reason: 'rate_limited' as const,
};

test('the line names both models, never their ids', () => {
  assert.equal(fallbackLine(facts, english), 'gpt-6.1-terra is rate-limited; this turn uses deepseek-flash');
  assert.equal(fallbackLine(facts, chinese), 'gpt-6.1-terra 额度用完，这一轮换用 deepseek-flash');
  assert.equal(fallbackStatus(facts, chinese), '改用：deepseek-flash');
  assert.equal(fallbackStatus(facts, english), 'Fallback: deepseek-flash');
});

test('every kind has words in both languages, in 20 words or fewer', () => {
  for (const [kind, template] of Object.entries(FALLBACK_LINE)) {
    assert.ok(ZH[template], `${kind} has no 中文`);
    assert.ok(template.split(/\s+/).length <= 20, kind);
  }
  assert.ok(ZH[FALLBACK_STATUS]);
});

test('an unknown kind reads as unavailable; a missing name falls back to the id', () => {
  const odd = { ...facts, reason: 'from_the_future' as never, preferred_name: '', actual_name: undefined };
  assert.equal(fallbackLine(odd, english), 'chatgpt-d9291edcdf is unavailable; this turn uses own-953c28c584');
});
