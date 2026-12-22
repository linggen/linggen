// The page is used by anyone: no person's name is written into it. A chat bubble once fell back to the builder's name on a friend's phone.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';

const SRC = new URL('../src/', import.meta.url);
const files = (dir: URL): URL[] => readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
  e.isDirectory() ? files(new URL(`${e.name}/`, dir)) : /\.(ts|tsx|mts)$/.test(e.name) ? [new URL(e.name, dir)] : []);

test("no string of the page holds the builder's name (comments may quote them)", () => {
  const hits = files(SRC).flatMap((f) => readFileSync(f, 'utf8').split('\n')
    .filter((line) => /(['"`])[^'"`]*\bHanli\b[^'"`]*\1/.test(line.replace(/(^|[^:])\/\/.*$/, '$1')) && !/^\s*(\*|\/\*|\{\/\*)/.test(line))
    .map((line) => `${f.pathname.slice(SRC.pathname.length)}: ${line.trim()}`));
  assert.deepEqual(hits, []);
});
