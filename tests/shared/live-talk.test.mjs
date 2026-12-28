import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { createLiveTalk } from '../../shared/live-talk.js';
import { TONES } from '../../shared/talk-wait.js';
import '../../shared/channel.js';
import { openStreamingMicrophone } from '../../shared/hold-to-talk.js';
import { rig } from './live-socket-fake.mjs';
import { MadeVoice } from './made-voice.mjs';

const cases = JSON.parse(readFileSync(new URL('../../src/server/live_talk/page_cases.json', import.meta.url)));
const promises = JSON.parse(readFileSync(new URL('../../src/server/live_talk/promise_cases.json', import.meta.url)));
const ok = body => ({ status: 200, body });
const refused = (status, error) => ({ status, body: { error } });
const settle = async () => { for (let i = 0; i < 24; i++) await Promise.resolve(); };
const offer = { default: 'cascade', allowed: ['cascade', 'realtime'] };

function room({ mode = 'cascade', door = () => undefined, page = {}, actualChannel = false, openMic, promiseCheck, realTime = false, sounds = () => [] } = {}) {
  const tones = [];
  const calls = [], polls = [], sockets = [], events = [];
  const timers = new Map();
  let elapsed = 0, seq = 0, id = 0, openedMic = 0, closedMic = 0, consents = 0;
  let liveSeat, mic, quiet, left = 0, from = 0, ducked = false;
  const player = {
    prime() {}, playing: () => player.leftMs() > 0, leftMs: () => realTime ? Math.max(0, left - (elapsed - from)) : left,
    duck(on = true) { ducked = on; },
    tone(pcm) { tones.push([pcm === TONES.wait ? 'wait' : 'failed', elapsed]); },
    playPcm(pcm) { if (realTime) { const ms = pcm.byteLength / 48; left = player.leftMs() + ms; from = elapsed;
      timers.set(++seq, { at: elapsed + left, fn: () => { if (!player.playing()) quiet(); } }); return ms; } left += 3000; return 3000; },
    dropQueue() { player.cut(); },
    cut() { if (left) { left = 0; quiet(); } },
    close() { player.cut(); },
  };
  function post(path, body, budget) {
    const name = path.split('/').at(-1);
    calls.push({ name, body, budget });
    const override = door(name, body);
    if (override) return override;
    switch (name) {
      case 'open': {
        const old = liveSeat;
        liveSeat = `talk-${++id}`;
        if (old) polls.find(poll => poll.body.talk === old)?.take({ events: [], ended: 'opened_again' });
        return ok({ talk: liveSeat, mode: body.mode, ...(body.mode === 'realtime' ? {
          instruction: 'Engine instruction', promise_check: promiseCheck, tools: cases.in_hand.map(name => ({ name })), rows: [{ who: 'person', text: 'Earlier words.' }],
        } : {}) });
      }
      case 'end': return ok({ state: 'ended', reason: 'ended' });
      case 'next': return new Promise(resolve => {
        const poll = { body, take(value) { polls.splice(polls.indexOf(poll), 1); resolve(ok(value)); }, fail() { polls.splice(polls.indexOf(poll), 1); resolve(refused(503, 'restarting')); } };
        polls.push(poll);
      });
      case 'token': return ok({ provider: 'alibaba', role: body.role, ws_url: 'wss://voice.invalid/realtime', token: 'fake' });
      case 'rows': return ok({ kept: body.rows.map(row => row.id) });
      case 'chat': return ok({});
      default: throw new Error(name);
    }
  }
  const controller = createLiveTalk({ sessionId: 's', pageState: () => ({ takes_talk: { ...offer, default: mode }, ...page }),
    consent: () => { consents++; return true; }, onEvent: item => events.push(item),
  }, {
    ...(actualChannel ? {} : { post }), openMic: openMic ?? (async piece => { openedMic++; mic = piece; return { close() { closedMic++; } }; }),
    now: () => elapsed, setTimer(fn, ms) { const key = ++seq; timers.set(key, { at: elapsed + ms, fn }); return key; },
    clearTimer: key => timers.delete(key), sounds, newId: () => `id-${++seq}`,
    makePlayer(onQuiet) { quiet = onQuiet; return player; },
    openSocket(url) {
      const r = rig();
      r.deps.openSocket(url);
      sockets.push(r);
      queueMicrotask(() => {
        if (!r.ws.onopen) return;
        r.ws.open(); r.ws.receive({ type: 'session.created' }); r.ws.receive({ type: 'session.updated' });
      });
      return r.ws;
    },
  });
  return {
    controller, calls, polls, sockets, events, player, tones,
    post, mic: (samples = new Float32Array(1600), late = 0) => mic(samples, late),
    micCounts: () => [openedMic, closedMic, consents], ducked: () => ducked,
    latest: () => sockets.at(-1), hear: () => sockets.findLast(s => s.url.searchParams.get('model')?.includes('asr')),
    speak: () => sockets.findLast(s => s.url.pathname.endsWith('/inference')),
    async time(ms) {
      const target = elapsed + ms;
      while (true) {
        const next = [...timers].filter(([, value]) => value.at <= target).sort((a, b) => a[1].at - b[1].at)[0];
        if (!next) break;
        elapsed = next[1].at;
        timers.delete(next[0]); next[1].fn(); await settle();
      }
      elapsed = target;
    },
    ui(kind, fields = {}) { controller.event({ kind, session_id: 's', run_id: 'run-1', ...fields }); },
    aloud(rows = [{ run_id: 'run-1', aloud: true }]) { controller.updatePage({ takes_talk: offer, agent_runs: rows }); },
    said(text, duration = 2) { this.hear().ws.receive({ type: 'conversation.item.input_audio_transcription.completed', transcript: text, usage: { duration } }); },
    task(name, usage) {
      const socket = this.speak();
      const id = socket.sent.findLast(frame => frame.header.action === 'run-task').header.task_id;
      socket.ws.receive({ header: { event: name, task_id: id }, payload: { usage } });
    },
  };
}
const speech = r => r.speak().sent.filter(f => f.header.action === 'continue-task').map(f => f.payload.input.text.trimEnd());

for (const mode of offer.allowed) test(`opens ${mode} with consent, mic, grants and a standing next`, async () => {
  const r = room({ mode });
  assert.equal((await r.controller.start()).state, 'live');
  assert.equal(r.controller.view().mode, mode);
  assert.deepEqual(r.micCounts(), [1, 0, 1]);
  assert.equal(r.calls[0].body.mode, mode);
  assert.equal(r.polls[0].body.after, 0);
  assert.deepEqual(r.calls.filter(c => c.name === 'token').map(c => c.body.role), mode === 'cascade' ? ['hear', 'speak'] : ['talk']);
  r.mic();
  assert.equal((mode === 'cascade' ? r.hear() : r.latest()).sent.at(-1).type, 'input_audio_buffer.append');
  await r.controller.end();
  assert.deepEqual(r.micCounts(), [1, 1, 1]);
});

