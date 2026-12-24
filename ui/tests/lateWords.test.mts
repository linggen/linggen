// node --test ui/tests/*.test.mts (Node strips the types).
// Words wait a frame before they are drawn (eventHandlers/chat.ts); whatever
// the engine sent after them must find them on screen. Seen 2026-12-24: words
// drawn after their run was over opened the finished reply again, below itself.
import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { build } from 'esbuild';

const frames: (() => void)[] = [];
const g = globalThis as Record<string, unknown>;
const kept = { getItem: () => null, setItem() {}, removeItem() {} };
g.localStorage = kept;
g.sessionStorage = kept;
g.window = Object.assign(new EventTarget(), {
  localStorage: kept, sessionStorage: kept, location: new URL('http://localhost/'),
});
(g.window as { parent: unknown }).parent = g.window;
g.requestAnimationFrame = (draw: () => void) => frames.push(draw);
g.fetch = () => Promise.reject(new Error('no engine here'));
const drawFrame = () => frames.splice(0).forEach((draw) => draw());

// The page's own dispatcher and stores, in one module: Node cannot strip all
// their TypeScript, so they are built as Vite builds them.
const built = await build({
  stdin: {
    contents: `export { dispatchEvent } from './src/lib/eventDispatcher';
      export { useChatStore } from './src/stores/chatStore';
      export { useSessionStore } from './src/stores/sessionStore';`,
    resolveDir: new URL('..', import.meta.url).pathname,
  },
  bundle: true, write: false, format: 'esm', platform: 'node', logLevel: 'error',
});
const page = await import(`data:text/javascript;base64,${Buffer.from(built.outputFiles[0].text).toString('base64')}`);
const { dispatchEvent, useChatStore, useSessionStore } = page as {
  dispatchEvent: typeof import('../src/lib/eventDispatcher').dispatchEvent;
  useChatStore: typeof import('../src/stores/chatStore').useChatStore;
  useSessionStore: typeof import('../src/stores/sessionStore').useSessionStore;
};

const ev = (kind: string, over: object = {}) =>
  dispatchEvent({ id: kind, seq: 1, rev: 1, ts_ms: 1, kind, agent_id: 'ling', session_id: 's', run_id: 'r', ...over } as never);

beforeEach(() => {
  frames.length = 0;
  useSessionStore.setState({ activeSessionId: 's' });
  useChatStore.getState().setActiveSession('s');
  useChatStore.getState().clear(false);
});

test('a run that ends before its last words are drawn stays ended, its words kept', () => {
  ev('token', { text: 'Half an ' });
  drawFrame();
  // Stopped mid-word: the stream says no `done`.
  ev('token', { text: 'answer' });
  ev('turn_complete', { data: {} });
  drawFrame();
  const shown = useChatStore.getState().displayMessages;
  assert.deepEqual(shown.map((m) => [m.text, m.liveText, m.isGenerating]), [['Half an answer', undefined, false]]);
});

test('a whole reply that comes within one frame shows once', () => {
  ev('token', { text: 'All of it.' });
  ev('text_segment', { text: 'All of it.' });
  ev('content_block', { phase: 'start', data: { block_id: 'b', block_type: 'text', args: 'All of it.' } });
  ev('message', { text: 'All of it.', data: { from: 'ling', to: 'user' } });
  ev('turn_complete', { data: {} });
  drawFrame();
  const shown = useChatStore.getState().displayMessages;
  assert.deepEqual(shown.map((m) => [m.text, m.liveText, m.isGenerating]), [['All of it.', undefined, false]]);
});
