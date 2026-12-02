import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { isNewChatCommand, newChatSuggestion } from '../src/lib/newChatCommand.mts';

test('only the standalone command without attachments is intercepted', () => {
  assert.equal(isNewChatCommand('/new'), true);
  assert.equal(isNewChatCommand('  /new\n'), true);
  for (const text of ['/new something', '/newchat', '/New', '@ling /new']) {
    assert.equal(isNewChatCommand(text), false, text);
  }
  assert.equal(isNewChatCommand('/new', ['image']), false);
});

test('the shared suggestion names the command', () => {
  assert.equal(newChatSuggestion.label, '/new');
});

test('command handling only starts a chat through the shared entry', () => {
  const source = readFileSync(new URL('../src/hooks/useChatActions.ts', import.meta.url), 'utf8');
  assert.match(source, /import\s*\{\s*startNewChat\s*\}\s*from\s*['"]\.\.\/lib\/newChat['"]/);
  assert.match(source, /if \(isNewChatCommand\(userMessage, images\)\) \{\s*await startNewChat\(\);\s*return;\s*\}/);
  assert.doesNotMatch(source, /(?:createSession|sessionsApi\.create|\/api\/sessions)/);
});