test('mute drops microphone frames across a mode switch without closing the mic', async () => {
  const r = room({ mode: 'realtime' });
  await r.controller.start();
  assert.equal(r.controller.toggleMute().muted, true);
  const realtime = r.latest();
  const before = realtime.sent.length;
  r.mic();
  assert.equal(realtime.sent.length, before);
  await r.controller.switchMode('cascade');
  const hear = r.hear();
  const afterSwitch = hear.sent.length;
  r.mic();
  assert.equal(hear.sent.length, afterSwitch);
  assert.equal(r.controller.toggleMute().muted, false);
  r.mic();
  assert.equal(hear.sent.at(-1).type, 'input_audio_buffer.append');
  assert.deepEqual(r.micCounts(), [1, 0, 1]);
  await r.controller.end();
});

test('work status follows an aloud run and its tool', async () => {
  const r = room();
  await r.controller.start();
  assert.equal(r.controller.view().activity, 'listening');
  r.aloud();
  assert.equal(r.controller.view().activity, 'thinking');
  r.ui('content_block', { phase: 'start', data: { block_type: 'tool_use', tool: 'Bash' } });
  assert.equal(r.controller.view().activity, 'working');
  assert.equal(r.controller.view().tool, 'Bash');
  r.ui('turn_complete');
  assert.equal(r.controller.view().activity, 'listening');
  await r.controller.end();
});

test('default engine adapter uses the shared channel request, including long-poll budget', async () => {
  const channel = globalThis.LinggenChannel;
  const r = room({ actualChannel: true });
  const seen = [];
  channel.request = async req => {
    seen.push(req);
    const r2 = await r.post(req.path, JSON.parse(req.body), req.budgetMs);
    return { status: r2.status, content_type: 'application/json', body: JSON.stringify(r2.body) };
  };
  try {
    await r.controller.start();
    r.said('Run the tests.'); await settle();
    assert.equal(seen.find(q => q.path === '/api/live/next').budgetMs, 30_000);
    assert.ok(seen.every(q => q.method === 'POST' && q.contentType === 'application/json'));
    assert.equal(JSON.parse(seen.find(q => q.path === '/api/chat').body).heard, true);
    await r.controller.end();
  } finally { delete channel.request; }
});

test('a cascade connection that drops again soon after it came back ends the talk instead of looping', async () => {
  const r = room(); await r.controller.start();
  const tokens = () => r.calls.filter(c => c.name === 'token').length;
  assert.equal(tokens(), 2);
  r.hear().ws.close(); await settle();
  assert.equal(r.controller.view().state, 'live', 'one drop comes back');
  assert.equal(tokens(), 4);
  await r.time(5_000);
  r.hear().ws.close(); await settle();
  assert.deepEqual([r.controller.view().state, r.controller.view().code], ['ended', 'no_connection']);
  assert.equal(tokens(), 4, 'no new grants for a connection that keeps dropping');
});

test('a connection that held a while comes back again when it drops', async () => {
  const r = room(); await r.controller.start();
  r.hear().ws.close(); await settle();
  await r.time(20_000);
  r.speak().ws.close(); await settle();
  assert.equal(r.controller.view().state, 'live');
  assert.equal(r.calls.filter(c => c.name === 'token').length, 6);
  await r.controller.end();
});

test('cascade holds late-marked text, streams the opening, skips intermediate segments and reads the answer to its end', async () => {
  const r = room(); await r.controller.start();
  r.said('Run the tests.'); await settle();
  assert.deepEqual(r.calls.find(c => c.name === 'chat').body, { project_root: '', message: 'Run the tests.', heard: true, session_id: 's' });
  r.ui('token', { text: 'I will check the tests. ' });
  assert.equal(r.speak().sent.length, 0);
  r.aloud();
  r.task('task-started');
  assert.deepEqual(speech(r), ['I will check the tests.']);
  r.task('task-finished', { characters: 23 });
  const tool = () => r.ui('content_block', { phase: 'start', data: { block_type: 'tool_use' } });
  tool();
  r.ui('token', { text: 'Intermediate text. ' });
  tool();
  r.ui('token', { text: `${'结'.repeat(235)}。\n- 第一项\n- 第二项。To the end.` });
  r.ui('turn_complete');
  r.task('task-started');
  const rest = [`${'结'.repeat(235)}。`, '第一项', '第二项。To the end.'];
  for (let at = 1; at <= rest.length; at++) {
    assert.deepEqual(speech(r).slice(1), rest.slice(0, at));
    r.task('task-finished', { characters: 1 });
    r.task('task-started');
  }
  assert.equal(speech(r).length, 4);
  await r.controller.end();
});

test('cascade ducks, unducks on a listening sound, and cancels only speech on a real interruption', async () => {
  const r = room(); await r.controller.start();
  r.aloud(); r.ui('token', { text: 'Here is my opening. More output is coming. ' });
  r.task('task-started'); r.speak().ws.receive(new ArrayBuffer(4));
  const starts = () => r.hear().ws.receive({ type: 'input_audio_buffer.speech_started' });
  starts(); assert.equal(r.ducked(), true);
  r.said('嗯。'); await settle();
  assert.equal(r.ducked(), false);
  assert.equal(r.player.playing(), true);
  assert.ok(!r.calls.some(c => c.name === 'chat'));
  starts(); r.said('Actually check the logs.'); await settle();
  assert.equal(r.player.playing(), false);
  assert.equal(r.speak().sent.at(-1).payload.input.directive, 'cancel');
  assert.deepEqual(r.calls.filter(c => c.name === 'chat').map(c => c.body), [{ project_root: '', session_id: 's', heard: true,
    message: 'Actually check the logs.', unheard: 'Here is my opening. More output is coming.' }]);
  r.speak().ws.receive(new ArrayBuffer(4)); r.task('task-finished', { characters: 18 });
  // The rest of the part they spoke over is not read.
  r.ui('token', { text: 'Do not read the rest of this part.' });
  assert.equal(r.speak().sent.filter(f => f.header.action === 'run-task').length, 1);
  // Their line joins the run at its next step: its result is read at the end.
  r.ui('content_block', { phase: 'start', data: { block_type: 'tool_use' } });
  r.ui('token', { text: 'The logs show a timeout in the build. I raised it. ' }); r.ui('turn_complete');
  r.task('task-started');
  assert.equal(speech(r).at(-1), 'The logs show a timeout in the build.');
  assert.ok(!speech(r).some(text => text.includes('Do not read')));
  assert.ok(!r.calls.some(c => c.name === 'stop'));
  await r.controller.end();
});

