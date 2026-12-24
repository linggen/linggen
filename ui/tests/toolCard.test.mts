// node --test ui/tests/*.test.mts (Node strips the types).
// A tool's card in the chat: the same live and after a reload, drawn by its
// kind in one component, opened as an offer's place is, and no app named.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { callsFromRows, savedToolBlocks } from '../src/lib/toolStatus.mts';
import type { ContentBlock } from '../src/types.ts';
import type { ToolCard } from '../src/types/generated/ToolCard.ts';

const card: ToolCard = {
  app: 'ledger', view: '2026-12', title: 'Dec 2026',
  body: { kind: 'figures', groups: [{ name: null, figures: [{ label: 'Spent', amount: '$1', short: false }], bars: [], note: null }] },
};
const src = (path: string) => readFileSync(new URL(`../src/${path}`, import.meta.url), 'utf8');

test('a saved call brings its card back; one without it has none', () => {
  const [with_, without] = savedToolBlocks([{ tool: 'Month', status: 'done', card }, { tool: 'Look', status: 'done' }], 'r');
  assert.deepEqual(with_.card, card);
  assert.equal('card' in without, false);
});

test('a bubble that missed the update takes the card from its saved row, and keeps its own', () => {
  const live: ContentBlock[] = [{ type: 'tool_use', id: 'b1', tool: 'Month', status: 'done' }];
  const saved = savedToolBlocks([{ tool: 'Month', status: 'done', card }], 'r');
  assert.deepEqual(callsFromRows(live, saved)![0].card, card);
  const own = { ...card, title: 'mine' };
  assert.equal(callsFromRows([{ ...live[0], card: own }], saved)![0].card!.title, 'mine');
  assert.equal(callsFromRows(live, savedToolBlocks([{ tool: 'Month', status: 'done' }], 'r'))![0], live[0], 'nothing new: the same block');
});

test('the lock: one component draws a card, and it names no app', () => {
  const files = readdirSync(new URL('../src/', import.meta.url), { recursive: true, encoding: 'utf8' });
  const drawers = files.filter((f) => /\.tsx?$/.test(f) && src(f).includes('<ToolCardView'));
  assert.deepEqual(drawers, ['components/chat/AgentMessage.tsx']);
  const view = src('components/chat/ToolCardView.tsx');
  assert.doesNotMatch(view, /\b(cfo|lingjing|lingyu|dj|shifu|pulse)\b/i);
  assert.doesNotMatch(view, /dangerouslySetInnerHTML|MarkdownContent/, 'data, never HTML');
  assert.match(view, /tapOnPage\(/, 'it opens as an offer does');
});
