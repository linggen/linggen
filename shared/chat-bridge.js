// Chat bridge — mounts the full Linggen chat panel as an iframe. Served by the
// engine at /shared/chat-bridge.js; every skill page uses this one copy.
// The iframe loads /embed?skill=… (the complete chat UI: markdown, tool
// activity, permissions, plans, subagents); this module talks to it over
// postMessage with the chat's own origin only, never '*'.
//
// `lazy: true` defers the session and the iframe until the first send() — a
// page costs no session and no LLM until the user acts. Until then a light
// local panel shows the welcome and a working input.
//
// Import for its side effect (sets window.LinggenUI) or take `mount` directly:
//   import '/shared/chat-bridge.js';
//   import { mount } from '/shared/chat-bridge.js';

// Absolute, like the pages' own import: the linggen.dev relay inlines modules
// by their resolved path, so '/shared/api.js' and '/shared/./api.js' would be
// bundled twice and clash.
import { createSession, removeSkillSession } from '/shared/api.js';
import '/shared/channel.js'; // the page's data channel (api.js loads it too)

/**
 * Mount a chat iframe into the given element.
 * @param {HTMLElement} el
 * @param {{
 *   skillName: string,
 *   agentId?: string,
 *   modelId?: string,
 *   title?: string,
 *   sessionId?: string,
 *   params?: Record<string, string>,
 *   placeholder?: string,
 *   lazy?: boolean,
 *   language?: string,
 *   deleteOnLeave?: boolean,
 *   onSessionCreated?: (sid: string) => void,
 *   onStreamToken?: (fullText: string, info: { agent: string, own: boolean }) => void,
 *   onStreamEnd?: (text: string, info: { agent: string, own: boolean }) => void,
 *   guestStreams?: boolean,
 *   onContentBlock?: (payload: { phase: string, tool?: string, args?: string, blockId?: string, output?: string, agent?: string, own?: boolean }, info?: { agent: string, own: boolean }) => void,
 *   onActivity?: (payload: { sessionId: string, kind: 'turn_start' | 'thinking' | 'tool' }) => void,
 *   onSendFailed?: (payload: { text: string }) => void,
 *   onConnectionChange?: (status: 'connected' | 'reconnecting' | 'disconnected') => void,
 *   onSkillEvent?: (event: string, payload: any) => void,
 * }} options
 *
 * `language` (a BCP-47 tag — `en`, `zh-Hans`): the app's own language, when it
 * plays in another than Linggen's. The chat's own words — an AskUser card's
 * header, its buttons — are in it (the embed's `?lang=`); `setLanguage` moves
 * a mounted chat to another.
 *
 * onSkillEvent hears what the engine relays beyond the stream, among them
 * `allowance_spent` ({ reason: 'trial' | 'monthly', agent, sessionId }): a
 * turn of this chat's session was refused because the account's Linggen
 * Cloud allowance is spent — a hidden turn shows nothing in the chat, so the
 * page shows its own way on (subscribe, or `chat.useOwnModel()`).
 *
 * `asking` ({ sessionId, waiting, permission }): a question of this page's
 * place opened (`waiting: true`; `permission`: it is a permission card) or
 * none is left (`waiting: false`), told once per change. A page that keeps
 * its chat hidden or folded shows it while one waits: the answer is given
 * there, and a card nobody sees holds the turn.
 * @returns {Promise<ChatInstance>}
 */
// One app chat holds the skill's own agent (`agentId`) and a guest addressed
// by `@name` (Yinyue). onStreamToken / onStreamEnd hear the skill's own
// agent's turns only — a guest's line never ends the page's turn. A page that
// wants her lines too passes `guestStreams: true`; each call then says whose
// (`info.agent`, `info.own`). In Linggen's daily session the chat hands on
// only the turns standing in this app's own place: another place's turn
// (the main page's, another app's) never reaches these handlers.
/** Open Settings → Models (a ChatGPT or Claude sign-in, or an API key) on the
 *  nearest host that has it — the launcher, the dev console (ui/src/lib/ownModel.ts
 *  sets `__linggenOpenSettings` there) — else in a new tab. */