test('a pending card is spoken once at quiet and never answered by the cascade controller', async () => {
  const card = { question_id: 'q', session_id: 's', questions: [{ question: 'May I edit the file?' }] };
  const r = room({ page: { pending_ask_user: [card] } }); await r.controller.start();
  r.hear().ws.receive({ type: 'input_audio_buffer.speech_started' });
  await r.time(620); assert.equal(r.speak().sent.length, 0);
  r.said('Yes.'); await r.time(620);
  r.task('task-started'); r.task('task-finished', { characters: 20 });
  assert.deepEqual(speech(r), ['May I edit the file?']);
  r.controller.updatePage({ takes_talk: offer, pending_ask_user: [card] });
  await r.time(1000);
  assert.deepEqual(speech(r), ['May I edit the file?']);
  assert.ok(!r.calls.some(c => c.name === 'chat' || c.name === 'call'));
  await r.controller.end();
});

test('switches both ways on open, cuts old audio, keeps the mic and never stops the text run', async () => {
  const r = room({ mode: 'realtime' }); await r.controller.start();
  const first = r.latest();
  first.ws.receive({ type: 'response.created' });
  first.ws.receive({ type: 'response.audio_transcript.delta', delta: 'Your changes are saved.' });
  first.ws.receive({ type: 'response.audio.delta', delta: 'AAAAAA==' });
  assert.equal((await r.controller.switchMode('cascade')).state, 'live');
  assert.equal(first.ws.readyState, 3);
  assert.equal(r.player.playing(), false);
  r.aloud(); r.ui('token', { text: 'I will check. ' }); r.task('task-started'); r.speak().ws.receive(new ArrayBuffer(4));
  const cascade = [r.hear(), r.speak()];
  assert.equal((await r.controller.switchMode('realtime')).state, 'live');
  assert.ok(cascade.every(s => s.ws.readyState === 3));
  assert.equal(r.player.playing(), false);
  assert.deepEqual(r.calls.filter(c => c.name === 'open').map(c => c.body.mode), ['realtime', 'cascade', 'realtime']);
  assert.deepEqual(r.micCounts(), [1, 0, 1]);
  assert.ok(!r.calls.some(c => c.name === 'stop'));
  await r.controller.end();
});

test('cascade takes a held last-look reply that races the switch response', async () => {
  let completeOpen;
  const r = room({ mode: 'realtime', door(name, body) {
    if (name === 'open' && body.mode === 'cascade') return new Promise(resolve => { completeOpen = resolve; });
  } });
  await r.controller.start();
  const switching = r.controller.switchMode('cascade'); await settle();
  r.ui('message', { place: ':home', text: 'I saved your notes.', data: { role: 'assistant' } });
  r.ui('turn_complete', { place: ':home' });
  r.aloud();
  completeOpen(ok({ talk: 'cascade-seat', mode: 'cascade' })); await switching;
  r.task('task-started');
  assert.deepEqual(speech(r), ['I saved your notes.']);
  await r.controller.end();
});

test('usage retries freeze per-role sequences, with new deltas on the next sequence and on end', async () => {
  let ends = 0;
  const r = room({ door(name) { if (name === 'end' && !ends++) return refused(503, 'restarting'); } });
  await r.controller.start(); r.said('嗯。', 2); r.aloud(); r.ui('token', { text: 'I will check. ' });
  r.task('task-started'); r.task('task-finished', { characters: 13 });
  await r.time(60_000);
  r.polls[0].take({ events: [] }); await settle();
  const first = [{ role: 'hear', sequence: 0, usage: { seconds: 2 } }, { role: 'speak', sequence: 0, usage: { characters: 13 } }];
  assert.deepEqual(r.polls[0].body.usage, first);
  r.said('嗯。', 5); r.polls[0].fail(); await settle(); await r.time(1500);
  assert.deepEqual(r.polls[0].body.usage, first);
  r.polls[0].take({ events: [] }); await settle();
  const ended = r.controller.end(); await settle(); await r.time(1500); await ended;
  const second = [{ role: 'hear', sequence: 1, usage: { seconds: 3 } }];
  assert.deepEqual(r.calls.filter(c => c.name === 'end').map(c => c.body.usage), [second, second]);
});

test('a refusal during a switch leaves the old seat and mic intact', async () => {
  const r = room({ door(name, body) { if (name === 'open' && body.mode === 'realtime') return refused(cases.refusals.mode_not_here, 'mode_not_here'); } });
  await r.controller.start();
  const view = await r.controller.switchMode('realtime');
  assert.equal(view.code, 'mode_not_here'); assert.equal(view.mode, 'cascade'); assert.equal(view.state, 'live');
  assert.deepEqual(r.micCounts(), [1, 0, 1]);
  await r.controller.end();
});

test('a refused switch restores the old seat after its socket reconnects', async () => {
  let refuseSwitch, restoreGrant, grants = 0;
  const r = room({ mode: 'realtime', door(name, body) {
    if (name === 'open' && body.mode === 'cascade') return new Promise(resolve => { refuseSwitch = resolve; });
    if (name === 'token' && ++grants === 2) return new Promise(resolve => { restoreGrant = resolve; });
  } });
  await r.controller.start();
  const switching = r.controller.switchMode('cascade');
  await settle();
  r.latest().ws.close();
  await settle();
  refuseSwitch(refused(503, 'busy'));
  await switching;
  assert.equal(r.controller.view().state, 'reconnecting');
  restoreGrant(ok({ ws_url: 'wss://voice.invalid/realtime' }));
  await settle();
  assert.equal(r.controller.view().state, 'live');
  assert.equal(r.controller.view().mode, 'realtime');
  await r.controller.end();
});

test('a refused mic ends the talk it opened', async () => {
  const r = room({ openMic: () => Promise.reject(Object.assign(new Error('no'), { name: 'NotAllowedError' })) });
  const view = await r.controller.start();
  assert.equal(view.state, 'idle'); assert.equal(view.code, 'mic_blocked');
  assert.equal(r.calls.filter(c => c.name === 'open').length, 1);
  assert.ok(r.calls.some(c => c.name === 'end'));
});

for (const [code, status] of Object.entries(cases.refusals)) test(`open refusal is state: ${code}`, async () => {
  const r = room({ door: name => name === 'open' ? refused(status, code) : undefined });
  assert.equal((await r.controller.start()).code, code);
  assert.equal(r.sockets.length, 0);
  // The mic opens only once the talk is open (the Mac app's grant waits for one).
  assert.deepEqual(r.micCounts(), [0, 0, 1]);
});

