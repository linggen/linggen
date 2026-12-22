// Settings → Phone: the line while macOS keeps Linggen off the local network (lib/localNetwork.mts).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { localNetworkNotice, LOCAL_NETWORK_BLOCKED, OPEN_SETTINGS } from '../src/lib/localNetwork.mts';

const ZH: Record<string, string> = new Function(
  readFileSync(new URL('../src/lib/strings-zh.ts', import.meta.url), 'utf8').replace(/^export const ZH[^=]*=/m, 'return '),
)();

test('the line shows for a refusal and goes away once allowed', () => {
  assert.equal(localNetworkNotice({ lan_live: true, local_network: 'blocked' }), LOCAL_NETWORK_BLOCKED);
  assert.equal(localNetworkNotice({ lan_live: true, local_network: 'allowed' }), null);
  assert.equal(localNetworkNotice({ lan_live: true, local_network: 'unknown' }), null);
  assert.equal(localNetworkNotice({ lan_live: true }), null);
  assert.equal(localNetworkNotice({ lan_live: false, local_network: 'blocked' }), null);
});

test('one line of 20 words or fewer, with its Chinese', () => {
  const words = LOCAL_NETWORK_BLOCKED.split(/\s+/).filter((w) => /\w/.test(w));
  assert.ok(words.length <= 20, `${words.length} words`);
  for (const line of [LOCAL_NETWORK_BLOCKED, OPEN_SETTINGS]) assert.ok(ZH[line], line);
});
