import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { SPOKEN_CHARS, createSpokenStream, createStreamPlayer, spokenPart } from '../../shared/speak-aloud.js';

const cases = JSON.parse(readFileSync(new URL('../../shared/speakable_cases.json', import.meta.url), 'utf8'));
for (const { name, input, spoken } of cases) {
  test(`speakable: ${name}`, () => {
    const part = spokenPart(input);
    assert.equal(part, spoken);
  });
}

test('stream speaks each completed sentence once, not a decimal or partial sentence', () => {
  const stream = createSpokenStream();
  assert.deepEqual(stream.push('It took 3.'), []);
  assert.deepEqual(stream.push('5 seconds.'), []);
  assert.deepEqual(stream.push(' 已完成！第三'), ['It took 3.5 seconds.', '已完成！']);
  assert.deepEqual(stream.push('句。'), ['第三句。']);
  assert.deepEqual(stream.finish(), []);
});

test('stream skips unfinished fences and flushes trailing prose only at finish', () => {
  const stream = createSpokenStream();
  assert.deepEqual(stream.push('```js\nHidden. '), []);
  assert.deepEqual(stream.push('\n```\nVisible result'), []);
  assert.deepEqual(stream.finish(), ['Visible result']);
  assert.deepEqual(stream.finish(), []);
});

test('a flood stops at the end of a sentence, and nothing after it is said', () => {
  const stream = createSpokenStream();
  const line = '甲'.repeat(199) + '。';
  const fit = SPOKEN_CHARS / line.length;
  assert.deepEqual(stream.push(line.repeat(fit) + '乙乙。短。'), Array(fit).fill(line));
  assert.deepEqual(stream.push('短。'), []);
  assert.deepEqual(stream.finish(), []);
  assert.equal(spokenPart(line.repeat(fit) + '乙乙。'), line.repeat(fit));
});

function fakeAudio() {
  const sources = [];
  const contexts = [];
  function newContext() {
    const gain = { gain: { value: 1 }, connect(target) { this.target = target; } };
    const c = {
      currentTime: 1,
      destination: {},
      resume: async () => { c.resumed = true; },
      close: async () => { c.closed = true; },
      createGain: () => gain,
      createBuffer(channels, length, rate) {
        const samples = new Float32Array(length);
        assert.equal(channels, 1);
        return { rate, samples, duration: length / rate, getChannelData: () => samples };
      },
      createBufferSource() {
        const s = {
          connect(target) { this.target = target; }, disconnect() { this.disconnected = true; },
          start(at) { this.at = at; }, stop() { this.stopped = true; },
        };
        sources.push(s);
        return s;
      },
      gain,
    };
    contexts.push(c);
    return c;
  }
  let quiet = 0;
  const player = createStreamPlayer(newContext, () => quiet++);
  return { player, sources, contexts, quiet: () => quiet };
}

test('stream player decodes PCM16LE at 24 kHz and keeps even short pieces gapless', () => {
  const { player, contexts, sources, quiet } = fakeAudio();
  player.prime();
  assert.ok(contexts[0].resumed);
  const pcm = Uint8Array.of(0, 128, 0, 0, 255, 127);
  assert.equal(player.playPcm(pcm.subarray(0)), 3 * 1000 / 24000);
  player.playPcm(btoa(String.fromCharCode(...pcm)));
  const [first, second] = sources;
  assert.equal(first.at, 1.05);
  assert.equal(second.at, first.at + first.buffer.duration);
  assert.equal(first.buffer.rate, 24000);
  assert.deepEqual([...first.buffer.samples], [-1, 0, 32767 / 32768]);
  assert.deepEqual(second.buffer.samples, first.buffer.samples);
  assert.equal(player.playing(), true);
  first.onended();
  assert.equal(quiet(), 0);
  second.onended();
  assert.equal(quiet(), 1);
  assert.equal(player.leftMs(), 0);
});

test('duck preserves the queue; cutting drops it and fresh audio starts from the current clock', () => {
  const { player, contexts, sources, quiet } = fakeAudio();
  player.duck();
  player.play(new Float32Array(24000));
  player.play(new Float32Array(24000));
  const [context] = contexts;
  assert.equal(context.gain.gain.value, 0.2);
  player.duck(false);
  assert.equal(context.gain.gain.value, 1);
  assert.equal(sources[0].target, context.gain);
  assert.equal(player.leftMs(), (3.05 - 1) * 1000);
  player.dropQueue();
  assert.ok(sources.every(s => s.stopped && s.disconnected && !s.onended));
  assert.equal(quiet(), 1);
  assert.equal(player.playing(), false);
  context.currentTime = 2;
  player.play(new Float32Array(100));
  assert.equal(sources[2].at, 2.05);
  player.close();
  assert.ok(context.closed && sources[2].stopped);
});
