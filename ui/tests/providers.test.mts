// node --test ui/tests/*.test.mts (Node strips the types).
// What Settings → Models takes from the engine's provider list.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { W, say } from '../src/lib/modelsWords.mts';
import { chatChoices, chatModels, failureLabel, hasProblem, heldDefaults, isChatgpt, ownProviders, readyToUse, offersDownload, pullLine, readTyping, suggestionsAsk, suggestionsFor, type Provider, type ProviderModel } from '../src/lib/providers.mts';

const provider = (over: Partial<Provider>): Provider => ({ id: 'p', label: 'Anthropic', way: 'key', provider: 'anthropic', url: '', connected: true, models: [], used_by: [], ...over });
const model = (id: string, over: Partial<ProviderModel> = {}): ProviderModel => ({ id, model: id, name: id, kind: 'chat', ready: true, builtin: false, ...over });

test('a chat choice is named as the engine names it, ready ones only', () => {
  const p = provider({ models: [model('cloud-1', { name: 'Qwen 3.8 Flash' }), model('own-1'), model('off', { ready: false })] });
  assert.deepEqual(chatChoices([p]).map((c) => [c.id, c.text]), [['cloud-1', 'Qwen 3.8 Flash'], ['own-1', 'own-1']]);
  assert.deepEqual(chatModels(p).map((m) => m.id), ['cloud-1', 'own-1', 'off']);
});

test('a live voice is a reference on its provider, never a default to pick', () => {
  const p = provider({ models: [model('live:alibaba', { model: 'qwen-audio-3.1-realtime-flash', kind: 'live_voice', builtin: true })], used_by: ['live_voice'] });
  assert.deepEqual(chatChoices([p]), []);
});

test('typing suggests the provider\'s own ids that match, hides nothing else, and leaves out what is added', () => {
  const list = [{ id: 'gpt-terra' }, { id: 'tts-1' }, { id: 'text-embedding-3' }, { id: 'claude-x', name: 'Claude Test' }];
  assert.deepEqual(suggestionsFor(list, 'te', []).map((s) => s.id), ['gpt-terra', 'text-embedding-3', 'claude-x']);
  assert.deepEqual(suggestionsFor(list, 'te', ['gpt-terra']).map((s) => s.id), ['text-embedding-3', 'claude-x']);
  assert.deepEqual(suggestionsFor(list, ' ', []), []);
  assert.deepEqual(suggestionsFor(null, 'te', []), [], 'no list: nothing suggested; Enter still adds');
  assert.equal(suggestionsFor(list, 't', [], 2).length, 2);
});

const ds = [{ id: 'deepseek-flash' }, { id: 'deepseek-v4-pro' }, { id: 'deepseek-reasoner-x' }];

test('typing that matches only models already added says so, naming one or two', () => {
  const one = readTyping(ds, 'flash', ['deepseek-flash']);
  assert.deepEqual([one.state, one.shown, one.enterAdds], ['added', [], false]);
  assert.deepEqual(one.state === 'added' && one.names, ['deepseek-flash']);
  const third = readTyping(ds, 'deepseek-', ['deepseek-flash', 'deepseek-v4-pro']);
  assert.equal(third.state, 'suggest', 'a third match not added is still suggested');
  const both = readTyping(ds.slice(0, 2), 'deepseek', ['deepseek-flash', 'deepseek-v4-pro']);
  assert.deepEqual(both.state === 'added' && both.names, ['deepseek-flash', 'deepseek-v4-pro']);
  assert.equal(say(W.alreadyAdded, { models: 'deepseek-flash, deepseek-v4-pro' }), 'Already added: deepseek-flash, deepseek-v4-pro.');
});

test('typing that matches more than two added models counts them', () => {
  const all = readTyping(ds, 'deepseek', ds.map((s) => s.id));
  assert.equal(all.state === 'added' && all.names.length, 3);
  assert.equal(say(W.allMatchesAdded, { n: 3 }), 'All 3 matching models are already added.');
});

