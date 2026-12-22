// The line that says who the person talks to: said in one place, in both languages, over every chat.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { aiNoteText, SAFETY_URL } from '../src/lib/aiNote.mts';
import { translateFrom } from '../src/lib/i18nMatch.mts';

const ZH: Record<string, string> = new Function(
  readFileSync(new URL('../src/lib/strings-zh.ts', import.meta.url), 'utf8').replace(/^export const ZH[^=]*=/m, 'return '),
)();

const src = new URL('../src/', import.meta.url);
const read = (file: string) => readFileSync(new URL(file, src), 'utf8');

test('it names Yinyue only once she is met, in both languages', () => {
  assert.equal(aiNoteText(true), 'Ling and Yinyue are AI, not people.');
  assert.equal(translateFrom(ZH, aiNoteText(true)), 'Ling 和银月是 AI，不是真人。');
  assert.doesNotMatch(aiNoteText(false), /Yinyue/);
  assert.equal(translateFrom(ZH, aiNoteText(false)), 'Ling 是 AI，不是真人。');
  assert.equal(translateFrom(ZH, 'Safety'), '安全');
});

test('every chat carries it: the one panel they all draw has it, above the thread', () => {
  const panel = read('components/chat/ChatPanel.tsx');
  assert.equal(panel.split('<AiNote />').length, 2);
  assert.ok(panel.indexOf('<AiNote />') < panel.indexOf('ref={chatScrollRef}'));
  assert.match(read('components/settings/AccountSection.tsx'), /<SafetyLink \/>/);
});

test('its words and the address are written once', () => {
  const holds = (readdirSync(src, { recursive: true }) as string[])
    .filter((f) => /\.(tsx?|mts)$/.test(f) && !f.endsWith('strings-zh.ts'))
    .filter((f) => read(f).includes(SAFETY_URL) || /AI, not (people|a person)/.test(read(f)));
  assert.deepEqual(holds, ['lib/aiNote.mts']);
});
