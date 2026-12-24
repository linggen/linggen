import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { createEchoGate, nearHerWords } from '../../shared/her-echo.js';
import { MadeVoice } from './made-voice.mjs';

const cases = JSON.parse(readFileSync(new URL('./her_echo_cases.json', import.meta.url)));
const her = new MadeVoice(1, 10), him = new MadeVoice(2, 10);

for (const c of cases.gate) test(`whose voice: ${c.name}`, () => {
  const gate = createEchoGate();
  for (let at = 0; at < 9; at += 0.5) gate.plays(her.pcm(at, 0.5), 1000 + at * 1000);
  const ins = [], outs = [];
  for (const { ms, echo, voice, late_ms: lateMs } of c.mic) for (let t = 0; t < ms; t += 100) {
    const now = 2600 + ins.length * 100;
    ins.push(MadeVoice.mic(her, him, now / 1000, { echo, voice, lateMs }));
    outs.push(...gate.next(ins.at(-1), 1000 + now));
    if (ins.length === 5) assert.ok(Math.abs(gate.share() - c.share) < 0.02, `${gate.share()}`);
  }
  outs.push(...gate.end());
  assert.equal(outs.map((p, i) => p === ins[i] ? 'v' : p.every(v => v === 0) ? 's' : '?').join(''), c.goes);
});

test('nearly her words', () => {
  for (const { theirs, hers, near } of cases.near) assert.equal(nearHerWords(theirs, hers), near, theirs);
});
