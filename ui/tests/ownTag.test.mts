import test from 'node:test';
import assert from 'node:assert/strict';
import { ownTag } from '../src/lib/ownTag.mts';

test('before Yinyue is met, no name means no tag; a known name shows either way (Hanli 2026-12-28)', () => {
  assert.equal(ownTag(null, false), null);
  assert.equal(ownTag(null, true), 'Hanli');
  assert.equal(ownTag('Alex', false), 'Alex');
  assert.equal(ownTag('Alex', true), 'Alex');
});
