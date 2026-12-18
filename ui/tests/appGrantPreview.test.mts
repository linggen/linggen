// node --test ui/tests/appGrantPreview.test.mts
// The Roles settings' app allowlist preview: legacy null, empty, explicit IDs, missing IDs, copies.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { previewApps } from '../src/lib/appGrantPreview.mts';

const ALL = ['lingjing', 'dj', 'cfo', 'weather'];

test('legacy null allows every currently eligible app, in the host\'s order', () => {
  assert.deepEqual(previewApps(null, ALL), { allowed: ['lingjing', 'dj', 'cfo', 'weather'], unavailable: [] });
});

test('empty grants allow nothing, and no eligible app is listed as unavailable', () => {
  assert.deepEqual(previewApps([], ALL), { allowed: [], unavailable: [] });
});

test('Guest with exactly lingjing allows only lingjing and never silently broadens', () => {
  assert.deepEqual(previewApps(['lingjing'], ALL), { allowed: ['lingjing'], unavailable: [] });
});

test('a newly installed app is denied by default: not in grants, not in the preview', () => {
  const before = previewApps(['lingjing'], ['lingjing', 'dj']);
  const after = previewApps(['lingjing'], ['lingjing', 'dj', 'lingyu']);
  assert.deepEqual(before, { allowed: ['lingjing'], unavailable: [] });
  assert.deepEqual(after, { allowed: ['lingjing'], unavailable: [] });
  // Legacy null follows eligibility: the new app appears only there.
  assert.deepEqual(previewApps(null, ['lingjing', 'dj', 'lingyu']), {
    allowed: ['lingjing', 'dj', 'lingyu'], unavailable: [],
  });
});

test('explicit IDs absent from eligible appear only in unavailable', () => {
  const out = previewApps(['dj', 'gone', 'lingjing', 'removed'], ALL);
  assert.deepEqual(out.allowed, ['dj', 'lingjing']);
  assert.deepEqual(out.unavailable, ['gone', 'removed']);
});

test('an explicit list of only missing IDs allows nothing and shows them unavailable', () => {
  assert.deepEqual(previewApps(['gone', 'also-gone'], ALL), { allowed: [], unavailable: ['gone', 'also-gone'] });
});

test('duplicates are dropped preserving first input order (grants order for explicit)', () => {
  assert.deepEqual(previewApps(['dj', 'lingjing', 'dj', 'gone', 'lingjing', 'gone'], ALL), {
    allowed: ['dj', 'lingjing'], unavailable: ['gone'],
  });
  assert.deepEqual(previewApps(null, ['dj', 'lingjing', 'dj', 'cfo']), {
    allowed: ['dj', 'lingjing', 'cfo'], unavailable: [],
  });
});

test('matching is exact and case sensitive; no label or preset name is recognized', () => {
  assert.deepEqual(previewApps(['Lingjing', 'LINGJING', 'Dj'], ALL), {
    allowed: [], unavailable: ['Lingjing', 'LINGJING', 'Dj'],
  });
  assert.deepEqual(previewApps(['Guest', 'Family', 'Owner', 'lingjing'], ALL), {
    allowed: ['lingjing'], unavailable: ['Guest', 'Family', 'Owner'],
  });
});

test('inputs are never mutated and results are fresh copies', () => {
  const grants = ['dj', 'gone', 'dj'];
  const eligible = ['lingjing', 'dj', 'dj'];
  const beforeGrants = [...grants];
  const beforeEligible = [...eligible];

  const explicit = previewApps(grants, eligible);
  const legacy = previewApps(null, eligible);

  assert.deepEqual(grants, beforeGrants);
  assert.deepEqual(eligible, beforeEligible);

  explicit.allowed.push('mutated');
  explicit.unavailable.push('mutated');
  assert.notEqual(explicit.allowed, grants);
  assert.notEqual(legacy.allowed, eligible);
  assert.deepEqual(previewApps(grants, eligible), { allowed: ['dj'], unavailable: ['gone'] });
  assert.deepEqual(previewApps(null, eligible), { allowed: ['lingjing', 'dj'], unavailable: [] });

  // Distinct calls return distinct arrays.
  const a = previewApps(null, ALL);
  const b = previewApps(null, ALL);
  assert.notEqual(a.allowed, b.allowed);
});
