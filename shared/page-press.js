// A page's buttons that Ling may press, served at /shared/page-press.js
// (doc/skill-spec.md § A button of the page).
//
//   standForPresses('my-app', { begin: async args => ({ done: true, said: 'It runs.' }) })
//
// The app's SKILL.md declares a tool with `press: begin`; when she calls it,
// the engine hands the press to the open page here, the page does what its
// own button does, and what it answers is what she is told:
//
//   done   it is done now, seen by the page itself: never "asked for"
//   said   a sentence for her: what stands now, or why not and what the
//          person can do (where the button is)
//
// So a button that could not do it says so, and she never says it did.
//
// The page stands at the engine with one long request at a time. Only this
// Mac's own page is heard: a page opened from elsewhere, or an engine without
// this door, answers no, and the page stops asking.

// Absolute, like the pages' own imports: one spelling, one module.
import '/shared/channel.js';

/** An engine that is away is asked again after this. */
const RETRY_MS = 3000;
const JSON_BODY = { 'Content-Type': 'application/json' };

function browser() {
  return {
    fetch: (url, init) => window.LinggenChannel.fetch(url, init),
    pause: ms => new Promise(done => setTimeout(done, ms)),
    page: crypto.randomUUID(),
    inFront: () => document.visibilityState === 'visible',
    /** `fn` runs each time the person comes to this page. */
    onFront: fn => {
      const look = () => { if (document.visibilityState === 'visible') fn(); };
      window.addEventListener('focus', look);
      document.addEventListener('visibilitychange', look);
      return () => {
        window.removeEventListener('focus', look);
        document.removeEventListener('visibilitychange', look);
      };
    },
    inLauncher: () => new URLSearchParams(location.search).get('in_launcher') === '1',
  };
}

/**
 * Stand for Ling's presses for as long as the page is open.
 * @param {string} app the skill's name
 * @param {Record<string, (args: object) => Promise<{done: boolean, said: string}>>} buttons by the name `press:` gives
 * @param {object} [overrides] for a test: any part of `browser()`
 * @returns {() => void} stop standing
 */
export function standForPresses(app, buttons, overrides = {}) {
  const env = { ...browser(), ...overrides };
  const door = `/api/apps/${encodeURIComponent(app)}/presses`;
  let turn = 0; // the newest request; an older one is let go when it comes back
  let stopped = false;

  const post = (url, body) => env.fetch(url, { method: 'POST', headers: JSON_BODY, body: JSON.stringify(body) });

  async function stand() {
    const mine = ++turn;
    while (!stopped && mine === turn) {
      let reply = null;
      try {
        reply = await post(door, { page: env.page, front: env.inFront() });
      } catch { /* the engine is away */ }
      if (reply && reply.status >= 400 && reply.status < 500) { stopped = true; return; }
      const given = reply && reply.ok ? await reply.json().catch(() => null) : null;
      // A press is this page's even when a newer request stands already.
      if (given && given.press) void answer(given.press);
      if (!given) await env.pause(RETRY_MS);
    }
  }

  async function answer(press) {
    const { done, said } = await pressed(press).catch(e => ({ done: false, said: `The page could not do it: ${(e && e.message) || e}` }));
    await post(`${door}/answer`, { id: press.id, done: done === true, said: String(said || '') }).catch(() => undefined);
  }

  async function pressed({ button, args }) {
    const act = Object.prototype.hasOwnProperty.call(buttons, button) ? buttons[button] : null;
    if (!act) return { done: false, said: 'This page has no such button now.' };
    // Behind another app's tab: brought to the front, so they see what she does.
    if (env.inLauncher()) await post('/api/apps/launch', { skill: app }).catch(() => undefined);
    return act(args && typeof args === 'object' ? args : {});
  }

  const leave = env.onFront(() => { if (!stopped) void stand(); });
  void stand();
  return () => { stopped = true; turn++; leave(); };
}