export function openModels() {
  let w = window;
  for (;;) {
    try { if (typeof w.__linggenOpenSettings === 'function') { w.__linggenOpenSettings('models'); return; } } catch { break; }
    if (!w.parent || w.parent === w) break;
    w = w.parent;
  }
  window.open('/settings?tab=models', '_blank', 'noopener');
}

export async function mount(el, options) {
  const { skillName, onSessionCreated, onStreamToken, onStreamEnd } = options;
  const lazy = !!options.lazy;

  let modelId = options.modelId || '';
  let sessionId = options.sessionId || null;
  let language = options.language || '';
  const streamBuffers = new Map(); // agent → its turn's text so far
  let iframe = null;
  let mounting = null; // ensureMounted's promise — mount exactly once
  let embedAlive = false; // first inbound event from the embed = transport up
  const outbox = []; // posts queued until the embed is provably alive
  const localLog = []; // messages shown before the iframe exists — replayed in
  // Assume healthy until the iframe says otherwise: a page that never hears a
  // connection event (older embed build) behaves exactly as before.
  let connectionStatus = 'connected';

  // Remote mode: a meta tag injected by the relay's connect page.
  const instanceMeta = document.querySelector('meta[name="linggen-instance"]');
  const relayOrigin = (document.querySelector('meta[name="linggen-relay-origin"]') || {}).content
    || window.location.origin;
  // The one origin the chat speaks from and is spoken to at.
  const chatOrigin = instanceMeta
    ? new URL(relayOrigin, window.location.href).origin
    : window.location.origin;

  function boundParams() {
    const entries = Object.entries(options.params || {}).filter(([, v]) => v != null && v !== '');
    return entries.length ? Object.fromEntries(entries.map(([k, v]) => [k, String(v)])) : null;
  }

  function buildSrc(sid) {
    const p = new URLSearchParams({ skill: skillName, session: sid, hide_toolbar: '1' });
    if (modelId) p.set('model', modelId);
    if (options.agentId) p.set('agent', options.agentId);
    if (language) p.set('lang', language);
    // The values this page's sessions are bound to: the chat's own New chat
    // carries them and its list shows only sessions bound the same way, so a
    // page on a test save never starts a chat on the main one.
    const bound = boundParams();
    if (bound) p.set('params', JSON.stringify(bound));
    if (instanceMeta) {
      // Remote: the relay's connect page establishes its own WebRTC.
      const instanceId = instanceMeta.getAttribute('content') || '';
      return `${relayOrigin}/app/connect/${instanceId}?${p.toString()}&entry=embed`;
    }
    return `/embed?${p.toString()}`;
  }

  // ── Local placeholder (lazy mode): welcome bubbles + a real input ──
  let localPanel = null;
  function renderLocalMessage(role, text) {
    if (!localPanel) return;
    const bubble = document.createElement('div');
    bubble.style.cssText = 'margin:10px 12px;padding:10px 12px;border-radius:10px;font-size:13px;line-height:1.5;' +
      (role === 'assistant'
        ? 'background:rgba(255,255,255,.06);color:#e0e0e0;'
        : 'background:#0f3460;color:#fff;margin-left:40px;');
    bubble.textContent = text;
    localPanel.querySelector('.local-log').appendChild(bubble);
  }
  if (lazy) {
    localPanel = document.createElement('div');
    localPanel.style.cssText = 'display:flex;flex-direction:column;height:100%;';
    localPanel.innerHTML = `
      <div class="local-log" style="flex:1;overflow-y:auto;"></div>
      <form class="local-input" style="display:flex;gap:8px;padding:10px 12px;">
        <input type="text" style="flex:1;padding:8px 10px;border-radius:8px;border:1px solid rgba(255,255,255,.15);background:rgba(255,255,255,.06);color:inherit;font-size:13px;outline:none;">
        <button type="submit" style="padding:8px 14px;border-radius:8px;border:none;background:#e94560;color:#fff;font-size:13px;cursor:pointer;">Send</button>
      </form>`;
    localPanel.querySelector('input').placeholder = options.placeholder || 'Type a message...';
    localPanel.querySelector('form').addEventListener('submit', (e) => {
      e.preventDefault();
      const input = localPanel.querySelector('input');
      const text = input.value.trim();
      if (!text) return;
      input.value = '';
      send(text);
    });
    el.appendChild(localPanel);
  }

  // Posts made before the embed's listener and transport are up are silently
  // lost — queue them until it shows life (any event) or a grace period ends.
  function post(msg) {
    if (embedAlive && iframe) { iframe.contentWindow?.postMessage(msg, chatOrigin); return; }
    outbox.push(msg);
  }
  function flushOutbox() {
    if (!iframe) return;
    embedAlive = true;
    while (outbox.length) iframe.contentWindow?.postMessage(outbox.shift(), chatOrigin);
  }
  function armGracePeriod() {
    setTimeout(() => { if (!embedAlive) flushOutbox(); }, 4000);
  }

  // An older embed names no agent: its stream is the page's own, as before.
  function streamInfo(payload) {
    return { agent: payload?.agent || '', own: payload?.own !== false };
  }
  function heard(info) { return info.own || !!options.guestStreams; }

  const handlers = {
    stream_token(payload) {
      const info = streamInfo(payload);
      const text = (streamBuffers.get(info.agent) || '') + (payload?.text || '');
      streamBuffers.set(info.agent, text);
      if (onStreamToken && heard(info)) onStreamToken(text, info);
    },
    stream_end(payload) {
      const info = streamInfo(payload);
      // Prefer the raw tokens over payload.text (may be rendered/stripped).
      const text = streamBuffers.get(info.agent) || payload?.text || '';
      streamBuffers.delete(info.agent);
      if (onStreamEnd && heard(info)) onStreamEnd(text, info);
    },
    content_block(payload) {
      // A guest's tool blocks reach the page only with guestStreams, like her stream.
      const info = streamInfo(payload);
      if (heard(info)) options.onContentBlock?.(payload, info);
    },
    // The agent is working though nothing streams — at most one per ~5 s.
    activity(payload) { options.onActivity?.(payload); },
    send_failed(payload) { options.onSendFailed?.(payload); },
    connection(payload) {
      // The iframe owns the transport; the page sees the agent through it.
      connectionStatus = payload?.status || 'disconnected';
      options.onConnectionChange?.(connectionStatus);
    },
    // A place to open in this app, tapped in its chat in a browser (ui
    // lib/appHost.ts `openFromEmbed`): the page is told the view the way the
    // desktop app tells it (skill-spec § App-mode `linggen:view`).
    view(payload) {
      if (typeof payload?.view !== 'string') return;
      window.postMessage({ type: 'linggen:view', view: payload.view }, window.location.origin);
    },
    session_created(payload) {
      if (!payload?.sessionId) return;
      sessionId = payload.sessionId;
      tellStages();
      if (onSessionCreated) onSessionCreated(sessionId);
    },
  };

  // ── Yinyue's stage on this page ──
  // A stage framed here (the engine's pet view, `?pet=1&stage=1`) is told
  // this chat's session: while it holds her, what the user says to her
  // lands in this chat — one conversation per app. Only our own origin's
  // frames hear it; the chat's own iframe is not a stage.
  const STAGE_MSG = 'linggen-app-chat';
  function tellStages() {
    for (const f of document.querySelectorAll('iframe')) {
      if (f === iframe) continue;
      try { f.contentWindow?.postMessage({ type: STAGE_MSG, session: sessionId }, window.location.origin); } catch { /* not ours */ }
    }
  }
  function onStageAsks(e) {
    if (e.data?.type !== STAGE_MSG || e.data.event !== 'which') return;
    if (e.origin !== window.location.origin || !e.source || e.source.parent !== window) return;
    e.source.postMessage({ type: STAGE_MSG, session: sessionId }, e.origin);
  }
  window.addEventListener('message', onStageAsks);

  function handleMessage(e) {
    if (e.data?.type !== 'linggen-skill-event') return;
    if (!iframe || e.source !== iframe.contentWindow || e.origin !== chatOrigin) return;
    if (!embedAlive) flushOutbox();
    const { event, payload } = e.data;
    const handler = handlers[event];
    // Anything else the engine relays (a save changed under the page, …)
    // goes to the page as it came.
    if (handler) handler(payload);
    else options.onSkillEvent?.(event, payload);
  }
  window.addEventListener('message', handleMessage);

  function loaded() {
    return new Promise((resolve) => iframe.addEventListener('load', resolve, { once: true }));
  }

  async function ensureMounted() {
    if (mounting) return mounting;
    mounting = (async () => {
      if (!sessionId) {
        // `params`: the values a new session is bound to (api.js createSession).
        const data = await createSession(options.title || `${skillName} session`, skillName, options.params);
        sessionId = data.id;
        tellStages();
        if (onSessionCreated) onSessionCreated(sessionId);
      }
      iframe = document.createElement('iframe');
      iframe.src = buildSrc(sessionId);
      iframe.style.cssText = 'width:100%;height:100%;border:none;';
      iframe.allow = 'clipboard-write';
      if (localPanel) { localPanel.remove(); localPanel = null; }
      el.appendChild(iframe);
      await loaded();
      // Replay the local welcome ahead of anything queued, so the swap reads
      // as one conversation.
      outbox.unshift(...localLog.map((m) => ({ type: 'linggen-skill', action: 'add_message', payload: m })));
      armGracePeriod();
    })();
    return mounting;
  }

  if (!lazy) await ensureMounted();
  tellStages();

  // A page whose sessions are one-offs (a match, a draft) deletes its session
  // on leave — otherwise every visit would leave one behind.
  function onPageHide() {
    if (sessionId) removeSkillSession(skillName, sessionId, { keepalive: true }).catch(() => {});
  }
  if (options.deleteOnLeave) window.addEventListener('pagehide', onPageHide);

  /** Send a message to the chat (the embed submits it). `opts.heard`: the
   *  person spoke it aloud and the page heard it (its microphone,
   *  /shared/hold-to-talk.js): the saved row carries the mark, nothing more
   *  changes. Without it the message is as ever. */
  function send(text, opts = {}) {
    streamBuffers.clear();
    ensureMounted();
    post({ type: 'linggen-skill', action: 'send', payload: opts?.heard === true ? { text, heard: true } : { text } });
  }

  /** Send a message to the agent without showing it in the chat. */
  function sendHidden(text) {
    streamBuffers.clear();
    ensureMounted();
    post({ type: 'linggen-skill', action: 'send_hidden', payload: { text } });
  }

  /** Add a local-only message to the chat display. `opts.images`: pictures
   *  (data: URLs or bare base64) drawn as thumbnails; `opts.from`: whose turn
   *  it reads as — an agent id ('yinyue') labels it with her name. */
  function addMessage(role, text, opts = {}) {
    const mappedRole = (role === 'ai' || role === 'assistant') ? 'assistant' : role;
    const extra = {
      ...(Array.isArray(opts.images) && opts.images.length ? { images: opts.images } : {}),
      ...(typeof opts.from === 'string' && opts.from ? { from: opts.from } : {}),
    };
    if (!iframe) {
      localLog.push({ role: mappedRole, text, ...extra });
      renderLocalMessage(mappedRole, text);
      return;
    }
    post({ type: 'linggen-skill', action: 'add_message', payload: { role: mappedRole, text, ...extra } });
  }

  /** The page's card for a refused turn: Settings → Models, and once a model
   *  is added the chat sends the refused turn again on it (the embed does). */
  function useOwnModel() {
    ensureMounted();
    post({ type: 'linggen-skill', action: 'use_own_model', payload: {} });
  }

  /** The buttons above the chat for what the page shows; [] hands the row back to the skill's starters. */
  function setSuggestions(items) {
    post({ type: 'linggen-skill', action: 'set_suggestions', payload: { items: Array.isArray(items) ? items : [] } });
  }

  return {
    send,
    sendHidden,
    addMessage,
    setSuggestions,
    openModels,
    useOwnModel,
    destroy() {
      window.removeEventListener('message', handleMessage);
      window.removeEventListener('message', onStageAsks);
      sessionId = null;
      tellStages();
      window.removeEventListener('pagehide', onPageHide);
      if (localPanel) { localPanel.remove(); localPanel = null; }
      if (iframe) iframe.remove();
    },
    async deleteSession() {
      if (!sessionId) return;
      try { await removeSkillSession(skillName, sessionId); } catch { /* ignore */ }
      sessionId = null;
      tellStages();
    },
    getSessionId() { return sessionId; },
    setOptions(opts) {
      if (opts.modelId) modelId = opts.modelId;
    },
    /** Re-point the chat at another session in place: only this iframe
     *  reloads, the host page stays mounted. Resolves once it has loaded. */
    async setSession(sid) {
      if (!sid || sid === sessionId) return;
      sessionId = sid;
      tellStages();
      streamBuffers.clear();
      if (!iframe) return; // lazy and not yet mounted: the first send uses it
      embedAlive = false;
      const done = loaded();
      iframe.src = buildSrc(sid);
      await done;
      armGracePeriod();
    },
    /** The app's language changed: the chat's own words follow, its iframe
     *  reloading in place (the thread and any open question come back with it). */
    async setLanguage(tag) {
      const next = String(tag || '');
      if (next === language) return;
      language = next;
      if (!iframe || !sessionId) return; // not yet mounted: the first mount uses it
      embedAlive = false;
      const done = loaded();
      iframe.src = buildSrc(sessionId);
      await done;
      armGracePeriod();
    },
    /** 'connected' | 'reconnecting' | 'disconnected' — the iframe's transport. */
    connectionStatus: () => connectionStatus,
  };
}

