import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { createTalkMusic, documentsWithSound } from '../../shared/talk-music.js';
import { createWaitSound, LINE_AFTER_MS, TONES, WAITS, waitWords } from '../../shared/talk-wait.js';

test('the times are the phone\'s (lib/services/live/talk_wait.dart)', () => {
  assert.deepEqual(WAITS, { no: null, answer: { first: 1500, every: 2800 }, work: { first: 6000, every: 8000 } });
  assert.equal(LINE_AFTER_MS, 8000);
});

test('the sounds are short and quiet, and end in silence', () => {
  for (const pcm of Object.values(TONES)) {
    const samples = new Int16Array(pcm.buffer);
    assert.ok(samples.length / 24000 < 0.5);
    const loudest = samples.reduce((most, v) => Math.max(most, Math.abs(v)), 0);
    assert.ok(loudest > 1000 && loudest <= 3277, String(loudest));
    assert.ok(Math.abs(samples[0]) < 50 && Math.abs(samples.at(-1)) < 50);
  }
});

test('the line is in the language they spoke', () => {
  assert.match(waitWords('帮我看看天气'), /稍等/);
  assert.match(waitWords('What is the weather?'), /One moment/);
});

test('nothing sounds once the wait is over, even if nobody said so', () => {
  let kind = WAITS.answer, sounded = 0;
  const due = [];
  const wait = createWaitSound({ waits: () => kind, tone: () => sounded++, line: () => false,
    setTimer: fn => due.push(fn), clearTimer: () => {} });
  wait.look();
  due[0]();
  assert.equal(sounded, 1);
  kind = WAITS.no;
  due.at(-1)();
  assert.equal(sounded, 1);
});

const frame = (els, frames = []) => ({ document: { querySelectorAll: () => els }, frames });
const plays = { paused: false, ended: false, muted: false, volume: 1 };

test('a sound is found in the window\'s frames; a muted or paused one, and another site\'s page, are not', () => {
  const player = frame([plays]);
  const far = { get document() { throw new Error('cross-origin'); }, frames: [] };
  const root = frame([{ ...plays, muted: true }, { ...plays, paused: true }], [far, frame([], [player])]);
  root.top = root;
  assert.deepEqual(documentsWithSound(player.top = root), [player.document]);
});

function hall() {
  let at = 0, on = [];
  const music = createTalkMusic({ sounds: () => on, now: () => at });
  return { music, set: (...docs) => { on = docs; }, look(works = false) { at += 1000; return music.look(works); } };
}

test('an app\'s own sound, there before her tool, is no reason to wait, and does not hold the talk after the music', () => {
  const h = hall(), world = {}, player = {};
  h.set(world); h.music.toolBegins();
  assert.deepEqual([h.look(true), h.look(true), h.look(true)], [false, false, false]);
  h.music.begins();
  h.set(world, player);
  assert.equal(h.look(), true);
  h.set(world);
  assert.deepEqual([h.look(), h.look()], [true, false]);
});

test('the gap between two songs does not open the talk; the person\'s own yes holds until the music is over', () => {
  const h = hall(), player = {};
  h.music.toolBegins(); h.music.begins(); h.set(player); h.look();
  h.set(); assert.equal(h.look(), true);
  h.set(player); assert.equal(h.look(), true);
  h.music.talkOn();
  assert.equal(h.look(), false);
  h.set(); h.look(); h.look();
  h.set(player);
  assert.equal(h.look(), true, 'music put on again in the same page');
});

test('told of a sound the page cannot see, the talk waits for the person', () => {
  const h = hall();
  h.music.begins();
  for (let i = 0; i < 20; i++) assert.equal(h.look(), true);
});

test('LOCK: one place on the page decides each, and nothing else sounds a tone', () => {
  const talk = readFileSync(new URL('../../shared/live-talk.js', import.meta.url), 'utf8');
  assert.equal(talk.match(/createWaitSound\(\{/g).length, 1);
  assert.equal(talk.match(/createTalkMusic\(\{/g).length, 1);
  assert.equal(talk.match(/\?\.tone\(/g).length, 2, 'the wait sound, and failed()');
  assert.equal(talk.match(/\.paused = true/g).length, 1);
  assert.equal(talk.match(/\.paused = false/g).length, 1);
});