test('grant refusal keeps its code, opens no sockets, and ends the seat', async () => {
  const r = room({ mode: 'realtime', door: name => name === 'token' ? refused(429, 'slow_down') : undefined });
  assert.equal((await r.controller.start()).code, 'slow_down');
  assert.equal(r.sockets.length, 0);
  assert.equal(r.calls.filter(c => c.name === 'end').length, 1);
});

const begins = s => s.ws.receive({ type: 'response.created' });
const finishes = (s, usage) => s.ws.receive({ type: 'response.done', response: { status: 'completed', usage } });
const toolCall = (s, id) => s.ws.receive({ type: 'response.function_call_arguments.done', call_id: id, name: 'memory_search', arguments: '{"query":"fig"}' });
const outputs = s => s.sent.filter(f => f.item?.type === 'function_call_output').map(f => JSON.parse(f.item.output));

for (const fixture of cases.cases) test(`engine page case: ${fixture.name}`, async () => {
  const scriptedCalls = [];
  const r = room({ mode: 'realtime', door(name, body) {
    if (name !== 'call') return;
    const scripted = scriptedCalls.shift();
    assert.equal(body.id, scripted.id);
    assert.deepEqual(body.args, { query: 'fig' });
    return ok(scripted.gets);
  } });
  await r.controller.start();
  const s = r.latest();
  let delivered = 0;
  for (const step of fixture.steps) {
    if (step.page === 'call' && r.controller.view().state !== 'ended') {
      scriptedCalls.push(step);
      const before = outputs(s).length;
      begins(s); toolCall(s, step.id); finishes(s); await settle();
      assert.equal(scriptedCalls.length, 0);
      const last = outputs(s).slice(before);
      assert.equal(last.length, 1);
      assert.equal(last[0].state, step.gets.state);
      assert.equal(last[0].result, step.gets.result);
      if (step.gets.sound) assert.equal(r.controller.view().code, 'sound_here');
      if (r.controller.view().state === 'paused') r.controller.resume();
    } else if (step.page === 'next') {
      const poll = r.polls[0];
      // The replay can repeat an already delivered event even though the
      // client has advanced its cursor (a late replay must not take twice).
      assert.ok(poll.body.after >= step.after);
      poll.take(step.gets); await settle(); await r.time(100);
      for (const item of step.gets.events) if (item.n > delivered) {
        assert.ok(r.events.includes(item)); delivered = item.n;
        if (item.sound) assert.equal(r.controller.view().code, 'sound_here');
      }
      assert.equal(r.events.filter(e => e.n).length, delivered);
      if (step.gets.ended) assert.equal(r.controller.view().code, step.gets.ended);
    }
  }
  await r.controller.end();
});

test('realtime keeps the heard card marker and person line in order, then reconnects with that history', async () => {
  const r = room({ mode: 'realtime' }); await r.controller.start();
  const s = r.latest();
  const line = cases.asks_a_card.line;
  r.polls[0].take({ events: [{ n: 1, kind: 'state', items: [{ id: line.asks, section: 'question', weight: 'tell', text: line.text }] }] });
  await settle(); await r.time(600);
  begins(s);
  s.ws.receive({ type: 'response.audio_transcript.delta', delta: line.text });
  s.ws.receive({ type: 'response.audio.delta', delta: 'AAAAAA==' });
  finishes(s, { input_tokens_details: { audio_tokens: 4 }, output_tokens_details: { text_tokens: 3 } });
  r.player.cut(); await r.time(1000);
  s.ws.receive({ type: 'conversation.item.input_audio_transcription.completed', transcript: 'No.' });
  await settle();
  assert.deepEqual(r.calls.filter(c => c.name === 'rows').flatMap(c => c.body.rows).map(({ id, ...row }) => row), [
    { who: 'ling', asks: line.asks, text: line.text }, { who: 'person', text: 'No.' },
  ]);
  s.ws.close(); await settle();
  assert.equal(r.controller.view().state, 'live');
  const instruction = r.latest().sent[0].session.instructions;
  assert.ok(instruction.includes(line.text) && instruction.includes('Person: No.'));
  assert.deepEqual(r.micCounts(), [1, 0, 1]);
  await r.controller.end();
  assert.deepEqual(r.calls.findLast(c => c.name === 'end').body.usage, [{ role: 'talk', sequence: 0, usage: { text_in: 0, audio_in: 4, text_out: 3, audio_out: 0 } }]);
});

test('repeating the previous answer does not mark a permission card as spoken', async () => {
  const r = room({ mode: 'realtime' }); await r.controller.start();
  const s = r.latest();
  const line = cases.asks_a_card.line;
  const repeat = async () => {
    begins(s);
    s.ws.receive({ type: 'response.audio_transcript.delta', delta: '6加7等于13。' });
    s.ws.receive({ type: 'response.audio.delta', delta: 'AAAAAA==' });
    finishes(s);
    r.player.cut(); await r.time(1000);
  };
  await repeat();
  r.polls[0].take({ events: [{ n: 1, kind: 'state', items: [{ id: line.asks, section: 'question', weight: 'tell', text: line.text }] }] });
  await settle(); await r.time(600);
  await repeat();
  const rows = r.calls.filter(c => c.name === 'rows').flatMap(c => c.body.rows);
  assert.deepEqual(rows.map(row => row.asks), [undefined, undefined]);
  await r.controller.end();
});

test('a card answered aloud before it was asked is asked again, and her next spoken line carries it', async () => {
  const r = room({ mode: 'realtime' }); await r.controller.start();
  const s = r.latest();
  const card = cases.asks_a_card.line.asks, words = 'May I write your notes?';
  const asked = () => s.sent.filter(f => JSON.stringify(f).includes('Ask this aloud')).length;
  const say = async text => {
    begins(s);
    s.ws.receive({ type: 'response.audio_transcript.delta', delta: text });
    s.ws.receive({ type: 'response.audio.delta', delta: 'AAAAAA==' });
    finishes(s);
    r.player.cut(); await r.time(1000);
  };
  const keptLines = () => r.calls.filter(c => c.name === 'rows').flatMap(c => c.body.rows).filter(row => row.who === 'ling').map(({ id, ...row }) => row);
  r.polls[0].take({ events: [{ n: 1, kind: 'state', items: [{ id: card, section: 'question', weight: 'tell', text: words }] }] });
  await settle(); await r.time(600);
  assert.equal(asked(), 1, 'the card is asked once, as its question');
  // Her question note was answered in the engine's marked way once; then she talks of the card
  // in her own words (a reply to something else): unmarked, and nothing asks it again by itself.
  await say(words);
  await say('The card is on the screen, tap it.');
  assert.deepEqual(keptLines().map(row => row.asks), [card, undefined]);
  assert.equal(asked(), 1);
  // The engine refused her answer: it was never asked as marked. The page asks the card again.
  r.polls[0].take({ events: [{ n: 2, kind: 'card_unasked', id: card }] });
  await settle(); await r.time(600);
  assert.equal(asked(), 2, 'the question is queued again');
  await say(words);
  assert.deepEqual(keptLines().map(row => row.asks), [card, undefined, card]);
  await r.controller.end();
});

