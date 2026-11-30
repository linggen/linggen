// Settings → People → Open network: what the section says (lib/openLan.mts).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { WORDS } from '../src/lib/openLan.mts';
import { translateFrom } from '../src/lib/i18nMatch.mts';

const ZH: Record<string, string> = new Function(
  readFileSync(new URL('../src/lib/strings-zh.ts', import.meta.url), 'utf8').replace(/^export const ZH[^=]*=/m, 'return '),
)();

test('the section says twenty words in all, each with a Chinese entry', () => {
  const all = Object.values(WORDS);
  assert.ok(all.join(' ').split(/\s+/).length <= 20, `too long: ${all.join(' ')}`);
  for (const text of all) {
    const zh = translateFrom(ZH, text);
    assert.ok(zh && /\p{Script=Han}/u.test(zh), `no Chinese for: ${text}`);
  }
});

// The engine's warning sentence is held by a Rust test (server/open_lan.rs); here
// its Chinese must read as Chinese.
test('the engine warning has a Chinese entry', () => {
  const warning = 'Anyone on this network can use this Linggen. Turn it off with: ling open-lan off';
  assert.ok(/\p{Script=Han}/u.test(translateFrom(ZH, warning) ?? ''));
});