test('typing that matches nothing in the list is "none", and Enter adds it as typed', () => {
  const none = readTyping(ds, 'zzz', ['deepseek-flash']);
  assert.deepEqual([none.state, none.enterAdds], ['none', true]);
  assert.equal(readTyping(null, 'zzz', []).enterAdds, true, 'no list: Enter still adds, no "no match" line');
  assert.equal(readTyping(null, 'zzz', []).state, 'idle');
  assert.equal(readTyping(ds, '  ', []).state, 'idle');
});

test('typing with some matches added shows the ones not yet added', () => {
  const mixed = readTyping(ds, 'deepseek', ['deepseek-flash']);
  assert.equal(mixed.state, 'suggest');
  assert.deepEqual(mixed.shown.map((s) => s.id), ['deepseek-v4-pro', 'deepseek-reasoner-x']);
  assert.equal(mixed.enterAdds, true);
});

test('Enter on an id already added adds nothing, with or without the list', () => {
  const withList = readTyping(ds, ' deepseek-flash ', ['deepseek-flash']);
  assert.deepEqual([withList.state, withList.enterAdds], ['added', false]);
  const noList = readTyping(null, 'deepseek-flash', ['deepseek-flash']);
  assert.deepEqual([noList.state, noList.enterAdds], ['added', false]);
  const exactWithOthers = readTyping(ds, 'deepseek-flash', ['deepseek-flash']);
  assert.equal(exactWithOthers.enterAdds, false);
  const extra = readTyping([...ds, { id: 'deepseek-flash-2' }], 'deepseek-flash', ['deepseek-flash']);
  assert.deepEqual([extra.state, extra.enterAdds], ['suggest', false], 'a longer id is offered, but the exact one is not added twice');
});

test('Ollama: only an exact added name says "already added"; a part of a name still may be downloaded', () => {
  const list = [{ id: 'llama3:latest' }, { id: 'llama3:8b' }];
  const part = readTyping(list, 'llama', ['llama3:latest'], true);
  assert.deepEqual(part.shown.map((s) => s.id), ['llama3:8b'], 'the list still suggests as before');
  const exact = readTyping(list, 'llama3:latest', ['llama3:latest'], true);
  assert.deepEqual([exact.state, exact.enterAdds], ['added', false], 'exact name: nothing added twice');
  const partOnly = readTyping([{ id: 'llama3:latest' }], 'lama', ['llama3:latest'], true);
  assert.deepEqual([partOnly.state, partOnly.enterAdds], ['none', true], 'no "already added" for a part of a name');
});

test('the remove confirm names the default and the fallbacks a provider holds', () => {
  const p = provider({ models: [model('a'), model('b')] });
  assert.deepEqual(heldDefaults(p, ['a', 'x', 'b']), { first: true, fallbacks: ['b'] });
  assert.deepEqual(heldDefaults(p, ['x', 'y']), { first: false, fallbacks: [] });
  assert.deepEqual(heldDefaults(p, []), { first: false, fallbacks: [] });
});

test('a route\'s fixed answer has its fixed label, and any other answer a general one', () => {
  assert.equal(failureLabel(409, 'first_default'), W.failFirstDefault);
  assert.equal(failureLabel(400, 'Invalid provider settings.'), W.failNotAccepted);
  assert.equal(failureLabel(403, ''), W.failOwnerOnly);
  assert.equal(failureLabel(500, 'a long raw error with a path /Users/x'), W.failOther);
});

test('a provider has a problem when its key clashes or is set but not working', () => {
  assert.equal(hasProblem(provider({ key: { set: true }, connected: false })), true);
  assert.equal(hasProblem(provider({ key: { set: true, conflict: true } })), true);
  assert.equal(hasProblem(provider({ key: { set: true } })), false);
});