// Where she leads the talk (an app's live.told: asked) the engine keeps an unasked question quiet: the page follows the weight, a
// question too (talk_view.rs Section::weight decides; a page never does).
test('a question the engine keeps quiet goes in as an aside, never asked aloud', async () => {
  const r = room({ mode: 'realtime' }); await r.controller.start();
  const s = r.latest();
  const asked = () => s.sent.filter(f => JSON.stringify(f).includes('Ask this aloud')).length;
  r.polls[0].take({ events: [{ n: 1, kind: 'state', items: [{ id: 'q9', section: 'question', weight: 'quiet', text: 'asks you to ask them: a break?' }] }] });
  await settle(); await r.time(1500);
  assert.equal(asked(), 0, 'not asked aloud');
  assert.ok(s.sent.some(f => JSON.stringify(f).includes('a break?')), 'it reaches her quietly');
  await r.controller.end();
});

test('a card answered aloud that is closed, unknown or already being asked is not asked again', async () => {
  const r = room({ mode: 'realtime' }); await r.controller.start();
  const s = r.latest();
  const asked = () => s.sent.filter(f => JSON.stringify(f).includes('Ask this aloud')).length;
  r.polls[0].take({ events: [
    { n: 1, kind: 'state', items: [{ id: 'card-a', section: 'question', weight: 'tell', text: 'May I?' }] },
    { n: 2, kind: 'card_closed', id: 'card-a' },
    { n: 3, kind: 'card_unasked', id: 'card-a' },
    { n: 4, kind: 'card_unasked', id: 'card-never' },
  ] });
  await settle(); await r.time(1500);
  assert.equal(asked(), 0, 'closed before it was asked, unknown: nothing to ask');
  await r.controller.end();
});

test('realtime cut resumes a listening sound but keeps only the heard part on interruption', async () => {
  const r = room({ mode: 'realtime' }); await r.controller.start();
  const s = r.latest();
  const frame = (type, fields) => s.ws.receive({ type, ...fields });
  begins(s);
  frame('response.audio_transcript.delta', { delta: 'This is an unheard reply.' });
  frame('response.audio.delta', { delta: Buffer.alloc(144000).toString('base64') });
  finishes(s);
  const cut = text => {
    frame('input_audio_buffer.speech_started');
    assert.equal(r.player.playing(), false);
    frame('input_audio_buffer.committed', { previous_item_id: 'anchor' });
    frame('conversation.item.input_audio_transcription.completed', { transcript: text });
  };
  cut('嗯。');
  assert.equal(r.player.playing(), true);
  begins(s); finishes(s); // discard the service's answer to the listening sound
  cut('Tell me about the next step.'); await settle();
  const note = s.sent.find(f => f.previous_item_id === 'anchor');
  assert.match(note.item.content[0].text, /They did not hear: "This is an unheard reply\."/);
  assert.deepEqual(r.calls.filter(c => c.name === 'rows').flatMap(c => c.body.rows).map(row => row.text), ['Tell me about the next step.']);
  await r.controller.end();
});

for (const reason of cases.ended) test(`next end reason: ${reason}`, async () => {
  const r = room(); await r.controller.start();
  r.polls[0].take({ events: [], ended: reason }); await settle();
  if (reason === 'engine_restart' || reason === 'page_gone') {
    assert.equal(r.controller.view().state, 'live');
    assert.equal(r.calls.filter(c => c.name === 'open').length, 2);
    assert.deepEqual(r.micCounts(), [1, 0, 1]);
  } else {
    assert.equal(r.controller.view().state, 'ended');
    assert.equal(r.controller.view().code, reason);
    assert.deepEqual(r.micCounts(), [1, 1, 1]);
  }
  await r.controller.end();
});

test('realtime watchdog nudges once only when the provider took a turn', async () => {
  const r = room({ mode: 'realtime' }); await r.controller.start();
  const s = r.latest();
  s.ws.receive({ type: 'input_audio_buffer.committed' });
  await r.time(5000);
  assert.equal(s.sent.filter(f => f.type === 'response.create').length, 1);
  await r.time(6000);
  assert.equal(r.controller.view().code, 'no_answer');
  assert.equal(s.sent.filter(f => f.type === 'response.create').length, 1);
  await r.controller.end();
});

const inWords = frame => {
  switch (frame.type) {
    case 'response.create': return frame.response?.modalities?.join() === 'text' ? 'check' : 'reply';
    case 'response.cancel': return 'stop';
    case 'conversation.item.delete': return `forget ${frame.item_id}`;
    case 'conversation.item.create': return frame.item.type === 'function_call_output' ? `answer ${frame.item.call_id}` : `note ${frame.item.content[0].text}`;
    default: return frame.type;
  }
};
const PROMISE = 'Did you promise?';
for (const { name, steps } of promises.cases) test(`a promise with no call: ${name}`, async () => {
  const r = room({ mode: 'realtime', promiseCheck: PROMISE, door: door => door === 'call' ? ok({ state: 'done', result: 'taken a1' }) : undefined });
  await r.controller.start();
  const s = r.latest();
  let sent = s.sent.length, handed = 0;
  const asks = () => r.calls.filter(c => c.name === 'call' && c.body.args.op === 'ask').map(c => c.body.args.what);
  for (const step of steps) {
    if (step.voice) { for (const frame of step.voice) s.ws.receive(frame); await settle(); }
    if (step.wait_ms) await r.time(step.wait_ms);
    if (step.sent) { assert.deepEqual(s.sent.slice(sent).map(inWords), step.sent); sent = s.sent.length; }
    if (step.handed) { assert.deepEqual(asks().slice(handed), step.handed); handed = asks().length; }
  }
  for (const frame of s.sent.filter(f => inWords(f) === 'check')) assert.equal(frame.response.instructions, PROMISE);
  await r.controller.end();
});

