// node --test ui/tests/cloudPeak.test.mts
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { formatPeakRatio, formatPeakWindowsLocal, isInPeak, type CloudPeak } from '../src/lib/cloudPeak.mts';

test('isInPeak: standard window, inclusive start and exclusive end', () => {
  const peak: CloudPeak = { hours_utc: [[0, 14]], ratio: 2 };
  assert.equal(isInPeak(peak, new Date('2026-12-17T00:00:00Z')), true);
  assert.equal(isInPeak(peak, new Date('2026-12-17T07:30:00Z')), true);
  assert.equal(isInPeak(peak, new Date('2026-12-17T13:59:59Z')), true);
  assert.equal(isInPeak(peak, new Date('2026-12-17T14:00:00Z')), false);
  assert.equal(isInPeak(peak, new Date('2026-12-17T23:59:59Z')), false);
});

test('isInPeak: window crossing midnight', () => {
  const peak: CloudPeak = { hours_utc: [[22, 6]], ratio: 1.5 };
  assert.equal(isInPeak(peak, new Date('2026-12-17T21:59:59Z')), false);
  assert.equal(isInPeak(peak, new Date('2026-12-17T22:00:00Z')), true);
  assert.equal(isInPeak(peak, new Date('2026-12-17T23:30:00Z')), true);
  assert.equal(isInPeak(peak, new Date('2026-12-17T00:00:00Z')), true);
  assert.equal(isInPeak(peak, new Date('2026-12-17T05:59:59Z')), true);
  assert.equal(isInPeak(peak, new Date('2026-12-17T06:00:00Z')), false);
  assert.equal(isInPeak(peak, new Date('2026-12-17T12:00:00Z')), false);
});

test('isInPeak: multiple windows and missing/empty peak field', () => {
  const multi: CloudPeak = { hours_utc: [[2, 4], [18, 20]], ratio: 2 };
  assert.equal(isInPeak(multi, new Date('2026-12-17T03:00:00Z')), true);
  assert.equal(isInPeak(multi, new Date('2026-12-17T10:00:00Z')), false);
  assert.equal(isInPeak(multi, new Date('2026-12-17T19:00:00Z')), true);

  assert.equal(isInPeak(undefined, new Date('2026-12-17T07:00:00Z')), false);
  assert.equal(isInPeak(null, new Date('2026-12-17T07:00:00Z')), false);
  assert.equal(isInPeak({ hours_utc: [], ratio: 2 }, new Date('2026-12-17T07:00:00Z')), false);
  assert.equal(isInPeak({ hours_utc: [[5, 5]], ratio: 2 }, new Date('2026-12-17T05:00:00Z')), false);
});

test('formatPeakWindowsLocal: converts UTC hours to local HH:MM 24h', () => {
  const peak: CloudPeak = { hours_utc: [[0, 14]], ratio: 2 };
  assert.equal(formatPeakWindowsLocal(peak, 240), '20:00–10:00');   // UTC-4 (AST)
  assert.equal(formatPeakWindowsLocal(peak, -480), '08:00–22:00');  // UTC+8 (CST)
  assert.equal(formatPeakWindowsLocal(peak, -330), '05:30–19:30');  // UTC+5:30 (IST)
  assert.equal(formatPeakWindowsLocal(peak, 0), '00:00–14:00');     // UTC
});

test('formatPeakRatio: whole number or 1 decimal', () => {
  assert.equal(formatPeakRatio(2), '2');
  assert.equal(formatPeakRatio(2.0), '2');
  assert.equal(formatPeakRatio(1.5), '1.5');
});
