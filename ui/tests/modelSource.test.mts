// node --test ui/tests/*.test.mts (Node strips the types).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { modelSource } from '../src/lib/modelSource.mts';

test('a Linggen Cloud model reads Linggen Cloud, not the wire it speaks', () => {
  assert.equal(modelSource({ provider: 'openai', provided_by: 'Linggen Cloud' }), 'Linggen Cloud');
});

test('a model of your own reads its provider', () => {
  assert.equal(modelSource({ provider: 'qwen' }), 'qwen');
  assert.equal(modelSource({ provider: 'qwen', provided_by: null }), 'qwen');
});

// The lock: no component prints a model's raw provider as its source again.
test('no screen shows a model\'s raw provider', () => {
  const hits: string[] = [];
  const walk = (dir: string) => {
    for (const f of readdirSync(dir)) {
      const p = join(dir, f);
      if (statSync(p).isDirectory()) { walk(p); continue; }
      if (!/\.(tsx|ts|mts)$/.test(f) || p.includes('generated')) continue;
      readFileSync(p, 'utf8').split('\n').forEach((line, i) => {
        if (/\{m\.provider\}|\$\{m\.provider\}/.test(line)) hits.push(`${p}:${i + 1}`);
      });
    }
  };
  walk(new URL('../src', import.meta.url).pathname);
  assert.deepEqual(hits, []);
});