const promise = [
  { type: 'input_audio_buffer.committed' }, { type: 'conversation.item.input_audio_transcription.completed', transcript: 'Look it up.' },
  { type: 'response.created', response: { modalities: ['text', 'audio'] } }, { type: 'response.audio_transcript.delta', delta: "I'm checking." }, { type: 'response.done', response: { status: 'completed' } },
];
test('a refused hand-over after the silent check is told to her, so she can take her word back', async () => {
  const r = room({ mode: 'realtime', promiseCheck: PROMISE, door: door => door === 'call' ? ok({ state: 'refused', result: 'no text side' }) : undefined });
  await r.controller.start();
  const s = r.latest();
  for (const frame of promise) s.ws.receive(frame);
  s.ws.receive({ type: 'response.created', response: { modalities: ['text'] } });
  s.ws.receive({ type: 'response.function_call_arguments.done', call_id: 'k', item_id: 'i', name: 'text_side', arguments: '{"op":"ask","what":"it"}' });
  s.ws.receive({ type: 'response.done', response: { status: 'completed' } });
  await settle();
  assert.equal(inWords(s.sent.at(-1)), 'answer k');
  await r.time(3000);
  assert.deepEqual(s.sent.slice(-2).map(inWords), ['note Tool text_side (refused): no text side', 'reply']);
  await r.controller.end();
});

test('a note waits for the silent check, but not for one that never answers', async () => {
  const r = room({ mode: 'realtime', promiseCheck: PROMISE });
  await r.controller.start();
  const s = r.latest();
  for (const frame of promise) s.ws.receive(frame);
  r.polls[0].take({ events: [{ n: 1, kind: 'state', items: [{ id: 'f', section: 'found', weight: 'tell', text: 'It is dry.' }] }] });
  await settle();
  await r.time(4000);
  assert.equal(inWords(s.sent.at(-1)), 'check');
  await r.time(2000);
  assert.deepEqual(s.sent.slice(-2).map(inWords), ['note It is dry.', 'reply']);
  await r.controller.end();
});

test('an engine that sends no check text gets no check', async () => {
  const r = room({ mode: 'realtime' });
  await r.controller.start();
  const s = r.latest(), before = s.sent.length;
  for (const frame of promise) s.ws.receive(frame);
  assert.equal(s.sent.length, before);
  await r.controller.end();
});

test('streaming microphone uses the common worklet and releases tracks', async () => {
  const pieces = [];
  let stopped = 0, closed = 0, lost = 0;
  const track = { stop() { stopped++; } };
  const node = () => ({ connect() {}, disconnect() {} });
  const tap = { ...node(), port: {} };
  const mic = await openStreamingMicrophone((piece, late) => pieces.push([piece, late]), {
    mediaDevices: () => ({ async getUserMedia({ audio }) {
      assert.equal(audio.echoCancellation, true);
      return { getTracks: () => [track] };
    } }),
    newAudioContext: () => ({ sampleRate: 48000, currentTime: 5, async close() { closed++; }, async resume() {}, async ready() {},
      createTap: () => tap, createMediaStreamSource: node }), onLost: () => { lost++; },
  });
  tap.port.onmessage({ data: { block: new Float32Array(2000).fill(0.5), at: 4 } });
  tap.port.onmessage({ data: { block: new Float32Array(7600).fill(0.5), at: 4.25 } }); // the page stood still for 750 ms
  assert.deepEqual(pieces.map(([piece, late]) => [piece.length, piece[0], late]), [[1600, 0.5, 750], [1600, 0.5, 750]]);
  track.onended(); assert.equal(lost, 1);
  mic.close(); mic.close();
  assert.deepEqual([stopped, closed, tap.port.onmessage, track.onended], [1, 1, null, null]);
});