test('only Linggen Cloud stays in the top block; the ChatGPT sign-in is an own provider with ticks', () => {
  const base = { url: '', connected: true, models: [], used_by: [] };
  const cloud = { ...base, id: 'c', label: 'Linggen Cloud', way: 'account', provider: 'openai' } as Provider;
  const chatgpt = { ...base, id: 'g', label: 'ChatGPT 订阅', way: 'subscription', provider: 'chatgpt', chatgpt: true } as Provider;
  const key = { ...base, id: 'k', label: 'DeepSeek', way: 'key', provider: 'deepseek' } as Provider;
  assert.deepEqual(readyToUse([cloud, chatgpt, key]).map((p) => p.id), ['c']);
  assert.deepEqual(ownProviders([cloud, chatgpt, key]).map((p) => p.id), ['g', 'k']);
  assert.equal(isChatgpt(chatgpt), true);
  assert.equal(isChatgpt(key), false);
});

test('a key row says its models are for chat and has no live-voice line; Ollama and ChatGPT carry no such note', async () => {
  const { readFileSync } = await import('node:fs');
  const src = readFileSync(new URL('../src/components/models/KeyRow.tsx', import.meta.url), 'utf8');
  assert.doesNotMatch(src, /live-model|liveModels/);
  assert.match(src, /!isOllama\(p\) && !isChatgpt\(p\) && <p[^>]*chat-models-note[^>]*>\{W\.chatModelsNote\}/);
});

test('the ChatGPT row shows the shared model list and input, with no key field', async () => {
  const { readFileSync } = await import('node:fs');
  const row = readFileSync(new URL('../src/components/models/ChatgptRow.tsx', import.meta.url), 'utf8');
  assert.match(row, /<Models provider=\{p\}/);
  assert.doesNotMatch(row, /KeyField|ModelInput|tickChatgpt/);
  const keys = readFileSync(new URL('../src/components/models/KeyRow.tsx', import.meta.url), 'utf8');
  assert.match(keys, /isChatgpt\(p\)\) && <ModelInput/);
});

test('the list is asked again when the key or the address changes, and not otherwise', () => {
  const p = { id: 'k1', url: 'https://a.example/v1' } as Provider;
  assert.equal(suggestionsAsk(p, 0), suggestionsAsk({ ...p }, 0));
  assert.notEqual(suggestionsAsk(p, 0), suggestionsAsk(p, 1));
  assert.notEqual(suggestionsAsk(p, 0), suggestionsAsk({ ...p, url: 'https://b.example/v1' }, 0));
});

test('Ollama offers a download for a typed name it does not hold; no other provider does', () => {
  const ollama = provider({ way: 'local', provider: 'ollama' });
  const tags = [{ id: 'have:1b' }, { id: 'llama3:latest' }];
  assert.equal(offersDownload(ollama, tags, 'qwen3:8b'), true);
  assert.equal(offersDownload(ollama, tags, 'have:1b'), false);
  assert.equal(offersDownload(ollama, tags, 'llama3'), false);
  assert.equal(offersDownload(ollama, tags, '  '), false);
  assert.equal(offersDownload(ollama, null, 'qwen3:8b'), false, 'Ollama not running: nothing to offer');
  assert.equal(offersDownload(provider({}), tags, 'qwen3:8b'), false);
  assert.equal(pullLine(2_300_000_000, 4_600_000_000), '50% · 2.3 GB / 4.6 GB');
});

test('the download line has its button, progress, cancel and failure, and the ollama.com link opens in the browser', async () => {
  const { readFileSync } = await import('node:fs');
  const src = readFileSync(new URL('../src/components/models/KeyRow.tsx', import.meta.url), 'utf8');
  assert.match(src, /data-testid="not-downloaded"[\s\S]*W\.notOnThisMac[\s\S]*W\.download/);
  assert.match(src, /providersApi\.pullStart\(p\.id/);
  assert.match(src, /providersApi\.pullCancel\(p\.id\)/);
  assert.match(src, /data-testid="download-failed"/);
  assert.match(src, /href="https:\/\/ollama\.com\/library" target="_blank"/);
  assert.match(src, /\{isOllama\(p\) && <Download /);
});
