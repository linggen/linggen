// node --test ui/tests/*.test.mts (Node strips the types).
// The gentle sign-in card tells a never-signed-in person from an expired sign-in
// by the engine's own two texts (provider/models/mod.rs).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { linggenAuth } from '../src/lib/authRequired.mts';

test('the engine texts read as signed out and expired', () => {
  const engine = readFileSync(new URL('../../crates/linggen-engine/src/provider/models/mod.rs', import.meta.url), 'utf8');
  const out = engine.match(/"AUTH_REQUIRED: (Not signed in to linggen\.dev[^"]*)"/)?.[1];
  const expired = engine.match(/"AUTH_REQUIRED: (linggen\.dev sign-in expired[^"]*)"/)?.[1];
  assert.ok(out && expired, 'the engine still says both');
  assert.equal(linggenAuth(out!), 'signed_out');
  assert.equal(linggenAuth(expired!), 'expired');
});