// Her own voice back through the loudspeaker (her-echo.js): the two moments of a phone's log of 2026-12-24, at the page.
const HER_LINE = '山谷里有一座很老的石桥，桥下的水一年四季都不结冰。';
const herVoice = new MadeVoice(1, 10), hisVoice = new MadeVoice(2, 10);
async function overHer(mode) {
  const r = room({ mode, realTime: true });
  await r.controller.start();
  const wire = () => (mode === 'cascade' ? r.hear() : r.latest());
  if (mode === 'cascade') {
    r.aloud();
    r.ui('token', { text: HER_LINE });
    await settle();
    r.task('task-started');
    r.speak().ws.onmessage({ data: herVoice.pcm(0, 9).buffer });
  } else {
    r.latest().ws.receive({ type: 'response.created' });
    r.latest().ws.receive({ type: 'response.audio_transcript.delta', delta: HER_LINE });
    r.latest().ws.receive({ type: 'response.audio.delta', delta: Buffer.from(herVoice.pcm(0, 9)).toString('base64') });
    r.latest().ws.receive({ type: 'response.done', response: { status: 'completed' } });
  }
  assert.equal(r.controller.view().speaking, true);
  let at = 0;
  return { r, sent: () => wire().sent.filter(f => f.type === 'input_audio_buffer.append').map(f => Buffer.from(f.audio, 'base64')),
    async mic(ms, levels) {
      for (let t = 0; t < ms; t += 100) { await r.time(100); at += 0.1; r.mic(MadeVoice.mic(herVoice, hisVoice, at, levels)); }
    },
    async taken(text) {
      for (const type of ['speech_started', 'speech_stopped', 'committed']) wire().ws.receive({ type: `input_audio_buffer.${type}` });
      wire().ws.receive({ type: 'conversation.item.input_audio_transcription.completed', transcript: text });
      await settle();
    },
    lines: () => r.calls.filter(c => c.name === (mode === 'cascade' ? 'chat' : 'rows')).flatMap(c => c.body.rows?.filter(row => row.who === 'person').map(row => row.text) ?? [c.body.message]) };
}
for (const mode of offer.allowed) {
  test(`${mode}: her echo at 0.097 goes to the service as silence, his voice as it is`, async () => {
    const t = await overHer(mode);
    await t.mic(2500);
    await t.mic(1200, { echo: 0.097 });
    await t.mic(400);
    assert.equal(t.sent().length, 41);
    assert.ok(t.sent().slice(25).every(piece => piece.every(v => v === 0)));
    await t.mic(500, { voice: 0.06 });
    assert.equal(t.sent().length, 46);
    assert.ok(t.sent().slice(41).every(piece => piece.some(v => v !== 0)));
    await t.r.controller.end();
  });
  test(`${mode}: her echo written down, misheard, is nobody's turn; the same words from them are`, async () => {
    const t = await overHer(mode);
    await t.mic(1500);
    await t.mic(200, { echo: 0.04 });
    await t.mic(500);
    await t.taken('山古里又一座');
    assert.deepEqual(t.lines(), []);
    assert.equal(t.r.controller.view().speaking, true);
    await t.mic(500, { voice: 0.06 });
    await t.taken('山古里又一座');
    assert.deepEqual(t.lines(), ['山古里又一座']);
    assert.equal(t.r.controller.view().speaking, false);
    await t.r.controller.end();
  });
}
// Hanli 2026-12-28, build 110: the app stood still, the microphone's pieces of that time came at once, and her opening line was his.
for (const mode of offer.allowed) {
  test(`${mode}: the page stands still for a second while she speaks: her echo is still hers`, async () => {
    const t = await overHer(mode);
    await t.mic(2500);
    await t.r.time(1000);
    for (let k = 1; k <= 10; k++) t.r.mic(MadeVoice.mic(herVoice, hisVoice, 2.5 + k / 10, { echo: 0.097 }), (10 - k) * 100);
    await t.r.time(100);
    assert.ok(t.sent().slice(25).every(piece => piece.every(v => v === 0)));
    await t.r.controller.end();
  });
}
test('cascade: a long piece of her line, said while she says it, is her echo though the sound looked like theirs', async () => {
  const t = await overHer('cascade');
  await t.mic(1500);
  await t.mic(500, { voice: 0.06 });
  await t.taken('山古里又一座很老的石桥');
  assert.deepEqual(t.lines(), []);
  assert.equal(t.r.controller.view().speaking, true);
  await t.mic(500, { voice: 0.06 });
  await t.taken('先停一下，明天几点下雨？');
  assert.deepEqual(t.lines(), ['先停一下，明天几点下雨？']);
  await t.r.controller.end();
});
// SHE HANGS UP: the model calls `hang_up`; the page ends the talk after her goodbye, as the button does.
const hangsUp = body => body.name === 'hang_up' ? ok({ state: 'done', result: 'say goodbye' }) : undefined;
async function herGoodbye({ callFirst = true, answer = hangsUp } = {}) {
  const r = room({ mode: 'realtime', realTime: true, door: (name, body) => name === 'call' ? answer(body) : undefined });
  await r.controller.start();
  const s = r.latest();
  const call = () => s.ws.receive({ type: 'response.function_call_arguments.done', call_id: 'h', name: 'hang_up', arguments: '{}' });
  const line = () => {
    s.ws.receive({ type: 'response.audio_transcript.delta', delta: 'Good night.' });
    s.ws.receive({ type: 'response.audio.delta', delta: Buffer.alloc(48 * 2000).toString('base64') }); // two seconds
  };
  theySay(s, 'Good night, Ling.');
  begins(s);
  if (!callFirst) line();
  call(); finishes(s); await settle();
  if (callFirst) { begins(s); line(); finishes(s); await settle(); }
  return { r, s };
}
const theySay = (s, transcript) => {
  s.ws.receive({ type: 'input_audio_buffer.speech_started' });
  s.ws.receive({ type: 'input_audio_buffer.speech_stopped' });
  s.ws.receive({ type: 'input_audio_buffer.committed' });
  s.ws.receive({ type: 'conversation.item.input_audio_transcription.completed', transcript, usage: { duration: 1 } });
};
const over = r => r.controller.view().state === 'ended';

for (const callFirst of [true, false]) test(`realtime: she hangs up once her goodbye was heard (${callFirst ? 'called before' : 'said with'} it)`, async () => {
  const { r, s } = await herGoodbye({ callFirst });
  assert.equal(r.calls.find(c => c.name === 'open').body.hangs_up, true);
  assert.equal(s.sent.filter(f => f.type === 'response.create').length, callFirst ? 1 : 0, 'one goodbye');
  await r.time(1900);
  assert.equal(r.controller.view().state, 'live', 'her goodbye is not cut');
  assert.deepEqual(r.micCounts().slice(0, 2), [1, 0]);
  await r.time(3000);
  assert.ok(over(r));
  assert.equal(r.controller.view().code, 'ended', 'as the button ends it');
  assert.deepEqual(r.micCounts().slice(0, 2), [1, 1], 'the microphone is off');
  assert.equal(r.calls.filter(c => c.name === 'end').length, 1);
  assert.ok(r.calls.some(c => c.name === 'rows' && c.body.rows.some(row => row.who === 'ling' && row.text === 'Good night.')));
});

test('realtime: they speak on over her goodbye, and the talk goes on', async () => {
  const { r, s } = await herGoodbye();
  await r.time(500);
  theySay(s, 'Wait, one more thing.');
  begins(s); finishes(s); await settle();
  await r.time(6000);
  assert.equal(r.controller.view().state, 'live');
  await r.controller.end();
});

test('realtime: while they are speaking she does not hang up', async () => {
  const { r, s } = await herGoodbye();
  await r.time(2100);
  s.ws.receive({ type: 'input_audio_buffer.speech_started' });
  await r.time(6000);
  assert.equal(r.controller.view().state, 'live');
  await r.controller.end();
});

test('realtime: a refused hang_up ends nothing', async () => {
  const { r } = await herGoodbye({ answer: () => ok({ state: 'refused', result: 'no' }) });
  await r.time(8000);
  assert.equal(r.controller.view().state, 'live');
  await r.controller.end();
});

async function goodbyeAtWork() {
  const r = room({ realTime: true });
  await r.controller.start();
  r.said('Good night, Ling.');
  await settle();
  r.aloud();
  r.ui('content_block', { phase: 'start', data: { block_type: 'tool_use', tool: 'hang_up' } });
  r.ui('token', { text: 'Good night. ' });
  await r.time(3000);
  assert.equal(r.controller.view().state, 'live', 'her turn is not over');
  r.ui('turn_complete');
  r.task('task-started');
  r.speak().ws.receive(new Uint8Array(48 * 2000).buffer);
  r.task('task-finished', { characters: 11 });
  return r;
}
test('cascade: she hangs up once her goodbye was heard', async () => {
  const r = await goodbyeAtWork();
  await r.time(1500);
  assert.equal(r.controller.view().state, 'live', 'her goodbye is not cut');
  await r.time(3000);
  assert.ok(over(r));
  assert.deepEqual(r.micCounts().slice(0, 2), [1, 1]);
});
test('cascade: they speak on over her goodbye, and the talk goes on', async () => {
  const r = await goodbyeAtWork();
  await r.time(500);
  r.hear().ws.receive({ type: 'input_audio_buffer.speech_started' });
  await r.time(3000);
  r.said('Wait, one more thing.');
  await settle();
  await r.time(6000);
  assert.equal(r.controller.view().state, 'live');
  await r.controller.end();
});
test('cascade: a helper of hers cannot hang up', async () => {
  const r = room();
  await r.controller.start();
  r.ui('content_block', { phase: 'start', data: { block_type: 'tool_use', tool: 'hang_up', parent_run_id: 'run-0' } });
  await r.time(6000);
  assert.equal(r.controller.view().state, 'live');
  await r.controller.end();
});

