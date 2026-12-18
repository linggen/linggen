import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  BANG_HISTORY_LIMIT,
  bangCompletion,
  readBangHistory,
  rememberBang,
  rememberBangList,
  typingBang,
} from '../src/lib/bangHistory.mts';

const CD = '! cd ~/workspace/linggen';
const LS = '! ls';

test('a sent command is kept, newest first, and a repeat moves to the front', () => {
  assert.deepEqual(rememberBangList([], '  !   '), []);
  assert.deepEqual(rememberBangList([], '!'), []);
  let history = rememberBangList([], `  ${CD}  `);
  history = rememberBangList(history, LS);
  history = rememberBangList(history, CD);
  assert.deepEqual(history, [CD, LS]);
});

test('history stops at the cap', () => {
  let history: string[] = [];
  for (let i = 0; i < BANG_HISTORY_LIMIT + 5; i++) history = rememberBangList(history, `! echo ${i}`);
  assert.equal(history.length, BANG_HISTORY_LIMIT);
  assert.equal(history[0], `! echo ${BANG_HISTORY_LIMIT + 4}`);
});

test('the field is a shell command from the first !', () => {
  assert.equal(typingBang('!'), true);
  assert.equal(typingBang('  ! cd ~/workspace/linggen'), true);
  assert.equal(typingBang(''), false);
  assert.equal(typingBang('hello !'), false);
});

test('typing ! offers the newest command, and a prefix offers the newest match', () => {
  const history = [LS, CD];
  assert.equal(bangCompletion(history, '!'), LS);
  assert.equal(bangCompletion(history, '! c'), CD);
  assert.equal(bangCompletion(history, '! cd ~/workspace/linggen'), undefined);
  assert.equal(bangCompletion(history, 'cd'), undefined);
  assert.equal(bangCompletion(history, '! pwd'), undefined);
});

test('the list survives in the given store and ignores junk', () => {
  const saved = new Map<string, string>();
  const storage = {
    getItem: (key: string) => saved.get(key) ?? null,
    setItem: (key: string, value: string) => { saved.set(key, value); },
  };
  assert.deepEqual(rememberBang(CD, storage), [CD]);
  assert.deepEqual(rememberBang('!', storage), [CD]);
  saved.set('linggen.bangHistory', JSON.stringify([CD, 3, '! ', LS]));
  assert.deepEqual(readBangHistory(storage), [CD, LS]);
  saved.set('linggen.bangHistory', '{');
  assert.deepEqual(readBangHistory(storage), []);
});

test('sending a bang command records it, and the input completes it with Tab or →', () => {
  const actions = readFileSync(new URL('../src/hooks/useChatActions.ts', import.meta.url), 'utf8');
  assert.match(actions, /rememberBang\(trimmed\)/);
  const input = readFileSync(new URL('../src/components/chat/ChatInput.tsx', import.meta.url), 'utf8');
  assert.match(input, /data-testid="bang-hint"/);
  assert.match(input, /data-bash=\{bashMode \? 'true' : undefined\}/);
  assert.match(input, /bg-amber-50/);
  assert.match(input, /bangFull && atEnd && !e\.shiftKey && \(e\.key === 'Tab' \|\| e\.key === 'ArrowRight'\)/);
});