// All cover sources meet here: a set prevents one closing overlay from releasing another.
const covers = new Set();
const coverListeners = new Set();
export function setCover(source, covered) {
  const before = covers.size > 0;
  if (covered) covers.add(source); else covers.delete(source);
  const now = covers.size > 0;
  if (now !== before) for (const fn of coverListeners) fn(now);
}
export function onCover(fn) {
  coverListeners.add(fn);
  fn(covers.size > 0);
  return () => coverListeners.delete(fn);
}
window.addEventListener('message', (e) => {
  if (e.source !== window.parent || e.origin !== window.location.origin || e.data?.type !== 'linggen-page-cover') return;
  if (typeof e.data.covered === 'boolean') setCover('host', e.data.covered);
});
if (window.parent && window.parent !== window) window.parent.postMessage({ type: 'linggen-page-cover-ready' }, window.location.origin);

window.LinggenUI = { mount, openModels, onCover, setCover, isCovered: () => covers.size > 0 };

// ── Presence beat ───────────────────────────────────────────────────────────
// Somebody reading an app page is present. Same beat as the main UI's
// presence.ts — recency, focus and a typing flag, never a keystroke — plus
// which app is in front, and this page's own surface id. The engine keeps one
// reading per surface and reads the most present live one, so a tab beside
// this one (blurred, or focused but idle) cannot erase it.
(function () {
  const BEAT_MS = 4000;
  const TYPING_WINDOW_MS = 1500;
  // Remotely the page lives at /tunnel/<instance>/apps/<skill>/… (linggen.dev).
  const APP = (location.pathname.match(/^(?:\/tunnel\/[^/]+)?\/apps\/([a-z0-9-]+)\//) || [])[1] || null;
  const SURFACE = `app-${Math.random().toString(36).slice(2, 10)}${Date.now().toString(36)}`;
  let lastInputAt = Date.now();
  let lastKeyAt = 0;

  const beat = () => {
    const now = Date.now();
    // Focus is what makes it Linggen the person is in: keystrokes in another
    // window never reach this page, so a blurred or hidden tab is away.
    const focused = document.hasFocus() && document.visibilityState === 'visible';
    // A reading, over the data channel: skipped while it is down, never queued.
    window.LinggenChannel.request({
      method: 'POST',
      path: '/api/presence',
      contentType: 'application/json',
      body: JSON.stringify({
        ...(APP ? { app: APP } : {}),
        surface: SURFACE,
        focused,
        typing: focused && now - lastKeyAt < TYPING_WINDOW_MS,
        idle_ms: now - lastInputAt,
      }),
      wait: false,
    }).catch(() => { /* no channel yet, or no daemon — the next beat tries again */ });
  };

  window.addEventListener('keydown', () => { lastInputAt = lastKeyAt = Date.now(); }, { passive: true });
  window.addEventListener('pointermove', () => { lastInputAt = Date.now(); }, { passive: true });
  window.addEventListener('focus', beat);
  window.addEventListener('blur', beat);
  document.addEventListener('visibilitychange', beat);

  beat();
  setInterval(beat, BEAT_MS);
})();