test('LOCK: every microphone piece and all of her sound go past the echo gate', () => {
  const source = readFileSync(new URL('../../shared/live-talk.js', import.meta.url), 'utf8');
  assert.equal(source.match(/talk\.mic\(/g).length, 1);
  assert.equal(source.match(/\.append\(/g).length, 1);
  assert.equal(source.match(/echo\.next\(/g).length, 1);
  assert.equal(source.match(/makePlayer\(playerQuiet\)/g).length, 1);
  assert.ok(source.includes('heardBy(makePlayer(playerQuiet))'));
});

// ── A sound while they wait; music (talk-wait.js, talk-music.js) ──
const spoken = r => speech(r).filter(text => /One moment|稍等/.test(text));

test('work: a slow answer is heard as a soft sound, then once in words; none of it is her answer', async () => {
  const r = room(); await r.controller.start();
  r.said('What is the weather?'); await settle(); r.aloud();
  await r.time(1400); assert.deepEqual(r.tones, []);
  await r.time(6500);
  assert.deepEqual(r.tones, [['wait', 1500], ['wait', 4300], ['wait', 7100]]);
  await r.time(200);
  r.task('task-started');
  assert.equal(spoken(r).length, 1);
  r.speak().ws.receive(new ArrayBuffer(4800)); r.task('task-finished');
  r.player.cut(); await settle();
  await r.time(20_000);
  assert.equal(spoken(r).length, 1, 'once an answer');
  const before = r.tones.length;
  r.ui('token', { text: 'It is dry today. ' }); r.ui('turn_complete'); await settle();
  r.task('task-started');
  assert.equal(speech(r).at(-1), 'It is dry today.');
  r.speak().ws.receive(new ArrayBuffer(4800));
  await r.time(3000);
  assert.equal(r.tones.length, before, 'she sounds');
  assert.equal(r.calls.filter(c => c.name === 'rows').length, 0);
  await r.controller.end();
});

test('work: spoken over, the waiting line is not told as something of hers they did not hear', async () => {
  const r = room(); await r.controller.start();
  r.said('What is the weather?'); await settle(); r.aloud();
  await r.time(8100);
  r.task('task-started');
  assert.equal(spoken(r).length, 1);
  r.speak().ws.receive(new ArrayBuffer(4800));
  r.hear().ws.receive({ type: 'input_audio_buffer.speech_started' });
  r.said('And tomorrow?'); await settle();
  assert.equal(r.calls.findLast(c => c.name === 'chat').body.unheard, undefined);
  await r.controller.end();
});

test('work: a line that could not be sent, and one that got no answer, are heard to have failed', async () => {
  const r = room({ door: name => name === 'chat' ? refused(500, 'down') : undefined }); await r.controller.start();
  r.said('What is the weather?'); await settle();
  assert.deepEqual(r.tones.map(t => t[0]), ['failed']);
  await r.time(20_000); assert.equal(r.tones.length, 1);
  await r.controller.end();
  const q = room(); await q.controller.start();
  q.said('What is the weather?'); await settle(); q.aloud(); q.ui('turn_complete'); q.aloud([]);
  await q.time(30_000);
  assert.equal(q.tones.filter(t => t[0] === 'failed').length, 1);
  assert.equal(q.tones.at(-1)[0], 'failed');
  await q.controller.end();
});

test('realtime: only an answer that is late is heard, and one that never comes', async () => {
  const r = room({ mode: 'realtime' }); await r.controller.start();
  const s = r.latest();
  const turn = () => { s.ws.receive({ type: 'input_audio_buffer.speech_started' }); s.ws.receive({ type: 'input_audio_buffer.speech_stopped' }); s.ws.receive({ type: 'input_audio_buffer.committed', item_id: 'i' }); };
  turn(); await r.time(1000);
  assert.deepEqual(r.tones, []);
  await r.time(15_000);
  assert.equal(r.controller.view().code, 'no_answer');
  assert.deepEqual(r.tones.map(t => t[0]), ['wait', 'wait', 'wait', 'wait', 'failed']);
  await r.controller.end();
});

test('realtime: work she handed over is told of rarely, until its look is over', async () => {
  const r = room({ mode: 'realtime', door: name => name === 'call' ? ok({ state: 'done', result: 'taken a1' }) : undefined });
  await r.controller.start();
  const s = r.latest();
  begins(s);
  s.ws.receive({ type: 'response.function_call_arguments.done', call_id: 'c', name: 'text_side', arguments: '{"op":"ask","what":"weather"}' });
  finishes(s); await settle();
  await r.time(13_000);
  const start = r.tones.length;
  r.controller.updatePage({ takes_talk: offer, agent_runs: [{ run_id: 'look', status: 'running' }] });
  await r.time(15_000);
  assert.equal(r.tones.length - start, 2);
  r.controller.updatePage({ takes_talk: offer, agent_runs: [] });
  await r.time(20_000);
  assert.equal(r.tones.length - start, 2);
  await r.controller.end();
});

for (const mode of offer.allowed) test(`${mode}: the talk waits for music she put on, and comes back by itself when it is over`, async () => {
  let on = [];
  const player = {};
  const r = room({ mode, sounds: () => on, door: name => name === 'call' ? ok({ state: 'done', result: 'playing', sound: true }) : undefined });
  await r.controller.start();
  if (mode === 'realtime') {
    const s = r.latest();
    begins(s);
    s.ws.receive({ type: 'response.function_call_arguments.done', call_id: 'c', name: 'dj_play', arguments: '{}' });
    finishes(s); await settle();
    assert.equal(r.controller.view().state, 'paused', 'at her tool\'s word');
  } else {
    r.aloud(); r.ui('content_block', { phase: 'start', data: { block_type: 'tool_use', tool: 'Bash' } });
  }
  on = [player];
  await r.time(3000);
  assert.equal(r.controller.view().state, 'paused');
  const ear = mode === 'realtime' ? r.latest() : r.hear();
  const sent = ear.sent.length;
  r.mic(); assert.equal(ear.sent.length, sent, 'the song is not their voice');
  on = [];
  await r.time(3000);
  assert.equal(r.controller.view().state, 'live');
  assert.equal(r.controller.view().code, null);
  r.mic(); assert.ok(ear.sent.length > sent);
  await r.controller.end();
});
