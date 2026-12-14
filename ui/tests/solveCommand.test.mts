import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { isSolveCommand, solveSuggestion } from '../src/lib/solveCommand.mts';

// Hanli 2026-12-14: 「linggen chat里加一个工具 "/memory:solve" 吧」.
test('only the standalone command without attachments is intercepted', () => {
  assert.equal(isSolveCommand('/memory:solve'), true);
  assert.equal(isSolveCommand('  /memory:solve\n'), true);
  for (const text of ['/memory:solve now', '/solve', '/memory', '@ling /memory:solve']) assert.equal(isSolveCommand(text), false, text);
  assert.equal(isSolveCommand('/memory:solve', ['image']), false);
  assert.equal(solveSuggestion.label, '/memory:solve');
});

test('the command starts the same run the wall button starts, and opens it through the one run opener', () => {
  const actions = readFileSync(new URL('../src/hooks/useChatActions.ts', import.meta.url), 'utf8');
  assert.match(actions, /if \(isSolveCommand\(userMessage, images\)\) \{[\s\S]*?await startSolve\(\);[\s\S]*?selectRun\(run\)/);
  assert.doesNotMatch(actions, /memory-solve\/trigger/, 'the trigger lives in dreamApi alone');
  const opener = readFileSync(new URL('../src/components/memory/OpenRun.tsx', import.meta.url), 'utf8');
  assert.match(readFileSync(new URL('../src/lib/selectRun.ts', import.meta.url), 'utf8'), /export function selectRun/);
  assert.match(opener, /const open = \(\) => \{ selectRun\(sessionId\); navigate\('\/'\); \};/);
  const input = readFileSync(new URL('../src/components/chat/ChatInput.tsx', import.meta.url), 'utf8');
  assert.match(input, /\[restartSuggestion, newChatSuggestion, solveSuggestion, effortSuggestion\]/);
});

test('the wall button opens the run it started, as the command does (Hanli 2026-12-14: 「看不到有session处理中」)', () => {
  const board = readFileSync(new URL('../src/components/memory/MemoryBoard.tsx', import.meta.url), 'utf8');
  assert.match(board, /const session = await startSolve\(\);[\s\S]*?if \(canOpenRun && session\) \{ selectRun\(session\); navigate\('\/'\); return; \}/);
});
