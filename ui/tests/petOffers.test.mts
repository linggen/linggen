import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { needsConfirm, offerRequest, outcomeOf, stripOfferMarkers } from '../src/lib/petOffers.mts';

const scan = { label: 'Look what is big', kind: 'tool', skill: 'apple-shifu', tool: 'ScanDisk', args: null, tier: 'read', view: null };
const clear = { ...scan, label: 'Clear it', tool: 'Clear', tier: 'edit', args: { what: 'caches' } };
const files = { label: 'Open Files', kind: 'open', skill: 'apple-shifu', tool: null, args: null, tier: null, view: 'files' };

test('the button posts the named tool through the skill-tool route', () => {
  assert.deepEqual(offerRequest(scan), { url: '/api/skills/apple-shifu/tools/ScanDisk', body: {} });
  assert.deepEqual(offerRequest(clear).body, { what: 'caches' });
});

test('a place opens through the app launch route, at its view', () => {
  assert.deepEqual(offerRequest(files), { url: '/api/apps/launch', body: { skill: 'apple-shifu', view: 'files' } });
});

test('a tool that changes anything asks first; a read and a place do not', () => {
  assert.equal(needsConfirm(clear), true);
  assert.equal(needsConfirm(scan), false);
  assert.equal(needsConfirm(files), false);
});

test('the outcome is the tool\'s own exit code', () => {
  assert.equal(outcomeOf(scan, true, { exit_code: 0 }), 'done');
  assert.equal(outcomeOf(scan, true, { exit_code: 2 }), 'failed');
  assert.equal(outcomeOf(scan, false, null), 'failed');
  assert.equal(outcomeOf(files, true, { ok: true }), 'done');
});

test('her thread row keeps the line and the labels, never the markers', () => {
  const r = stripOfferMarkers('Your Mac is nearly full. [offer 2: Look what is big] [offer 1: Open Files]');
  assert.equal(r.text, 'Your Mac is nearly full.');
  assert.deepEqual(r.labels, ['Look what is big', 'Open Files']);
  assert.deepEqual(stripOfferMarkers('Just a line.'), { text: 'Just a line.', labels: [] });
});

import { offerText, rowOffers, tapOffer } from '../src/lib/petOffers.mts';
import { translateFrom } from '../src/lib/i18nMatch.mts';

// The table as a value: node reads no types out of a .ts data file (as aiNote.test.mts).
const ZH = new Function(
  readFileSync(new URL('../src/lib/strings-zh.ts', import.meta.url), 'utf8').replace(/^export const ZH[^=]*=/m, 'return '),
)() as Record<string, string>;

test('a button with no label of hers says what it opens, in the page\'s language', () => {
  const bare = { ...files, label: '' };
  assert.equal(offerText(files, 'Shifu'), 'Open Files');
  assert.equal(offerText(bare, 'Shifu'), 'Open Shifu');
  assert.equal(offerText(bare, undefined), 'Open apple-shifu');
  assert.equal(translateFrom(ZH, offerText(bare, 'Shifu')), '打开Shifu');
  assert.equal(translateFrom(ZH, 'Open network'), '开放网络', 'an exact entry stands before the pattern');
});

test('a chat row draws only places to open, never a tool', () => {
  assert.deepEqual(rowOffers([scan, files, clear]), [files]);
  assert.deepEqual(rowOffers(undefined), []);
});

function deps(answer = '{"ok":true,"url":"/apps/lingjing/index.html?view=lingtian"}') {
  const posts: { url: string; body: unknown }[] = [];
  const opened: (string | null)[] = [];
  return {
    posts,
    opened,
    d: {
      post: async (url: string, body: unknown) => { posts.push({ url, body }); return { ok: true, text: answer }; },
      open: () => {
        assert.equal(posts.length, 0, 'the place is asked for in the click, before the launch goes out');
        return (url: string | null) => { opened.push(url); };
      },
      opensHere: () => true,
    },
  };
}

test('a row\'s tap opens the place and answers nothing', async () => {
  const field = { ...files, label: '去灵田', skill: 'lingjing', view: 'lingtian' };
  const t = deps();
  await tapOffer(field, undefined, t.d);
  assert.deepEqual(t.posts.map((p) => p.url), ['/api/apps/launch']);
  assert.ok(!t.posts.some((p) => p.url === '/api/yinyue/answer'), 'a row tap posted an answer');
  assert.deepEqual(t.opened, ['/apps/lingjing/index.html?view=lingtian']);
});

test('a window that opens the page itself has no other window told', async () => {
  for (const here of [true, false]) {
    const t = deps();
    t.d.opensHere = () => here;
    await tapOffer({ ...files, view: 'lingtian' }, undefined, t.d);
    assert.equal((t.posts[0].body as { here?: boolean }).here ?? false, here);
  }
});

test('a condition\'s tap is answered on its problem with the outcome', async () => {
  const t = deps('{"exit_code":0}');
  await tapOffer(scan, 'storage-filling', t.d);
  assert.deepEqual(t.posts.map((p) => p.url), ['/api/skills/apple-shifu/tools/ScanDisk', '/api/yinyue/answer']);
  assert.deepEqual(t.posts[1].body, { problem: 'storage-filling', answer: 'done', result: { exit_code: 0 }, label: 'Look what is big' });
  assert.deepEqual(t.opened, [], 'a tool opens no page');
});

test('a launch refused or lost tells the waiting tab there is no page', async () => {
  const field = { ...files, view: 'lingtian' };
  const refused = deps();
  refused.d.post = async () => ({ ok: false, text: '{"error":"no skill"}' });
  await tapOffer(field, undefined, refused.d);
  assert.deepEqual(refused.opened, [null]);
  const lost = deps();
  lost.d.post = async () => { throw new Error('offline'); };
  await tapOffer(field, undefined, lost.d);
  assert.deepEqual(lost.opened, [null]);
});
