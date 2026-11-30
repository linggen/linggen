// node --test ui/tests/*.test.mts (Node strips the types).
// Linggen Cloud's use is shown as a percentage, never a count; the developer account says it is not metered.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { cloudUsage } from '../src/lib/cloudUsage.mts';

const signedIn = (extra: object) => ({ signed_in: true, entitlement: { usage: undefined, apps: {} }, ...extra });

test('a subscriber reads the percent the site returned', () => {
  const acc = signedIn({ entitlement: { usage: { used: 1, allowance: 10, warn: false, over: false, percent: 23, resets_at: '2026-12-01T00:00:00Z' } }, gate: { entitled: true } });
  assert.deepEqual(cloudUsage(acc as never), { text: 'Used this month: 23%', tone: 'ok', metered: true });
});

test('past 80% is a warning and a spent pool is spent', () => {
  const at = (percent: number, over = false) => signedIn({ entitlement: { usage: { used: 1, allowance: 10, warn: false, over, percent } }, gate: { entitled: true } });
  assert.equal(cloudUsage(at(85) as never)?.tone, 'warn');
  assert.equal(cloudUsage(at(100, true) as never)?.tone, 'spent');
});

test('a trial reads its percent', () => {
  const acc = signedIn({ gate: { entitled: false, trial: { tokens: 0, budget: 1, percent: 40, active: true } } });
  assert.deepEqual(cloudUsage(acc as never), { text: 'Trial used: 40%', tone: 'ok', metered: true });
});

test('the developer account says it is not metered, and signed out says nothing', () => {
  assert.deepEqual(cloudUsage(signedIn({ gate: { developer: true } }) as never), { text: 'Developer account, not metered', tone: 'ok', metered: false });
  assert.equal(cloudUsage({ signed_in: false }), null);
});

test('no token count or price is ever in the line', () => {
  const acc = signedIn({ entitlement: { usage: { used: 1_200_000, allowance: 10_000_000, warn: false, over: false, percent: 12 } }, gate: { entitled: true } });
  assert.doesNotMatch(cloudUsage(acc as never)!.text, /[0-9]M|\$|token/i);
});

// The site's one allowance (`entitlement.cloud`): a plan and a trial read the same way, as a percentage.
const withCloud = (cloud: object, extra: object = {}) => signedIn({ entitlement: { apps: {}, cloud }, ...extra });
const sent = (purse: string, may_spend: boolean, percent: number | null) => ({ purse, may_spend, percent, resets_at: null, trial_lessons_left: null });

test('a trial reads its percent from the one allowance, as a plan does', () => {
  assert.deepEqual(cloudUsage(withCloud(sent('trial', true, 40)) as never), { text: 'Trial used: 40%', tone: 'ok', metered: true });
  assert.deepEqual(cloudUsage(withCloud(sent('plan', true, 23.4)) as never), { text: 'Used this month: 23%', tone: 'ok', metered: true });
  assert.equal(cloudUsage(withCloud(sent('trial', true, 85)) as never)?.tone, 'warn');
});

test('an allowance that may not be spent is spent, with or without a figure', () => {
  assert.equal(cloudUsage(withCloud(sent('trial', false, 100)) as never)?.tone, 'spent');
  assert.deepEqual(cloudUsage(withCloud(sent('plan', false, null)) as never), { text: 'Used this month: 100%', tone: 'spent', metered: true });
});

test('the developer purse is not metered and no purse says nothing', () => {
  assert.deepEqual(cloudUsage(withCloud(sent('developer', true, null)) as never), { text: 'Developer account, not metered', tone: 'ok', metered: false });
  assert.equal(cloudUsage(withCloud(sent('none', false, null)) as never), null);
});

test('with no figure and nothing spent the older fields still read; a cloud with no may_spend is no cloud', () => {
  const acc = signedIn({ entitlement: { cloud: sent('trial', true, null) }, gate: { entitled: false, trial: { tokens: 0, budget: 1, percent: 40, active: true } } });
  assert.deepEqual(cloudUsage(acc as never), { text: 'Trial used: 40%', tone: 'ok', metered: true });
  const odd = signedIn({ entitlement: { cloud: { purse: 'trial' } }, gate: { entitled: false, trial: { tokens: 0, budget: 1, percent: 10, active: true } } });
  assert.equal(cloudUsage(odd as never)?.text, 'Trial used: 10%');
});

test('no token count, price or lesson count is in a trial line either', () => {
  const line = cloudUsage(withCloud({ ...sent('trial', true, 12), trial_lessons_left: 1 }) as never)!.text;
  assert.doesNotMatch(line, /[0-9]M|\$|token|lesson/i);
});
