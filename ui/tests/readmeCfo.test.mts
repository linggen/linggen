import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

// CFO hands the model single transactions (skills cfo/scripts/cfo.js `trimForAgent`), so the README says so and never
// "totals only". The app's own words are held by the skills repo (cfo/tests/strings.test.mjs S10).
test('the README says the AI sees transactions, not totals only', () => {
  const cfo = readFileSync(new URL('../../README.md', import.meta.url), 'utf8')
    .split('\n').find((l) => l.startsWith('- **Money · CFO**')) ?? '';
  assert.match(cfo, /transactions it needs \(date, merchant, amount\), with account numbers removed/);
  assert.doesNotMatch(cfo, /redacted totals|never uploads your money data/);
});
