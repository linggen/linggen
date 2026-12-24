/**
 * An answer's lists show their bullets and numbers. Tailwind's preflight takes
 * every list's marker away, so index.css gives them back to `.markdown-body`,
 * the one body an answer is drawn in: the chat, and the panel inside apps.
 */
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { normalizeMarkdownish } from '../src/components/chat/utils/markdown.mts';

const css = readFileSync(new URL('../src/index.css', import.meta.url), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
/** What the last rule of exactly `selector` sets `prop` to. */
const set = (selector: string, prop: string) =>
  [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
    .filter(([, selectors]) => selectors.split(',').some((s) => s.trim() === selector))
    .map(([, , body]) => new RegExp(`(?:^|;)\\s*${prop}:\\s*([^;]+)`).exec(body)?.[1].trim())
    .filter(Boolean)
    .at(-1);

test('lists in an answer have their markers, at every depth', () => {
  assert.equal(set('.markdown-body ul', 'list-style'), 'disc');
  assert.equal(set('.markdown-body ul ul', 'list-style'), 'circle');
  assert.equal(set('.markdown-body ol', 'list-style'), 'decimal');
  assert.equal(set('.markdown-body li.task-list-item', 'list-style'), 'none');
});

test('an item inside another stays inside it', () => {
  const nested = '- one\n  - inside\n    - deeper\n- two\n\n1. first\n   1. inside\n2. second';
  assert.equal(normalizeMarkdownish(nested), nested);
  assert.equal(normalizeMarkdownish('Steps: 1. first 2. second'), 'Steps:\n1. first\n2. second', 'a run-in list still splits');
});

test('a dash inside a sentence stays a dash', () => {
  for (const said of ['Memory - kept on your Mac.', '- DJ - plays your music\n- CFO - your money']) assert.equal(normalizeMarkdownish(said), said);
  assert.equal(normalizeMarkdownish('Buy: - milk - eggs'), 'Buy:\n- milk\n- eggs');
});

test('the marker has room at the left, where it is not cut off', () => {
  assert.ok(parseFloat(set('.markdown-body ul', 'padding')!.split(' ')[3]) >= 1);
  assert.ok(parseFloat(set('.markdown-body ol', 'padding-left')!) >= 1.5);
});
