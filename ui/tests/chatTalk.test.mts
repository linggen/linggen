import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { buildSync } from 'esbuild';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { createTalkPreferences } from '../src/lib/talkPreferences.mts';
import { talkPage, dispatchTalkEvent, scopeTalkPage, watchTalkEvents } from '../src/lib/talkEvents.mts';
import { TALK_CONSENT, talkNotice } from '../src/lib/talkCopy.mts';
import type { TalkOffer, TalkSnapshot } from '../src/lib/talkView.mts';

// Render the actual TSX with the JSX transform used by the UI build, without
// a DOM or a second test runner. React itself stays external to the bundle.
function load(path: string): Record<string, unknown> {
  const entry = fileURLToPath(new URL(`../src/${path}`, import.meta.url));
  const { outputFiles } = buildSync({ entryPoints: [entry], bundle: true, platform: 'node', packages: 'external', jsx: 'automatic', write: false });
  const module = { exports: {} };
  new Function('module', 'exports', 'require', outputFiles[0].text)(module, module.exports, createRequire(import.meta.url));
  return module.exports;
}

const { TalkButton } = load('components/chat/TalkButton.tsx') as typeof import('../src/components/chat/TalkButton');
const { VoiceBar } = load('components/chat/VoiceBar.tsx') as typeof import('../src/components/chat/VoiceBar');
const both: TalkOffer = { default: 'cascade', allowed: ['realtime', 'cascade'] };
const noop = () => {};
const fakeController = (snapshot: Partial<TalkSnapshot> = {}) => ({
  view: (): TalkSnapshot => ({ state: 'live', mode: 'cascade', activity: 'listening', code: null, tool: null, muted: false, ...snapshot }),
});
const bar = (offer: TalkOffer, controller: ReturnType<typeof fakeController>, hint = false) => {
  const view = controller.view();
  return renderToStaticMarkup(createElement(VoiceBar, { offer, view, hint, notice: talkNotice(view.code), onSwitch: noop, onMute: noop, onResume: noop, onEnd: noop }));
};

test('the microphone is absent without a scoped takes_talk offer', () => {
  scopeTalkPage('s', null);
  const button = () => renderToStaticMarkup(createElement(TalkButton, { offered: !!talkPage()?.takes_talk, active: false, onStart: noop }));
  dispatchTalkEvent({ kind: 'page_state', data: { session_id: 's' } });
  assert.equal(button(), '');
  dispatchTalkEvent({ kind: 'page_state', data: { session_id: 's', takes_talk: both } });
  assert.match(button(), /aria-label="Start voice chat"/);
  dispatchTalkEvent({ kind: 'page_state', data: { models: [] } });
  assert.match(button(), /Start voice chat/);
  dispatchTalkEvent({ kind: 'page_state', data: { session_id: 's' } });
  assert.equal(button(), '');
  scopeTalkPage('s', 'lingyu');
  assert.equal(talkPage(), null);
});

test('the bar shows a mode switch only with both modes', () => {
  const one = bar({ default: 'realtime', allowed: ['realtime'] }, fakeController({ mode: 'realtime' }));
  assert.doesNotMatch(one, /Voice mode/);
  assert.match(one, /Mute mic/);
  assert.match(one, /End call/);
  const two = bar(both, fakeController());
  assert.match(two, /aria-label="Voice mode"/);
  assert.match(two, /aria-pressed="true"[^>]*>Work<\/button>/);
});

test('the bar renders activity, controls, and notices from a fake controller', () => {
  for (const [activity, label] of [['listening', 'Listening…'], ['thinking', 'Thinking…'], ['speaking', 'Speaking…'], ['working', 'Working…']] as const) {
    assert.ok(bar(both, fakeController({ activity })).includes(label));
  }
  assert.match(bar(both, fakeController({ activity: 'working', tool: 'Run tests' })), /· Run tests/);
  assert.match(bar(both, fakeController({ muted: true })), /Unmute mic/);
  assert.match(bar(both, fakeController({ state: 'reconnecting' })), /Reconnecting voice/);
  assert.match(bar(both, fakeController({ state: 'paused' })), /Resume voice/);
  assert.match(bar(both, fakeController({ state: 'idle', code: 'mic_blocked' })), /Allow microphone access/);
  assert.match(bar(both, fakeController(), true), /Headphones help prevent echo/);
});

test('consent is shared while pending, remembered after acceptance, and scoped to the account', async () => {
  const saved = new Map<string, string>();
  const storage = () => ({ getItem: (key: string) => saved.get(key) ?? null, setItem: (key: string, value: string) => { saved.set(key, value); } });
  const prefs = createTalkPreferences(storage);
  let shown = 0;
  const ask = async () => { shown++; return shown !== 1; };
  assert.equal(await prefs.consent('one', ask), false);
  assert.equal(prefs.consent('one', ask), prefs.consent('one', ask));
  assert.equal(await prefs.consent('one', ask), true);
  assert.equal(prefs.consent('one', ask), true);
  assert.equal(createTalkPreferences(storage).consent('one', ask), true);
  assert.equal(shown, 2);
  assert.equal(await prefs.consent('two', ask), true);
  assert.equal(shown, 3);
  assert.equal(prefs.claimHint('one'), true);
  assert.equal(createTalkPreferences(storage).claimHint('one'), false);
  assert.equal(prefs.claimHint('two'), true);
});

test('voice notices are short and translated, with no raw refusal codes', () => {
  const { ZH } = load('lib/strings-zh.ts') as typeof import('../src/lib/strings-zh');
  assert.match(ZH[TALK_CONSENT], /Qwen/);
  for (const code of ['not_here', 'mode_not_here', 'no_key', 'daily_cap', 'key_refused', 'chat_refused', 'mic_blocked', 'unknown']) {
    const line = talkNotice(code)!;
    assert.ok(line.split(/\s+/).length <= 20);
    assert.ok(ZH[line]);
  }
});

test('voice listeners receive the existing UI event and can unsubscribe', () => {
  const seen: unknown[] = [];
  const unwatch = watchTalkEvents(event => seen.push(event));
  const token = { kind: 'token', session_id: 's', run_id: 'r', text: 'hello' } as const;
  dispatchTalkEvent(token);
  unwatch();
  dispatchTalkEvent(token);
  assert.deepEqual(seen, [token]);
});
