import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';

const bridge = readFileSync(new URL('../../shared/chat-bridge.js', import.meta.url), 'utf8');
const part = bridge.slice(bridge.indexOf('// All cover sources meet here:'), bridge.indexOf('// ── Presence beat'))
  .replaceAll('export function ', 'function ');

test('cover sources combine, report initial state and trust only the parent', () => {
  const listeners = new Map<string, Function>();
  const parent = { postMessage() {} };
  const window = { parent, location: { origin: 'https://example.test' }, addEventListener: (n: string, fn: Function) => listeners.set(n, fn) };
  runInNewContext(part, { window, mount() {}, openModels() {} });
  const api = (window as any).LinggenUI;
  const seen: boolean[] = [];
  const off = api.onCover((v: boolean) => seen.push(v));
  api.setCover('sheet', true);
  listeners.get('message')!({ source: parent, origin: 'https://example.test', data: { type: 'linggen-page-cover', covered: true } });
  api.setCover('sheet', false);
  assert.equal(api.isCovered(), true);
  listeners.get('message')!({ source: {}, origin: 'https://example.test', data: { type: 'linggen-page-cover', covered: false } });
  assert.equal(api.isCovered(), true);
  listeners.get('message')!({ source: parent, origin: 'https://example.test', data: { type: 'linggen-page-cover', covered: false } });
  assert.deepEqual(seen, [false, true, false]);
  off();
  api.setCover('sheet', true);
  assert.deepEqual(seen, [false, true, false]);
});
