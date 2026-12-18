// node --test ui/tests/*.test.mts (Node strips the types).
// What a session's top bar says about spend: one decision for every runtime.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { translateFrom } from '../src/lib/i18nMatch.mts';
import { compactTokens, dollars, spendView, type SessionSpend } from '../src/lib/spend.mts';
import { loadOutcome } from '../src/lib/sessionLoad.mts';

const zero = { input: 0, output: 0, cache_read: 0, cache_write: 0, prompt: 0 };
const counts = (input: number, output: number, cache_read = 0, cache_write = 0) =>
  ({ input, output, cache_read, cache_write, prompt: input + cache_read + cache_write });
const used = (over: Partial<SessionSpend> = {}): SessionSpend => ({
  models: [],
  tokens: counts(1_200_000, 100_000, 5_000_000, 300_000),
  priced_tokens: zero,
  unpriced_tokens: zero,
  spent: true,
  ...over,
});

test('a priced model shows an estimate, with the tokens behind it on hover', () => {
  const view = spendView({ onChatGpt: false, usage: used({ cost_usd: 4.4 }) });
  assert.equal(view.estimate?.text, '≈ $4.40');
  assert.equal(view.tokens, undefined);
  // in = fresh + cache read + cache write; cached = cache read.
  assert.match(view.estimate!.title, /6\.5M in, 100\.0k out, 5\.0M cached/);
  assert.match(view.estimate!.title, /Your bill may differ/);
});

test('an unpriced model shows tokens and no dollars', () => {
  const view = spendView({ onChatGpt: false, usage: used() });
  assert.equal(view.estimate, undefined);
  assert.equal(view.tokens?.text, '6.5M in · 100.0k out');
  assert.ok(!/\$/.test(view.tokens!.text + view.tokens!.title), 'no amount is invented');
});

test('a partly priced session marks its amount and says what is not in it', () => {
  // The split is the engine's (`spend_of`): the page only words it.
  const view = spendView({
    onChatGpt: false,
    usage: used({ cost_usd: 1, unpriced: ['gem'], priced_tokens: counts(2000, 10), unpriced_tokens: counts(500, 10) }),
  });
  assert.equal(view.estimate?.text, '≈ $1.00+', 'the figure carries a visible mark');
  const title = view.estimate!.title;
  assert.match(title, /Not priced, so not in the amount: gem/);
  // The breakdown tells the priced tokens from the unpriced ones.
  assert.match(title, /priced models: 2\.0k in, 10 out, 0 cached/);
  assert.match(title, /gem \(500 in, 10 out, 0 cached\)/);
  // A fully priced session has no mark.
  assert.equal(spendView({ onChatGpt: false, usage: used({ cost_usd: 1, priced_tokens: counts(2000, 10) }) }).estimate?.text, '≈ $1.00');
});

test('a local model shows its cached share, or that the cache is unknown', () => {
  const local = (input: number, cache_read: number, cache_unknown: number): SessionSpend => used({
    spent: false,
    tokens: zero,
    cost_usd: undefined,
    models: [{
      model: 'qwen4', billing: 'local', calls: 1, unreported: 0,
      input, output: 2, cache_read, cache_write: 0, cache_unknown,
    }],
  });
  // 123 fresh + 41,413 cached = the whole prompt. The bar says both.
  const known = spendView({ onChatGpt: false, usage: local(123, 41_413, 0) });
  assert.equal(known.estimate, undefined);
  assert.equal(known.tokens?.text, '41.5k in · 2 out · 41.4k cached');
  assert.match(known.tokens!.title, /41\.5k in, 2 out, 41\.4k cached/);
  // The daemon omitted the field: not a measured zero.
  const unknown = spendView({ onChatGpt: false, usage: local(41_536, 0, 1) });
  assert.equal(unknown.tokens?.text, '41.5k in · 2 out · cache unknown');
  assert.match(unknown.tokens!.title, /cache unknown/);
  // A cold prompt that reported zero cached stays zero.
  const cold = spendView({ onChatGpt: false, usage: local(21, 0, 0) });
  assert.equal(cold.tokens?.text, '21 in · 2 out · 0 cached');
  // An account model still adds nothing.
  const account = used({
    spent: false,
    tokens: zero,
    models: [{
      model: 'gpt', billing: 'account', calls: 1, unreported: 0,
      input: 9, output: 1, cache_read: 0, cache_write: 0,
    }],
  });
  assert.deepEqual(spendView({ onChatGpt: false, usage: account }), {});
});

test('a ChatGPT-account chat shows its allowance; a session with no spend tokens shows no spend', () => {
  assert.deepEqual(spendView({ onChatGpt: true, usage: null }), { allowance: true });
  assert.deepEqual(spendView({ onChatGpt: false, usage: used({ tokens: zero, spent: false }) }), {});
  assert.deepEqual(spendView({ onChatGpt: false }), {});
});

test('numbers read short', () => {
  assert.equal(compactTokens(38_100_000), '38.1M');
  assert.equal(compactTokens(900), '900');
  assert.equal(dollars(4.4), '4.40');
  assert.equal(dollars(0.0144), '0.014');
});

test('a load that changed only the spend is applied', () => {
  const before = { sessionId: 's', messageCount: 2, spend: 10 };
  assert.equal(loadOutcome({ ...before, spend: 10 }, 's', before), 'unchanged');
  assert.equal(loadOutcome({ ...before, spend: 99 }, 's', before), 'apply');
});

// The string table is a .ts module Node does not load as one; its one table is read as data.
const ZH: Record<string, string> = new Function(
  readFileSync(new URL('../src/lib/strings-zh.ts', import.meta.url), 'utf8').replace(/^export const ZH[^=]*=/m, 'return '),
)();

test('every sentence the bar builds is put into Chinese by the page\'s own matcher, every slot filled', () => {
  const said = [
    spendView({ onChatGpt: false, usage: used({ cost_usd: 4.4, priced_tokens: counts(1000, 10, 3) }) }).estimate!.title,
    spendView({ onChatGpt: false, usage: used({ cost_usd: 1, unpriced: ['gem', 'zed'], priced_tokens: counts(2000, 10, 3), unpriced_tokens: counts(570, 20, 6) }) }).estimate!.title,
    spendView({ onChatGpt: false, usage: used() }).tokens!.title,
    spendView({ onChatGpt: false, usage: used() }).tokens!.text,
    '41.5k in · 2 out · 41.4k cached',
    '41.5k in · 2 out · cache unknown',
    'Tokens used: 41.5k in, 2 out, cache unknown. No price is known for this model, so no cost is shown.',
  ];
  for (const en of said) {
    const zh = translateFrom(ZH, en);
    assert.ok(zh, `no Chinese for: ${en}`);
    assert.ok(!/\{\w+\}/.test(zh!), `an unfilled slot in: ${zh}`);
    assert.ok(/[一-鿿]/.test(zh!), zh);
  }
  // The names and numbers of the English carry over.
  assert.match(translateFrom(ZH, said[1])!, /gem, zed（输入 576，输出 20，缓存命中 6）/);
});
