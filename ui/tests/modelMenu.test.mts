// node --test ui/tests/modelMenu.test.mts
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { MODEL_SEARCH_THRESHOLD, buildModelMenu } from '../src/lib/modelMenu.mts';
import type { ModelChoice } from '../src/lib/sessionBar.mts';

const choice = (
  value: string,
  name: string,
  over: Partial<ModelChoice> = {},
): ModelChoice => ({
  value,
  name,
  provider: over.provider,
  source: over.source ?? null,
  isDefault: over.isDefault ?? false,
  canMakeDefault: over.canMakeDefault ?? true,
  needsSignIn: over.needsSignIn ?? false,
  peakTag: over.peakTag ?? null,
  picked: over.picked ?? false,
});

const defaultChoice = (name = 'gpt-6.1-terra'): ModelChoice => ({
  value: '',
  name,
  source: null,
  isDefault: false,
  canMakeDefault: false,
  needsSignIn: false,
  peakTag: null,
  picked: true,
});

test('orders provider groups alphabetically and models alphabetically by name within each provider', () => {
  const menu = buildModelMenu([
    defaultChoice('gpt-6.1-terra'),
    choice('o2', 'gpt-5', { provider: 'OpenAI' }),
    choice('a2', 'claude-sonnet', { provider: 'Anthropic' }),
    choice('o1', 'gpt-4o', { provider: 'OpenAI' }),
    choice('a1', 'claude-haiku', { provider: 'Anthropic' }),
    choice('local1', 'llama-3', { provider: '' }),
  ]);

  assert.equal(menu.defaultChoice?.value, '');
  assert.deepEqual(
    menu.groups.map((g) => [g.provider, g.choices.map((c) => c.name)]),
    [
      ['Anthropic', ['claude-haiku', 'claude-sonnet']],
      ['OpenAI', ['gpt-4o', 'gpt-5']],
      ['', ['llama-3']],
    ],
  );
  assert.equal(menu.firstMatch?.value, 'a1');
});

test('default choice stays first and unaffected by search, even when no models match', () => {
  const menu = buildModelMenu(
    [
      defaultChoice('gpt-6.1-terra'),
      choice('a1', 'claude-haiku', { provider: 'Anthropic' }),
    ],
    'nonexistent-query',
  );

  assert.equal(menu.defaultChoice?.value, '');
  assert.equal(menu.defaultChoice?.name, 'gpt-6.1-terra');
  assert.deepEqual(menu.groups, []);
  assert.equal(menu.firstMatch, null);
});

test('search threshold: 10 models has no search box, 11 models shows search box', () => {
  const ten = [
    defaultChoice(),
    ...Array.from({ length: MODEL_SEARCH_THRESHOLD }, (_, i) => choice(`m${i}`, `Model ${i}`, { provider: 'OpenAI' })),
  ];
  const eleven = [
    ...ten,
    choice('m10', 'Model 10', { provider: 'OpenAI' }),
  ];

  assert.equal(buildModelMenu(ten).searchable, false);
  assert.equal(buildModelMenu(eleven).searchable, true);
});

test('filters by name, provider, and id (case-insensitive and Chinese text)', () => {
  const choices: ModelChoice[] = [
    defaultChoice(),
    choice('ds-v4-flash', 'DeepSeek V4.1 Flash', { provider: 'Linggen Cloud', source: 'Linggen Cloud' }),
    choice('claude-opus', 'Claude Opus', { provider: 'Anthropic' }),
    choice('qwen-cn', '通义千问 Max', { provider: '阿里云' }),
  ];

  // By name (case-insensitive)
  const byName = buildModelMenu(choices, 'FLASH');
  assert.deepEqual(byName.groups.map((g) => g.choices.map((c) => c.value)), [['ds-v4-flash']]);
  assert.equal(byName.firstMatch?.value, 'ds-v4-flash');

  // By provider (case-insensitive)
  const byProvider = buildModelMenu(choices, 'anthropic');
  assert.deepEqual(byProvider.groups.map((g) => g.choices.map((c) => c.value)), [['claude-opus']]);

  // By id (case-insensitive)
  const byId = buildModelMenu(choices, 'DS-V4');
  assert.deepEqual(byId.groups.map((g) => g.choices.map((c) => c.value)), [['ds-v4-flash']]);

  // Chinese text (name and provider)
  const byCnName = buildModelMenu(choices, '千问');
  assert.deepEqual(byCnName.groups.map((g) => g.choices.map((c) => c.value)), [['qwen-cn']]);
  const byCnProvider = buildModelMenu(choices, '阿里');
  assert.deepEqual(byCnProvider.groups.map((g) => g.choices.map((c) => c.value)), [['qwen-cn']]);
});
