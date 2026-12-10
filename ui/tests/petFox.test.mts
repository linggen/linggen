// The fox form's gestures (src/components/yinyue/petFox.ts): each plays in its
// posture — a seated clip after she sits, a standing one after she gets up —
// and the manifest names only clips that stay in place.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { importTs } from '../scripts/_nodeEnv.mjs';

const THREE = await import('three');
const { FoxBody, LOOP_GESTURE_S } = await importTs('src/components/yinyue/petFox.ts');

/** The model's clips by length (s); tracks are not needed to move her phases. */
const LENGTHS: Record<string, number> = {
  Fox_Idle: 2, Fox_Sit1: 0.5, Fox_Sit2_Idle: 2, Fox_Sit3_StandUp: 0.5, Fox_Sit_Idle_Break: 2,
  Fox_Sit_Yes: 1.2, Fox_Sit_No: 2, Fox_Jump_Pivot_InPlace: 1.2, Fox_Walk_InPlace: 1,
};
const fox = () => {
  const clips = Object.entries(LENGTHS).map(([name, d]) => new THREE.AnimationClip(name, d, []));
  const f = FoxBody.from(new THREE.Object3D(), clips, 0.7);
  f.reset();
  return f;
};
/** Run her `s` seconds in small steps, as frames would. */
const run = (f: { update(dt: number): void }, s: number) => {
  for (let t = 0; t < s; t += 0.05) f.update(0.05);
};

test('a seated gesture while she stands: she sits, plays it, and stays sitting', () => {
  const f = fox();
  const took = f.gesture('Fox_Sit_Yes');
  assert.equal(f.state, 'sitting_down');
  assert.equal(f.clip, 'Fox_Sit1');
  assert.ok(Math.abs(took - 1.7) < 1e-9);
  run(f, 0.6);
  assert.equal(f.state, 'gesture');
  assert.equal(f.clip, 'Fox_Sit_Yes');
  run(f, 1.3);
  assert.equal(f.state, 'sitting');
  assert.equal(f.clip, 'Fox_Sit2_Idle');
});

test('a standing gesture while she sits: she gets up first, then stands after it', () => {
  const f = fox();
  f.gesture('Fox_Sit_No');
  run(f, 3);
  assert.equal(f.state, 'sitting');
  f.gesture('Fox_Jump_Pivot_InPlace');
  assert.equal(f.clip, 'Fox_Sit3_StandUp');
  run(f, 0.6);
  assert.equal(f.clip, 'Fox_Jump_Pivot_InPlace');
  run(f, 1.3);
  assert.equal(f.state, 'standing');
  assert.equal(f.clip, 'Fox_Idle');
});

test('a gesture in her posture plays at once; a looping one runs its time', () => {
  const f = fox();
  assert.equal(f.gesture('Fox_Walk_InPlace', true), LOOP_GESTURE_S);
  assert.equal(f.clip, 'Fox_Walk_InPlace');
  run(f, LOOP_GESTURE_S - 0.2);
  assert.equal(f.clip, 'Fox_Walk_InPlace');
  run(f, 0.4);
  assert.equal(f.state, 'standing');
});

test('a gesture asked while she sits down plays once she is seated', () => {
  const f = fox();
  f.gesture('Fox_Sit_Yes');
  run(f, 0.2);
  f.gesture('Fox_Sit_No'); // the later ask wins
  run(f, 0.4);
  assert.equal(f.clip, 'Fox_Sit_No');
});

test('a clip she does not have is no gesture', () => {
  const f = fox();
  assert.equal(f.gesture('Fox_Fly'), 0);
  assert.equal(f.state, 'standing');
  assert.equal(f.clip, 'Fox_Idle');
});

test("the manifest's fox clips stay in place", () => {
  const manifest = JSON.parse(fs.readFileSync(new URL('../public/anim/actions.json', import.meta.url), 'utf8'));
  // The model's clips that carry root motion: they would walk her out of frame.
  const moving = new Set(['Fox_Jump', 'Fox_Run', 'Fox_Run_Left', 'Fox_Run_Right', 'Fox_Somersault',
    'Fox_Walk', 'Fox_Walk_Back', 'Fox_Walk_Left', 'Fox_Walk_Right']);
  const named = manifest.intents.filter((i: { fox?: string }) => i.fox).map((i: { fox: string }) => i.fox);
  assert.ok(named.length > 0);
  for (const clip of named) {
    assert.match(clip, /^Fox_/);
    assert.ok(!moving.has(clip), `${clip} carries root motion`);
  }
});
