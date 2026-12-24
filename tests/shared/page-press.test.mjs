// A page's buttons Ling may press (shared/page-press.js), against a made-up engine door.
// Run: node --test tests/shared/*.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync, mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

// It imports '/shared/channel.js' by its served path; point it at the file.
const shared = new URL('../../shared/', import.meta.url);
const file = join(mkdtempSync(join(tmpdir(), 'page-press-')), 'page-press.mjs');
writeFileSync(file, readFileSync(new URL('page-press.js', shared), 'utf8')
  .replace("import '/shared/channel.js'", `import '${new URL('channel.js', shared).href}'`));
const { standForPresses } = await import(pathToFileURL(file).href);

const settle = async () => { for (let i = 0; i < 20; i++) await new Promise(done => setImmediate(done)); };
const reply = (status, body) => ({ ok: status < 300, status, json: async () => body });

/** The engine's door: `give(press)` hands a press to the newest request. */
function door({ launcher = false } = {}) {
  const at = { asks: [], answers: [], launches: [], pauses: [], front: null, status: null };
  const waiting = [];
  at.give = press => waiting.pop()(reply(200, { press }));
  at.empty = () => waiting.shift()(reply(200, { press: null }));
  at.env = {
    page: 'page-1',
    inFront: () => true,
    inLauncher: () => launcher,
    onFront: fn => { at.front = fn; return () => { at.front = null; }; },
    pause: async ms => { at.pauses.push(ms); },
    fetch: (url, init) => {
      const body = JSON.parse(init.body);
      if (url === '/api/apps/launch') { at.launches.push(body); return Promise.resolve(reply(200, {})); }
      if (url.endsWith('/answer')) { at.answers.push(body); return Promise.resolve(reply(200, { heard: true })); }
      at.asks.push({ url, body });
      if (at.status) { const s = at.status; at.status = null; return s === 'away' ? Promise.reject(new Error('gone')) : Promise.resolve(reply(s, {})); }
      return new Promise(done => waiting.push(done));
    },
  };
  return at;
}

test('a press does what the button does, and the page\'s word goes back; the page stands again meanwhile', async () => {
  const at = door();
  let finish;
  const stop = standForPresses('jukebox', { play: args => new Promise(done => { finish = () => done({ done: true, said: 'Playing ' + args.what }); }) }, at.env);
  await settle();
  assert.deepEqual(at.asks, [{ url: '/api/apps/jukebox/presses', body: { page: 'page-1', front: true } }]);
  at.give({ id: 'p1', button: 'play', args: { what: 'a song' } });
  await settle();
  assert.equal(at.asks.length, 2, 'it stands again');
  assert.deepEqual(at.answers, [], 'nothing is said before it is done');
  finish();
  await settle();
  assert.deepEqual(at.answers, [{ id: 'p1', done: true, said: 'Playing a song' }]);
  assert.deepEqual(at.launches, []);
  stop();
});

test('a button that is not there, one that fails, and one that says nothing of done are never done', async () => {
  const at = door();
  const stop = standForPresses('jukebox', { play: async () => { throw new Error('no sound'); }, next: async () => ({ said: 'maybe' }) }, at.env);
  for (const button of ['toString', 'play', 'next']) {
    await settle();
    at.give({ id: button, button, args: null });
  }
  await settle();
  assert.deepEqual(at.answers.map(a => a.done), [false, false, false]);
  assert.match(at.answers[0].said, /no such button/);
  assert.match(at.answers[1].said, /no sound/);
  stop();
});

test('coming to the page takes the place in front with a new request; the older one goes no further', async () => {
  const at = door();
  const stop = standForPresses('jukebox', {}, at.env);
  await settle();
  at.front();
  await settle();
  assert.equal(at.asks.length, 2);
  at.empty(); // the engine sent the older one away
  await settle();
  assert.equal(at.asks.length, 2, 'one request stands');
  stop();
});

test('inside the desktop app the tab is brought to the front first', async () => {
  const at = door({ launcher: true });
  const stop = standForPresses('jukebox', { play: async () => ({ done: true, said: 'ok' }) }, at.env);
  await settle();
  at.give({ id: 'p1', button: 'play', args: {} });
  await settle();
  assert.deepEqual(at.launches, [{ skill: 'jukebox' }]);
  assert.equal(at.answers.length, 1);
  stop();
});

test('an engine that is away is asked again; one that says no is not', async () => {
  const at = door();
  at.status = 'away';
  const stop = standForPresses('jukebox', {}, at.env);
  await settle();
  assert.deepEqual([at.pauses, at.asks.length], [[3000], 2]);
  stop();
  for (const status of [403, 404]) {
    const no = door();
    no.status = status;
    standForPresses('jukebox', {}, no.env);
    await settle();
    no.front();
    await settle();
    assert.equal(no.asks.length, 1, String(status));
  }
});
