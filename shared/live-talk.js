// One page's live talk. The page supplies consent and forwards its existing
// scoped UI events (including page_state); this module owns no DOM or chat run.
import { createEchoGate, nearHerWords } from './her-echo.js';
import { encodeWav, micOffInSystem, openStreamingMicrophone, toBase64 } from './hold-to-talk.js';
import { addUsage, hear, heardOf, isListening, MIC_PIECE_MS, openHearSocket, openSpeakSocket, openTalkSocket, SOUND_LATE_MS, speak, talk } from './live-wire.js';
import { SPOKEN_CHARS, createSpokenStream, createStreamPlayer, inOneBreath, spokenPart } from './speak-aloud.js';
import { createTalkMusic, documentsWithSound } from './talk-music.js';
import { createWaitSound, TONES, WAITS, waitWords } from './talk-wait.js';

const LIVE = '/api/live/';
const ROLES = { realtime: ['talk'], cascade: ['hear', 'speak'] };
const DIALECT = { talk, hear, speak };
const END_REASONS = new Set(['ended', 'stopped', 'page_gone', 'opened_again', 'engine_restart', 'failed']);
const REPORT_MS = 60_000;
const RETRY_MS = 1_500;
const QUIET_MS = 600;
// The one tool the page itself carries out (hang_up.rs).
const HANG_UP = 'hang_up';
const CONNECT_MS = 8_000;
// A connection made again that drops this soon after does not keep coming
// back: each round mints new grants until the service refuses (seen 12-11,
// a cascade talk looped every 5 s for half a minute). The talk ends instead.
const DROPS_AGAIN_MS = 15_000;
// A silent check takes about half a second. Past this nothing waits for it.
const CHECK_MS = 5_000;
const MUSIC_LOOK_MS = 1_000;
const TOLD_LATE_MS = 1_500; // the service's word that they began comes up to so late
// A line of theirs in Work with no turn running and nothing said for this long got no answer.
const UNANSWERED_MS = 8_000;
const trim = (text, max) => Array.from(text ?? '').slice(0, max).join('');
const tail = (text, max) => Array.from(text).slice(-max).join('');
const tidy = text => text.replace(/\s+/g, ' ').trim();
const codeOf = (body, fallback) => /^[a-z_]{1,40}$/.test(body?.error ?? '') ? body.error : fallback;
const good = r => r.status >= 200 && r.status < 300;
const pendingCall = answer => ['working', 'waiting_for_yes'].includes(answer.state);
// The op of a call that gives her text side work, or null.
function handsOver(item) {
  if (item.name !== 'text_side') return null;
  let args;
  try { args = JSON.parse(item.args); } catch { return null; }
  return ['ask', 'remember'].includes(args?.op) && typeof args.what === 'string' && args.what.trim() ? args.op : null;
}
const quietResult = (name, answer) => `Tool ${name} (${answer.state}): ${answer.result ?? ''}`;

async function channelPost(path, body, budgetMs) {
  const root = typeof window === 'undefined' ? globalThis : window;
  if (!root.LinggenChannel?.request) await import('./channel.js');
  const channel = root.LinggenChannel;
  const reply = await channel.request({ method: 'POST', path, body: JSON.stringify(body), contentType: 'application/json', budgetMs });
  return { status: reply.status, body: await channel.toResponse(reply).json().catch(() => null) };
}

function meter(now) {
  let due = now() + REPORT_MS;
  let retry = [];
  let sums = {};
  const sequences = {};
  return {
    add(role, usage) { sums[role] = addUsage(sums[role] ?? DIALECT[role].noUsage(), usage); },
    batch(force) {
      if (!force && !retry.length && now() < due) return [];
      // Freeze an in-flight report: an ambiguous failure may already have
      // reached the site. New increments get a new sequence, never this one.
      const held = new Set(retry.map(report => report.role));
      retry = retry.concat(Object.entries(sums).filter(([role, usage]) => !held.has(role) && Object.values(usage).some(Boolean))
        .map(([role, usage]) => {
          delete sums[role];
          return { role, sequence: sequences[role] ?? 0, usage };
        }));
      if (!retry.length) due = now() + REPORT_MS;
      return retry;
    },
    kept(batch) {
      if (!batch.length) return;
      for (const report of batch) sequences[report.role] = Math.max(sequences[report.role] ?? 0, report.sequence + 1);
      retry = retry.filter(report => !batch.includes(report));
      due = now() + REPORT_MS;
    },
  };
}

/**
 * pageState() returns this place's state. updatePage(state) and event(UiEvent)
 * forward changes on the same channel; session-scoped events only affect this
 * talk. chat fields are the ordinary ChatRequest's routing fields (e.g. model_id,
 * project_root); sendChat(request) can use the host's normal chat submission.
 * consent() returns true (or a promise of true) only after the host's disclosure is accepted.
 * Call start from a gesture and end when the host leaves the page/session.
 * subscribe receives view snapshots; onEvent receives talk door events/codes.
 */
export function createLiveTalk({ sessionId, app, placeText, pageState = () => null,
  chat = {}, consent = () => false, onEvent = () => {} }, {
  post = channelPost, sendChat = request => post('/api/chat', request),
  openSocket, openMic = openStreamingMicrophone, makePlayer = quiet => createStreamPlayer(undefined, quiet),
  now = Date.now, setTimer = setTimeout, clearTimer = clearTimeout,
  newId = () => crypto.randomUUID(), sounds = documentsWithSound,
} = {}) {
  const listeners = new Set();
  const echo = createEchoGate();
  const music = createTalkMusic({ sounds, now });
  const waiting = createWaitSound({ waits, tone: () => player?.tone(TONES.wait), line: sayWait, setTimer, clearTimer });
  let musicTimer = null;
  let snapshot = { state: 'idle', code: null, mode: null, sessionId, heard: '', reply: '', speaking: false };
  let accepted = false;
  let muted = false;
  let mic, player, current, opening, ending;
  let epoch = 0;
  let recovering = false;
  let handoffEvents = null;
  let page;
  const unsaved = [];
  const finalReports = new Set();
  const announced = new Set();
  let cards = new Map();
  const atPlace = item => !item.place || item.place === (app ?? ':home');
  const view = () => {
    const speaking = Boolean(player?.playing());
    const seat = current;
    const run = seat?.mode === 'cascade' && [...seat.runs.values()].reverse().find(run => run.aloud && !run.done);
    const tool = (run && run.working) || (seat?.mode === 'realtime' && [...seat.calls.values()]
      .find(call => !call.answer || call.answer.state === 'working')?.name) || null;
    const activity = speaking ? 'speaking' : tool ? 'working'
      : run || seat?.waiting || seat?.making || seat?.transcribing || seat?.sendingChat ? 'thinking' : 'listening';
    return { ...snapshot, speaking, activity, tool, muted };
  };
  function show(patch = {}) {
    snapshot = { ...snapshot, ...patch };
    const next = view();
    for (const listener of listeners) listener(next);
    waiting.look();
    lookUnanswered();
    return next;
  }
  const delay = ms => new Promise(resolve => setTimer(resolve, ms));
  async function ask(path, body, budgetMs) {
    try { return await post(path, body, budgetMs); } catch { return { status: 0 }; }
  }
  const door = (seat, name, body, budget) => ask(LIVE + name, { session_id: seat.session, talk: seat.id, ...body }, budget);
  const active = seat => Boolean(seat && current === seat && !seat.retired);
  const ready = seat => active(seat) && seat.connection?.ready;

  function updatePage(state) {
    page = state;
    const seat = current;
    if (Array.isArray(state?.pending_ask_user)) {
      cards = new Map(state.pending_ask_user.filter(card => card.session_id === snapshot.sessionId && atPlace(card))
        .map(card => [card.question_id, card.questions]));
    }
    if (active(seat) && Array.isArray(state?.agent_runs)) {
      const ran = Boolean(seat.running?.length);
      seat.running = state.agent_runs.filter(row => !row.parent_run_id && (row.status ?? 'running') === 'running' && (row.aloud || atPlace(row)))
        .map(row => row.run_id);
      if (ran && !seat.running.length) seat.handed = false; // the look that served it is over
    }
    if (!activeCascade(seat)) { if (seat) show(); return; }
    for (const row of state?.agent_runs ?? []) {
      if (row.parent_run_id) { seat.runs.delete(row.run_id); continue; }
      if (row.aloud === true) {
        const run = runOf(seat, row.run_id);
        run.aloud = true;
        advanceRun(seat, run);
      }
    }
    quietSoon(seat);
    show();
  }

  function event(item) {
    if (item.kind === 'page_state') { updatePage(item.data); return; }
    if (item.session_id !== snapshot.sessionId) return;
    if (!atPlace(item)) return;
    // The last look may emit before the cascade open response crosses the
    // channel. Replay only after this page really holds the cascade seat.
    if (handoffEvents && ['token', 'message', 'content_block', 'turn_complete'].includes(item.kind)) {
      if (handoffEvents.length === 2048) handoffEvents.shift();
      handoffEvents.push(item);
    }
    if (item.kind === 'ask_user') cards.set(item.data.question_id, item.data.questions);
    if (item.kind === 'widget_resolved') cards.delete(item.data.widget_id);
    const seat = current;
    // Her text side is who talks in Work mode; in Chat mode a typed word can ask it too.
    if (active(seat) && item.kind === 'content_block' && item.phase === 'start' && item.data?.tool === HANG_UP
      && item.run_id && !item.data.parent_run_id && !item.data.parent_agent_id) askHangUp(seat, item.run_id);
    if (!activeCascade(seat)) return;
    if (item.kind === 'ask_user' || item.kind === 'widget_resolved') { quietSoon(seat); return; }
    const blockStart = item.kind === 'content_block' && item.phase === 'start';
    const isTool = blockStart && item.data?.block_type === 'tool_use';
    const isText = item.kind === 'token' && !item.data?.thinking && typeof item.text === 'string' && item.text;
    const savedReply = item.kind === 'message' && item.data?.role === 'assistant' && !item.data.silent && item.text;
    if (!item.run_id || item.data?.parent_run_id || item.data?.parent_agent_id || (!isTool && !isText && !savedReply && item.kind !== 'turn_complete')) return;
    const run = runOf(seat, item.run_id);
    if (run.done) return;
    // Cut off: the rest of the part they spoke over is not read. Their line
    // joins this run at its next step, so what comes after a new block is
    // heard again, and the run's last reply (its result) is read at its end.
    if (run.muted) {
      if (blockStart) run.muted = false;
      else if (item.kind !== 'turn_complete') return;
    }
    const previousTool = run.working;
    if (isTool) {
      music.toolBegins();
      if (!run.tool) run.openDone = true;
      run.tool = true;
      run.working = item.data.tool || 'tool';
      run.last = '';
    } else if (isText || savedReply) {
      run.working = null;
      // Held replies (including the last look after a switch) may have no
      // tokens. The saved row is a fallback, not another delta.
      if (run.tool) {
        if (isText) run.last += item.text;
        else if (!run.last) run.last = item.text;
      } else if (isText || !run.sawText) run.opening += item.text;
      run.sawText = true;
    } else {
      run.done = true;
    }
    advanceRun(seat, run);
    if (previousTool !== run.working || item.kind === 'turn_complete') show();
    if (seat.hangUp) quietSoon(seat);
  }

  function start(mode) {
    if (opening || ending || current || recovering) return Promise.resolve(view());
    return move(mode ?? (page ?? pageState())?.takes_talk?.default);
  }
  function switchMode(mode) {
    if (opening || ending || !current || current.mode === mode) return Promise.resolve(view());
    return move(mode);
  }
  function move(mode) {
    const offer = (page ?? pageState())?.takes_talk;
    if (!offer) return Promise.resolve(show({ code: 'not_here' }));
    if (!Object.hasOwn(ROLES, mode) || !offer.allowed.includes(mode)) return Promise.resolve(show({ code: 'mode_not_here' }));
    const mine = ++epoch;
    if (!current) muted = false;
    if (current?.mode === 'realtime' && mode === 'cascade') handoffEvents = [];
    opening = changeMode(mode, mine).finally(() => { opening = null; handoffEvents = null; });
    return opening;
  }

  async function changeMode(mode, mine) {
    const old = current;
    show({ state: old ? 'switching' : 'starting', code: null });
    if (!old) {
      try {
        if (!accepted) {
          const yes = consent();
          accepted = (typeof yes === 'boolean' ? yes : await yes) === true;
          if (mine !== epoch) return view();
          if (!accepted) return show({ state: 'idle', code: 'consent_declined' });
        }
        player = heardBy(makePlayer(playerQuiet));
        player.prime();
        music.opens();
      } catch {
        releaseMedia();
        return show({ state: 'idle', code: 'no_mic' });
      }
    } else {
      // The cascade door cannot accept realtime rows. Keep the audible part
      // before handing off the floor so it is available to the last look.
      if (old.mode === 'realtime') {
        old.handingOff = true;
        flushVoice(old, true);
        if (old.making) old.connection?.sockets.talk?.send(talk.stop()[0]);
        old.making = false;
        await flushRows(old);
      }
      if (mine !== epoch) return view();
    }
    const result = await openSeat(mode, snapshot.sessionId);
    if (mine !== epoch) { if (result.seat) await retire(result.seat); return view(); }
    if (!result.seat) {
      if (!old) releaseMedia();
      if (old) old.handingOff = false;
      if (old?.engineEnded) return finishSeat(old, old.engineEnded);
      else show({ state: old ? (old.paused ? 'paused' : ready(old) ? 'live' : 'reconnecting') : 'idle', code: result.code });
      return view();
    }
    if (!old) {
      // The microphone opens once the talk is open: the Mac app grants its
      // main window the microphone only while a talk is (shell media_gate.rs).
      const code = await openMicrophone(mine);
      if (mine !== epoch || code) {
        await retire(result.seat);
        if (mine !== epoch) return view();
        releaseMedia();
        return show({ state: 'idle', code });
      }
    }
    const buffered = handoffEvents;
    handoffEvents = null;
    installSeat(result.seat, old);
    for (const item of buffered ?? []) event(item);
    const code = await connect(result.seat, CONNECT_MS);
    if (!active(result.seat) || mine !== epoch) return view();
    if (code) return finishSeat(result.seat, code);
    if (mode === 'cascade') pumpSpeech(result.seat);
    else quietSoon(result.seat);
    return show({ state: result.seat.paused ? 'paused' : 'live', code: result.seat.paused ? 'sound_here' : null });
  }

  /** Opens the microphone into `mic`; a refusal's code, or null. */
  async function openMicrophone(mine) {
    try {
      const opened = await openMic(micPiece, { pieceMs: MIC_PIECE_MS,
        onLost: () => { if (mic) void end('mic_lost'); } });
      if (mine !== epoch) { opened.close(); return null; }
      mic = opened;
      return null;
    } catch (error) {
      const blocked = ['NotAllowedError', 'SecurityError'].includes(error?.name);
      const system = blocked && typeof window !== 'undefined' && await micOffInSystem(window);
      return system ? 'mic_off_in_system' : blocked ? 'mic_blocked' : 'no_mic';
    }
  }

  async function openSeat(mode, session) {
    const rows = mode === 'realtime' ? unsaved.filter(line => line.session === session).map(line => line.row) : [];
    const fields = { mode, hangs_up: true, ...(app ? { app } : {}), ...(mode === 'realtime' && placeText ? { place_text: placeText } : {}) };
    const open = (id, sent) => ask(LIVE + 'open', { ...fields, session_id: id, rows: sent }, 30_000);
    let reply = await open(session, rows);
    let sent = rows;
    if (reply.body?.error === 'wrong_session' && reply.body.session_id && reply.body.session_id !== session) {
      session = reply.body.session_id;
      sent = [];
      reply = await open(session, sent);
    }
    const body = reply.body;
    if (!good(reply) || typeof body?.talk !== 'string' || (mode === 'realtime' && typeof body.instruction !== 'string')) {
      return { code: codeOf(body, reply.status ? 'talk_failed' : 'engine_away') };
    }
    keptRows(sent.map(row => row.id));
    return { seat: { id: body.talk, session, mode, instruction: body.instruction, tools: body.tools ?? [], promiseCheck: body.promise_check,
      history: (body.rows ?? []).slice(-40), meter: meter(now), after: 0, timers: {}, calls: new Map(),
      runs: new Map(), speech: [], notes: [], asides: [], knownItems: new Map(), askedCards: new Set(), closedCards: new Set() } };
  }

  function installSeat(seat, old) {
    current = seat;
    if (old) void retire(old);
    if (seat.session !== snapshot.sessionId) { cards.clear(); announced.clear(); page = null; }
    show({ sessionId: seat.session, mode: seat.mode, heard: '', reply: '' });
    updatePage(page ?? pageState());
    void poll(seat);
    if (musicTimer === null) musicTimer = setTimer(lookAtMusic, MUSIC_LOOK_MS);
  }

  async function poll(seat) {
    while (active(seat) && !seat.finishing) {
      const usage = seat.meter.batch(false);
      const since = now();
      const reply = await door(seat, 'next', { after: seat.after, usage }, 30_000);
      // A tombstone (engine_restart) cannot have accepted an in-flight report.
      if (good(reply) && Array.isArray(reply.body?.events) && reply.body.ended !== 'engine_restart') seat.meter.kept(usage);
      if (!active(seat) || seat.finishing) return;
      if (!good(reply) || !Array.isArray(reply.body?.events)) {
        const code = codeOf(reply.body, 'engine_away');
        onEvent({ kind: 'refused', door: 'next', code });
        if (now() - (seat.lastNext ?? since) >= 30_000) { engineEnded(seat, 'page_gone'); return; }
        seat.lastNext ??= since;
        await delay(RETRY_MS);
        continue;
      }
      seat.lastNext = now();
      for (const item of reply.body.events) {
        if (!(item.n > seat.after)) continue;
        seat.after = item.n;
        seatEvent(seat, item);
        if (!active(seat)) return;
      }
      if (reply.body.ended) { engineEnded(seat, reply.body.ended); return; }
      // A long poll normally supplies its own wait. Avoid a spin on an empty
      // immediate answer, without leaving a gap near the 20 s silence limit.
      if (now() - since < 100 && !reply.body.events.length) await delay(100);
    }
  }

  function timer(seat, name, ms, fn) {
    clearTimer(seat.timers[name]);
    seat.timers[name] = setTimer(() => { delete seat.timers[name]; if (active(seat)) fn(); }, ms);
  }
  function untimer(seat, name) { clearTimer(seat.timers[name]); delete seat.timers[name]; }

  async function connect(seat, timeout) {
    const conn = { sockets: {}, up: new Set(), ready: false };
    seat.connection = conn;
    const roles = ROLES[seat.mode];
    const known = seat.history.map(row => `${row.who === 'ling' ? 'Ling' : 'Person'}: ${row.text}`).join('\n');
    const remembered = Array.from(seat.knownItems.values()).join('\n');
    const setup = seat.mode === 'realtime' ? talk.setup({ tools: seat.tools,
      instruction: seat.instruction + (known ? '\n\nRecent conversation (continue from here):\n' + tail(known, 6000) : '')
        + (remembered ? '\n\nText side context:\n' + tail(remembered, 1500) : '') }) : null;
    // A single deadline covers mint and handshake; late grants are ignored.
    return new Promise(resolve => {
      const here = () => active(seat) && seat.connection === conn;
      const settle = code => {
        clearTimer(deadline);
        conn.abort = null;
        if (code) disconnect(seat, conn);
        else conn.ready = true;
        resolve(code);
      };
      const deadline = setTimer(() => settle('no_connection'), timeout);
      conn.abort = () => settle('closed');
      const receive = (role, item) => {
        if (!here()) return;
        if (item.usage) seat.meter.add(role, item.usage);
        if (item.kind === 'socket_error' || item.kind === 'socket_closed') {
          // Do not log the socket URL or provider message: either may contain a grant.
          console.warn('[live talk] voice socket', role, item.kind, item.code ?? '');
          if (!conn.ready) settle('no_connection');
          else void reconnect(seat, { dropped: true });
          return;
        }
        if (item.kind === 'refused' && !conn.ready) { settle('setup_refused'); return; }
        if (role === 'talk' && item.kind === 'greeted') conn.sockets.talk.send(setup);
        if ((role === 'speak' ? item.kind === 'socket_open' : item.kind === 'ready') && !conn.ready) {
          conn.up.add(role);
          if (roles.every(r => conn.up.has(r))) settle(null);
          return;
        }
        if (!conn.ready) return;
        if (role === 'talk') realtimeEvent(seat, item);
        else if (role === 'hear') hearEvent(seat, item);
        else speakEvent(seat, item);
      };
      for (const role of roles) void (async () => {
        const reply = await ask(LIVE + 'token', { provider: 'alibaba', role, ...(setup ? { setup: setup.session } : {}) });
        if (!here()) return;
        const grant = reply.body;
        const address = role === 'talk' ? grant?.ws_url : grant?.token;
        if (!good(reply) || typeof address !== 'string' || !address) {
          const code = codeOf(grant, 'grant_failed');
          settle(code === 'not_subscribed' && grant.limit === 'trial' ? 'trial_used'
            : code === 'not_subscribed' && grant.limit === 'trial_lessons' ? 'trial_lesson_used' : code);
          return;
        }
        const opts = { openSocket, newTaskId: newId, onEvent: item => receive(role, item) };
        try {
          const opener = { talk: openTalkSocket, hear: openHearSocket, speak: openSpeakSocket }[role];
          conn.sockets[role] = opener(address, opts);
        } catch { settle('no_connection'); }
      })();
    });
  }

  function disconnect(seat, conn = seat.connection) {
    if (!conn || seat.connection !== conn) return;
    seat.connection = null;
    seat.uncaptioned = false;
    echo.end(); // what waited there was for this connection
    conn.abort?.();
    for (const socket of Object.values(conn.sockets)) socket.close();
    seat.check = null;
    for (const name of ['watch', 'caption', 'line', 'quiet', 'tts', 'check']) untimer(seat, name);
    player?.dropQueue();
    player?.duck(false);
    seat.speaks = seat.making = seat.waiting = seat.transcribing = false;
  }

  // HER ECHO on a loudspeaker is no voice of theirs (her-echo.js decides whose a voice over her is, in both modes): the gate is told all
  // that plays and all that stops here, and every microphone piece goes past it.
  function heardBy(raw) {
    const stop = name => () => { echo.stops(now()); raw[name](); };
    return { ...raw, cut: stop('cut'), dropQueue: stop('dropQueue'),
      tone(pcm) { echo.plays(pcm, now()); raw.tone(pcm); },
      playPcm(pcm, rate) { echo.plays(pcm, now() + raw.leftMs()); return raw.playPcm(pcm, rate); } };
  }
  // A caption of her own words when the page heard no voice but hers: nobody's turn.
  const isHers = (text, hers) => !echo.heardThem() && nearHerWords(text, hers ?? '');
  // Work: a long piece of her line that began while she said it is hers too, whatever the sound looked like.
  const isHerLine = (seat, text) => isHers(text, seat.herWords) || Boolean(seat.overHer && nearHerWords(text, seat.herWords ?? '', true));

  // A SOUND WHILE THEY WAIT: talk-wait.js decides when; here is only what they wait for.
  /** Turns the text side runs, by the page's last word of them. */
  const running = seat => seat.running?.some(id => !seat.runs.get(id)?.done) ?? false;
  function waits() {
    const seat = current;
    if (!ready(seat) || seat.paused || seat.handingOff || seat.hangUp || seat.speaks || player.playing() || cards.size) return WAITS.no;
    if (seat.mode === 'cascade') {
      if (seat.transcribing || seat.sendingChat || seat.owed) return WAITS.answer;
      return !muted && [...seat.runs.values()].some(run => run.aloud && !run.done) && running(seat) ? WAITS.work : WAITS.no;
    }
    if (seat.forThem && (seat.waiting || seat.making)) return WAITS.answer;
    const works = (seat.handed && running(seat)) || [...seat.calls.values()].some(call => call.answer?.state === 'working');
    return !muted && works ? WAITS.work : WAITS.no;
  }
  /** Work only: her line that she is still on it. No answer of hers: it is in no row, and `cutCascade` never tells it as unheard. */
  function sayWait() {
    const seat = current;
    if (seat?.mode !== 'cascade' || !seat.owed || seat.saidWait || seat.task || seat.speech.length) return false;
    if (!seat.sendingChat && !running(seat)) return false; // nothing says she is on it
    seat.saidWait = true;
    seat.speech.push({ text: waitWords(snapshot.heard), waiting: true });
    pumpSpeech(seat);
    return true;
  }
  /** It did not work, and they may not be looking: heard, not only shown. */
  const failed = () => player?.tone(TONES.failed);
  const unanswered = seat => activeCascade(seat) && seat.owed && !(seat.speaks || seat.transcribing || seat.sendingChat
    || seat.task || seat.speech.length || player?.playing() || cards.size || running(seat));
  function lookUnanswered() {
    const seat = current;
    if (!unanswered(seat)) { if (seat) untimer(seat, 'owed'); return; }
    if (seat.timers.owed !== undefined) return;
    timer(seat, 'owed', UNANSWERED_MS, () => {
      if (!unanswered(seat)) return;
      seat.owed = false;
      failed();
      show();
    });
  }

  // MUSIC IN A TALK: talk-music.js decides whether the talk waits for it.
  function lookAtMusic() {
    musicTimer = null;
    if (!current && !opening && !recovering) return;
    musicTimer = setTimer(lookAtMusic, MUSIC_LOOK_MS);
    const seat = current;
    const waitsForIt = music.look(activeCascade(seat) && [...seat.runs.values()].some(run => run.aloud && run.tool && !run.done));
    if (!ready(seat) || opening || ending || waitsForIt === Boolean(seat.paused)) return;
    if (waitsForIt) pauseForMusic(seat);
    else listenAgain(seat);
  }
  function pauseForMusic(seat) {
    seat.paused = true;
    if (seat.mode === 'realtime') {
      if (seat.making) send(seat, talk.stop());
      flushVoice(seat, true);
      untimer(seat, 'watch'); seat.waiting = false;
    } else {
      seat.speaks = seat.transcribing = false;
      player.duck(false);
      pumpSpeech(seat);
    }
    show({ state: 'paused', code: 'sound_here' });
  }
  function listenAgain(seat) {
    seat.paused = false;
    quietSoon(seat);
    return show({ state: 'live', code: null });
  }

  function micPiece(samples, late = 0) {
    if (!muted) sendMic(echo.next(samples, now() - late));
  }
  function sendMic(pieces) {
    const seat = current;
    if ( !seat || !ready(seat) || seat.paused || seat.handingOff || seat.engineEnded || snapshot.state === 'ending') return;
    for (const samples of pieces) {
      if (seat.mode === 'cascade') seat.connection.sockets.hear.append(samples);
      else seat.connection.sockets.talk.send(talk.mic(toBase64(encodeWav(samples).subarray(44))));
    }
  }

  /** `dropped`: a socket closed (the speech watchdog's stall is no drop). */
  async function reconnect(seat, { dropped = false } = {}) {
    if (!active(seat) || seat.reconnecting || seat.finishing || ending) return;
    if (dropped && seat.reconnectedAt !== undefined && now() - seat.reconnectedAt < DROPS_AGAIN_MS) {
      await finishSeat(seat, 'no_connection');
      return;
    }
    seat.reconnecting = true;
    if (seat.mode === 'realtime') flushVoice(seat, true);
    else cutCascade(seat);
    disconnect(seat);
    seat.batch = seat.cut = seat.dropping = null;
    if (seat.question) seat.notes.unshift(seat.question);
    seat.question = null;
    for (const call of seat.calls.values()) call.late = true;
    if (!opening) show({ state: 'reconnecting', code: null });
    const code = await connect(seat, 4_000);
    seat.reconnecting = false;
    if (!active(seat)) return;
    if (code) { await finishSeat(seat, code); return; }
    seat.reconnectedAt = now();
    // A failed switch can leave the old seat reconnecting while its open
    // promise is still settling. Update that view even before `opening` clears.
    if (!opening || snapshot.state === 'reconnecting') show({ state: seat.paused ? 'paused' : 'live', code: seat.paused ? 'sound_here' : null });
    quietSoon(seat);
  }

  function engineEnded(seat, reason) {
    if (!active(seat)) return;
    const code = END_REASONS.has(reason) ? reason : 'failed';
    seat.engineEnded = code;
    // During a switch the old poll may hear opened_again before open returns.
    if (opening && snapshot.state === 'switching') return;
    if (!opening && !ending && !recovering && (code === 'engine_restart' || code === 'page_gone')) {
      recovering = true;
      void regainFloor(seat, code).finally(() => { recovering = false; });
      return;
    }
    void finishSeat(seat, code);
  }

  async function regainFloor(seat, why) {
    const mine = ++epoch;
    flushVoice(seat, true);
    current = null;
    void retire(seat);
    show({ state: 'reconnecting', code: why });
    for (let tries = 0; tries < 20 && mine === epoch; tries++) {
      const result = await openSeat(seat.mode, seat.session);
      if (mine !== epoch) { if (result.seat) void retire(result.seat); return; }
      if (result.seat) {
        installSeat(result.seat);
        const code = await connect(result.seat, CONNECT_MS);
        if (mine !== epoch || !active(result.seat)) return;
        if (code) await finishSeat(result.seat, code);
        else show({ state: 'live', code: null });
        return;
      }
      if (!['engine_away', 'restarting', 'busy'].includes(result.code)) { why = result.code; break; }
      await delay(RETRY_MS);
    }
    if (mine === epoch) { releaseMedia(); show({ state: 'ended', code: why }); }
  }

  function releaseMedia() {
    mic?.close(); mic = null;
    player?.close(); player = null;
  }

  function retire(seat) {
    if (seat.retired) return seat.retired;
    disconnect(seat);
    for (const name of Object.keys(seat.timers)) untimer(seat, name);
    // 'end' may race an outstanding 'next'. Send its exact snapshot again;
    // the site's (talk, role, sequence) key makes this safe.
    const report = { seat };
    finalReports.add(report);
    seat.retired = reportEnd(report);
    return seat.retired;
  }

  function reportEnd(report) {
    if (report.sending) return report.sending;
    const { seat } = report;
    report.sending = (async () => {
      for (let tries = 0; tries < 3; tries++) {
        const usage = seat.meter.batch(true);
        const reply = await door(seat, 'end', { usage });
        if (good(reply) && reply.body?.state === 'ended') {
          if (reply.body.reason !== 'engine_restart') seat.meter.kept(usage);
          if (reply.body.reason === 'engine_restart' || !seat.meter.batch(true).length) {
            finalReports.delete(report);
            return reply.body.reason === 'engine_restart' && usage.length ? 'usage_unconfirmed' : null;
          }
        } else {
          if (tries < 2) await delay(RETRY_MS);
        }
      }
      return 'end_unconfirmed';
    })().finally(() => { report.sending = null; });
    return report.sending;
  }

  async function finishSeat(seat, code) {
    if (!active(seat) || seat.finishing) return view();
    seat.finishing = true;
    flushVoice(seat, true);
    disconnect(seat);
    releaseMedia();
    await flushRows(seat);
    if (!active(seat)) return view();
    current = null;
    void retire(seat);
    return show({ state: 'ended', code });
  }

  function end(code = null) {
    if (ending) return ending;
    ++epoch;
    const seat = current;
    show({ state: 'ending', code });
    if (seat) {
      flushVoice(seat, true);
      disconnect(seat);
    }
    releaseMedia();
    ending = (async () => {
      if (seat) {
        await flushRows(seat);
        if (current === seat) current = null;
      }
      const previous = [...finalReports];
      const result = seat ? await retire(seat) : null;
      const older = await Promise.all(previous.map(reportEnd));
      await opening;
      return show({ state: 'ended', code: code ?? result ?? older.find(Boolean) ?? 'ended' });
    })().finally(() => { ending = null; });
    return ending;
  }

  // Realtime rows are idempotent, ordered, and also serve as reconnect context.
  function say(seat, who, text, asks) {
    if (!text) return;
    const row = { id: 'voice-' + newId(), who, text: trim(text, 8000), ...(asks ? { asks } : {}) };
    seat.history = seat.history.concat(row).slice(-40);
    unsaved.push({ session: seat.session, row });
    void flushRows(seat);
  }
  function keptRows(ids) {
    const kept = new Set(ids);
    for (let i = unsaved.length - 1; i >= 0; i--) if (kept.has(unsaved[i].row.id)) unsaved.splice(i, 1);
  }
  function flushRows(seat) {
    if (seat.mode !== 'realtime' || seat.engineEnded || seat.retired) return Promise.resolve();
    if (seat.writing) return seat.writing;
    seat.writing = (async () => {
      while (!seat.retired && !seat.engineEnded) {
        const rows = unsaved.filter(line => line.session === seat.session).slice(0, 20).map(line => line.row);
        if (!rows.length) return;
        const reply = await door(seat, 'rows', { rows }, 4_000);
        if (!good(reply) || !Array.isArray(reply.body?.kept) || !reply.body.kept.length) {
          if (reply.body?.state === 'ended') seat.engineEnded = reply.body.reason;
          else timer(seat, 'rows', RETRY_MS, () => void flushRows(seat));
          return;
        }
        keptRows(reply.body.kept);
      }
    })().finally(() => { seat.writing = null; });
    return seat.writing;
  }

  function send(seat, frames) {
    if (ready(seat)) for (const frame of frames) seat.connection.sockets.talk.send(frame);
  }
  /** `forThem`: she owes the person this answer; a note's reply is her own to give. */
  function watchdog(seat, forThem = seat.forThem) {
    seat.waiting = true;
    seat.forThem = forThem;
    timer(seat, 'watch', 5_000, () => {
      if (!ready(seat) || seat.paused) return;
      send(seat, talk.nudge());
      timer(seat, 'watch', 6_000, () => {
        seat.waiting = false;
        if (seat.question) seat.notes.unshift(seat.question);
        seat.question = null;
        if (seat.forThem) failed();
        show({ code: 'no_answer' });
        quietSoon(seat);
      });
    });
  }

  function newLine(seat) {
    const theirs = Boolean(seat.theirs);
    seat.theirs = false;
    return { text: '', played: 0, audio: [], whole: false, question: seat.question, theirs };
  }
  function finishLine(seat, line, part) {
    if (!line) return;
    const text = part ? part.heard + (part.heard && part.unheard ? '…' : '') : tidy(line.text);
    // A provider may replay the previous answer instead of reading the card.
    // Leave that replay unmarked so the engine can request the question again.
    const previous = line.question && seat.history.findLast(row => row.who === 'ling');
    const question = previous && previous.text === text && previous.asks !== line.question.id
      ? null : line.question;
    if (question && !seat.closedCards.has(question.id)) {
      // Marked here; whether the line asked the card is decided once, by the engine (rows.rs Line::asked_card: it puts a question).
      if (text) seat.askedCards.add(question.id);
      if (!text || part?.unheard || !line.whole) seat.notes.unshift(question);
    }
    say(seat, 'ling', text, question?.id);
    if (seat.line === line) seat.line = null;
  }
  function heardLine(seat, line) {
    if (!line?.played) return { heard: '', unheard: tidy(line?.text ?? '') };
    return heardOf({ text: tidy(line.text), spokenMs: line.played, leftMs: player.leftMs(), whole: line.whole, pace: seat.pace });
  }
  function flushVoice(seat, cut) {
    if (seat.mode !== 'realtime') return;
    untimer(seat, 'line');
    if (seat.cut) resolveCut(seat, false, false);
    const line = seat.line;
    if (line) finishLine(seat, line, cut ? heardLine(seat, line) : null);
    if (cut) player?.cut();
  }

  function cutVoice(seat) {
    const line = seat.line;
    if (!line || seat.cut) return;
    const left = player.leftMs();
    const part = heardLine(seat, line);
    // Keep only the queued tail of already completed audio for a filler.
    let bytes = Math.ceil((left + SOUND_LATE_MS) * talk.voiceRate / 1000) * 2;
    const rest = [];
    if (line.whole && left > 0) for (let i = line.audio.length - 1; i >= 0 && bytes > 0; i--) {
      const pcm = line.audio[i];
      rest.unshift(pcm.subarray(Math.max(0, pcm.length - bytes)));
      bytes -= pcm.length;
    }
    player.cut();
    if (!part.unheard && !seat.making && !rest.length) { finishLine(seat, line, part); return; }
    seat.cut = { line, part, rest, making: seat.making, hers: [] };
    seat.line = null;
  }
  function resolveCut(seat, filler, tell = true) {
    const cut = seat.cut;
    if (!cut) return;
    seat.cut = null;
    untimer(seat, 'caption');
    const { line, part, rest, hers, after } = cut;
    if (filler && rest.length) {
      if (cut.taken) { seat.dropping = { ids: [] }; seat.theirs = false; }
      seat.line = line;
      for (const pcm of rest) player.playPcm(pcm, talk.voiceRate);
      finishWhenQuiet(seat, line);
    } else {
      finishLine(seat, line, part);
      if (tell && part.unheard) send(seat, talk.cut(after, part));
    }
    if (tell) for (const item of hers) realtimeEvent(seat, item);
  }
  function finishWhenQuiet(seat, line) {
    timer(seat, 'line', 1_000, () => {
      if (seat.line !== line || seat.cut || seat.making) return;
      if (player.playing() || seat.uncaptioned) finishWhenQuiet(seat, line);
      else finishLine(seat, line, line.played ? null : { heard: '', unheard: line.text });
      quietSoon(seat);
    });
  }

  // A PROMISE WITH NO CALL (doc/session.md: A promise with no call). The wire says a reply made no call; only meaning says
  // whether it promised one. So she is asked herself, in a silent reply made while her line still plays: she makes the call or
  // nothing. The phone's `_checkPromise` (live_talk.dart) is the same; both run src/server/live_talk/promise_cases.json.
  const checking = seat => seat.check && !seat.check.slow;
  function checkPromise(seat, line) {
    if (!seat.promiseCheck || !line.theirs || line.handed || line.question || !tidy(line.text) || seat.check || seat.speaks || seat.paused || seat.handingOff) return;
    seat.check = { ids: [], calls: [], started: false, slow: false };
    send(seat, talk.silent(seat.promiseCheck));
    timer(seat, 'check', CHECK_MS, () => { if (seat.check) seat.check.slow = true; quietSoon(seat); });
  }
  /** An event of the silent check. True when nothing else is to be done with it. */
  function checkEvent(seat, item) {
    const check = seat.check;
    if (!check) return false;
    if (item.kind === 'silent_starts') { check.started = true; return true; }
    if (!check.started) {
      if (item.kind !== 'refused' || !item.reply) return false;
      endCheck(seat); // another reply was being made: theirs goes first
      return true;
    }
    if (item.kind === 'student_starts') { send(seat, talk.stop()); return false; } // their turn needs the floor
    if (!replyEvents.has(item.kind)) return false;
    if (item.kind === 'ling_item') check.ids.push(item.id);
    if (item.kind === 'tool_call') check.calls.push(item);
    if (item.kind === 'turn_over') {
      endCheck(seat);
      // Only work asked for counts. What they asked her to keep is kept by the last look, so a `remember` here is never needed.
      const call = check.calls.find(made => handsOver(made) === 'ask');
      if (call) {
        send(seat, talk.forget(check.ids.filter(id => id !== call.item)));
        callTool(seat, call, true);
        answerTools(seat, false);
      } else send(seat, talk.forget(check.ids));
      show();
    }
    return true;
  }
  function endCheck(seat) {
    seat.check = null;
    untimer(seat, 'check');
    quietSoon(seat);
  }

  const replyEvents = new Set(['ling_starts', 'ling_item', 'ling_text', 'ling_audio', 'tool_call', 'turn_over']);
  function realtimeEvent(seat, item) {
    if (checkEvent(seat, item)) return;
    if (item.kind === 'turn_over' && item.cut && seat.cut?.making) {
      seat.cut.making = false;
      seat.making = false;
      answerTools(seat, false);
      return;
    }
    if (replyEvents.has(item.kind)) {
      if (seat.cut?.taken) { seat.cut.hers.push(item); return; }
      if (seat.dropping) {
        if (item.kind === 'ling_starts') send(seat, talk.stop());
        if (item.kind === 'ling_item') seat.dropping.ids.push(item.id);
        if (item.kind === 'turn_over') { send(seat, talk.forget(seat.dropping.ids)); seat.dropping = null; quietSoon(seat); }
        return;
      }
    }
    switch (item.kind) {
      case 'student_starts':
        seat.speaks = true; seat.turn = (seat.turn ?? 0) + 1;
        if (seat.cut?.taken) resolveCut(seat, false);
        untimer(seat, 'watch'); seat.waiting = false;
        break;
      case 'cut_off': cutVoice(seat); break;
      case 'student_done':
        seat.speaks = false; seat.uncaptioned = seat.theirs = true;
        seat.said = seat.turn;
        if (seat.cut) { seat.cut.after = item.after; seat.cut.taken = true; }
        timer(seat, 'caption', 1_000, () => { seat.uncaptioned = false; resolveCut(seat, false); });
        watchdog(seat, true);
        break;
      case 'turn_withdrawn': {
        const incomplete = seat.cut && !seat.cut.rest.length;
        seat.speaks = seat.uncaptioned = false;
        resolveCut(seat, true);
        if (incomplete) watchdog(seat);
        break;
      }
      case 'student_text': {
        const asks = seat.cut?.line.question?.id;
        const hers = isHers(item.text, seat.cut?.line.text);
        const filler = Boolean(seat.cut?.rest.length && (hers || (isListening(item.text) && !seat.askedCards.size && !asks)));
        seat.uncaptioned = false;
        untimer(seat, 'caption');
        if (filler) { untimer(seat, 'watch'); seat.waiting = false; resolveCut(seat, true); break; }
        const buffered = seat.cut?.hers.splice(0) ?? [];
        resolveCut(seat, false);
        if (!hers) {
          theyWentOn(seat);
          say(seat, 'person', tidy(item.text));
          show({ heard: tidy(item.text) });
        }
        for (const next of buffered) realtimeEvent(seat, next);
        break;
      }
      case 'ling_starts':
        untimer(seat, 'watch'); seat.waiting = false;
        theyWentOn(seat); // she answers them
        if (seat.line?.whole) flushVoice(seat, true);
        seat.line ??= newLine(seat);
        seat.question = null;
        seat.making = true;
        if (snapshot.code === 'no_answer') show({ code: null });
        break;
      case 'ling_text':
        if (seat.cut && !seat.cut.taken) break;
        seat.line ??= newLine(seat);
        seat.line.text += item.text;
        show({ reply: tidy(seat.line.text) });
        break;
      case 'ling_audio': {
        if (seat.paused || (seat.cut && !seat.cut.taken)) break;
        seat.line ??= newLine(seat);
        const pcm = Uint8Array.from(atob(item.data), c => c.charCodeAt(0));
        // The ear only needs the unplayed tail, plus the output latency.
        const audio = seat.line.audio;
        audio.push(pcm);
        seat.line.played += player.playPcm(pcm, item.rate);
        let bytes = Math.ceil((player.leftMs() + SOUND_LATE_MS) * item.rate / 1000) * 2;
        let i = audio.length;
        while (i && bytes > 0) bytes -= audio[--i].length;
        if (i) audio.splice(0, i);
        break;
      }
      case 'tool_call': callTool(seat, item); break;
      case 'turn_over': {
        if (item.cut) { flushVoice(seat, true); seat.making = false; answerTools(seat, false); break; }
        if (answerTools(seat, !saidSo(seat))) break;
        seat.making = false;
        if (seat.line) {
          seat.line.whole = true;
          if (seat.line.played >= 3000) seat.pace = tidy(seat.line.text).length / seat.line.played;
          checkPromise(seat, seat.line);
          finishWhenQuiet(seat, seat.line);
        }
        break;
      }
      case 'refused': show({ code: 'service_refused' }); break;
      default: return;
    }
    show();
    quietSoon(seat);
  }

  function callTool(seat, item, promised = false) {
    music.toolBegins();
    if (item.name === HANG_UP) askHangUp(seat);
    if (seat.line && handsOver(item)) seat.line.handed = true;
    const entry = { id: item.id, name: item.name, answer: null, late: false, handsOver: Boolean(handsOver(item)), promised };
    seat.calls.set(item.id, entry);
    (seat.batch ??= []).push(entry);
    entry.request = (async () => {
      let args;
      try { args = JSON.parse(item.args); } catch { entry.answer = { state: 'failed', result: 'invalid_arguments' }; return; }
      const body = { id: item.id, name: item.name, args };
      if (item.name === 'text_side' && args?.op === 'answer') await flushRows(seat);
      if (!active(seat) || seat.engineEnded) return;
      let reply = await door(seat, 'call', body);
      if (!reply.status && active(seat)) reply = await door(seat, 'call', body);
      if (!active(seat)) return;
      const answer = good(reply) && reply.body?.state ? reply.body : { state: 'failed', result: codeOf(reply.body, 'engine_away') };
      if (answer.state === 'ended') { engineEnded(seat, answer.reason); return; }
      // A long poll can deliver the terminal result or card before the
      // earlier call response. Do not replace it with an older snapshot.
      if (entry.answer && (!pendingCall(entry.answer) || (entry.answer.state === 'waiting_for_yes' && answer.state === 'working'))) return;
      if (item.name === 'text_side' && args?.op === 'answer' && answer.state === 'done' && typeof args.card === 'string') {
        closeCard(seat, 'card-' + args.card.replace(/^card-/, ''));
      }
      callAnswered(seat, entry, answer);
    })();
  }
  function callAnswered(seat, entry, answer) {
    entry.answer = answer;
    if (entry.name === HANG_UP && answer.state !== 'done') seat.hangUp = null;
    if (entry.handsOver && answer.state === 'done') seat.handed = true;
    if (answer.sound) { music.begins(); pauseForMusic(seat); }
    show();
    if (entry.late && (!pendingCall(answer) || answer.state === 'waiting_for_yes')) {
      if (!pendingCall(answer)) seat.calls.delete(entry.id);
      if (!answer.sound) seat.notes.push({ text: quietResult(entry.name, answer) });
      quietSoon(seat);
    }
  }
  // A reply that both says she is on it and hands the work over is whole, and so is a goodbye that hangs up: asked to go on,
  // she would say it a second time.
  function saidSo(seat) {
    if (!seat.batch?.length || !tidy(seat.line?.text ?? '') || !seat.batch.every(entry => entry.handsOver || entry.name === HANG_UP)) return false;
    for (const entry of seat.batch) entry.promised = true;
    return true;
  }
  function answerTools(seat, goOn) {
    const batch = seat.batch;
    seat.batch = null;
    if (!batch?.length) return false;
    const turn = seat.turn;
    const connection = seat.connection;
    void Promise.all(batch.map(entry => entry.request)).then(() => {
      if (!active(seat)) return;
      const same = connection === seat.connection;
      const continueReply = same && goOn && turn === seat.turn && !seat.paused && !seat.cut;
      const answers = batch.map(entry => {
        const answer = entry.answer ?? { state: 'failed', result: 'engine_away' };
        entry.late = !same || pendingCall(answer);
        // She has said she is on it, and goes on no further by herself: a no is told as a note, so she can take it back.
        if (same && entry.promised && !pendingCall(answer) && answer.state !== 'done') seat.notes.push({ text: quietResult(entry.name, answer) });
        if (!entry.late) seat.calls.delete(entry.id);
        if (!same && !pendingCall(answer) && seat.calls.has(entry.id)) {
          seat.calls.delete(entry.id);
          if (!answer.sound) seat.notes.push({ text: quietResult(entry.name, answer) });
        }
        return { id: entry.id, output: JSON.stringify({ state: answer.state, result: answer.result,
          ...(answer.state === 'working' ? { note: 'The result will come later.' } : {}),
          ...(answer.state === 'waiting_for_yes' ? { note: 'The question is on screen; nothing has happened yet.' } : {}) }) };
      });
      if (same) {
        send(seat, talk.tool(answers, continueReply));
        if (continueReply) { if (seat.line) seat.line.text += ' '; watchdog(seat); }
        else if (goOn && turn === seat.turn) seat.making = false;
      }
      quietSoon(seat);
    });
    return goOn;
  }

  // The note that makes her ask a card aloud: only her line said in reply to it
  // is marked as asking the card (`finishLine`), so only that line lets their
  // words answer it.
  const questionNote = (id, text) => ({ id, text: text + '\nAsk this aloud, with the choices.' });
  // The engine refused her spoken answer to an open card: her own words never
  // asked it as marked. Queue its question again, first, unless it is already
  // the one she is asking or waits to.
  function askAgain(seat, id) {
    const text = seat.knownItems.get(id);
    if (!text || seat.closedCards.has(id) || seat.question?.id === id || seat.notes.some(note => note.id === id)) return;
    seat.askedCards.delete(id);
    seat.notes.unshift(questionNote(id, text));
  }
  function closeCard(seat, id) {
    seat.closedCards.add(id);
    seat.knownItems.delete(id);
    seat.askedCards.delete(id);
    seat.notes = seat.notes.filter(note => note.id !== id);
    if (seat.question?.id === id) seat.question = null;
  }
  function seatEvent(seat, item) {
    onEvent(item);
    if (seat.mode !== 'realtime') return;
    switch (item.kind) {
      case 'state':
        for (const value of item.items ?? []) {
          if (seat.knownItems.has(value.id) || seat.closedCards.has(value.id) || !value.text) continue;
          seat.knownItems.set(value.id, value.text);
          if (value.weight === 'tell') seat.handed = false; // she has something to say of it
          // The weight is the engine's (talk_view.rs Section::weight): a question it tells is asked aloud; one it keeps quiet is an aside.
          if (value.weight === 'tell' && value.section === 'question') seat.notes.push(questionNote(value.id, value.text));
          else if (value.weight === 'tell') seat.notes.push({ text: value.text });
          else if (value.weight === 'quiet') seat.asides.push(value.text);
        }
        break;
      case 'typed': seat.notes.push({ text: 'They typed in chat. Say briefly that your text side will answer there.' }); break;
      case 'card_closed': closeCard(seat, item.id); break;
      case 'card_unasked': askAgain(seat, item.id); break;
      case 'card_open': {
        const entry = seat.calls.get(item.call_id);
        if (entry && (!entry.answer || entry.answer.state === 'working')) callAnswered(seat, entry, { state: 'waiting_for_yes' });
        break;
      }
      case 'call': {
        const entry = seat.calls.get(item.call_id);
        if (entry) callAnswered(seat, entry, item);
        break;
      }
    }
    quietSoon(seat);
  }

  // SHE HANGS UP (doc/session.md § She hangs up): the model decides, by the tool's words (hang_up.rs). Here only the end of the
  // talk waits for the end of her goodbye, and is dropped if they go on talking. The phone's wait is `ChatVoice.hangUp`.
  function askHangUp(seat, run) {
    seat.hangUp = { said: seat.said, run };
    quietSoon(seat);
  }
  /** They said something more since she asked, or she answers what they said: the talk goes on. */
  function theyWentOn(seat) {
    if (seat.hangUp && seat.hangUp.said !== seat.said) seat.hangUp = null;
  }
  function saying(seat) {
    if (seat.speaks || player.playing()) return true;
    if (seat.mode === 'realtime') return Boolean(seat.making || seat.waiting || seat.cut || seat.dropping || seat.uncaptioned || seat.batch);
    return Boolean(seat.task || seat.speech.length || seat.transcribing || seat.sendingChat
      || [...seat.runs.values()].some(run => !run.done && (run.aloud || run.id === seat.hangUp?.run)));
  }
  function hangUpSoon(seat) {
    if (seat.timers.hangUp !== undefined || saying(seat)) return;
    timer(seat, 'hangUp', SOUND_LATE_MS + QUIET_MS, () => {
      if (seat.hangUp && ready(seat) && !seat.paused && !saying(seat)) void end();
    });
  }

  function quietSoon(seat) {
    if (!ready(seat) || seat.paused || seat.handingOff || seat.speaks || player.playing()) return;
    if (seat.hangUp) { hangUpSoon(seat); return; }
    if (seat.timers.quiet !== undefined) return;
    if (seat.mode === 'realtime') {
      if (seat.making || seat.waiting || seat.cut || seat.dropping || seat.uncaptioned || checking(seat)) return;
      for (const text of seat.asides.splice(0)) send(seat, talk.aside(text));
      if (!seat.notes.length) return;
    } else if (seat.task || seat.speech.length || ![...cards.keys()].some(id => !announced.has(id))) return;
    timer(seat, 'quiet', QUIET_MS, () => {
      if (!ready(seat) || seat.paused || seat.speaks || player.playing()) return;
      if (seat.hangUp) { hangUpSoon(seat); return; }
      if (seat.mode === 'realtime') {
        if (seat.making || seat.waiting || seat.cut || seat.dropping || seat.uncaptioned || checking(seat)) return;
        const note = seat.notes.shift();
        if (!note) return;
        seat.question = note.id ? note : null;
        send(seat, talk.note(note.text));
        watchdog(seat, false);
      } else {
        if (seat.task || seat.speech.length) return;
        for (const [id, questions] of cards) {
          if (announced.has(id)) continue;
          announced.add(id);
          const text = spokenPart((questions ?? []).map(question => question.question).join('\n'));
          if (!text) continue;
          queueSpeech(seat, text, id);
          break;
        }
      }
    });
  }

  // Cascade: only the first model segment can stream immediately. After a
  // tool boundary, a segment is not known to be the final answer until the
  // turn completes. Keep just the current candidate, not intermediate replies.
  const activeCascade = seat => Boolean(seat && active(seat) && seat.mode === 'cascade');
  function runOf(seat, id) {
    if (!seat.runs.has(id)) {
      if (seat.runs.size >= 128) seat.runs.delete(seat.runs.keys().next().value);
      seat.runs.set(id, { id, opening: '', last: '', stream: createSpokenStream(), room: SPOKEN_CHARS, said: '' });
    }
    return seat.runs.get(id);
  }
  function advanceRun(seat, run) {
    if (!run.aloud || run.spoken) return;
    const accept = pieces => {
      for (const piece of pieces) {
        run.room -= piece.length;
        if (run.room < 0) break;
        run.said += piece;
        queueSpeech(seat, piece, null, run.id);
      }
    };
    if (run.opening) { accept(run.stream.push(run.opening)); run.opening = ''; }
    if ((run.openDone || run.done) && !run.flushed) { run.flushed = true; accept(run.stream.finish()); }
    if (run.done) {
      if (run.tool) {
        const final = createSpokenStream();
        const pieces = [...final.push(run.last), ...final.finish()];
        // Some models say their answer again once the tool is back: it was heard.
        if (!run.said.includes(pieces.join(''))) accept(pieces);
      }
      run.last = '';
      run.spoken = true;
    }
  }
  function queueSpeech(seat, text, card, run) {
    seat.speech.push({ text, card, run });
    pumpSpeech(seat);
  }
  function pumpSpeech(seat) {
    if (!ready(seat) || seat.speaks || seat.task || player.playing()) return;
    while (seat.speech[0]?.card && !cards.has(seat.speech[0].card)) seat.speech.shift();
    if (!seat.speech.length) { quietSoon(seat); return; }
    const socket = seat.connection.sockets.speak;
    const id = socket.start();
    if (!id) return;
    const line = seat.speech.shift();
    const plain = piece => piece && !piece.card && !piece.waiting && piece.run === line.run;
    while (plain(line) && plain(seat.speech[0])) {
      const both = inOneBreath(line.text, seat.speech[0].text);
      if (!both) break;
      line.text = both;
      seat.speech.shift();
    }
    seat.task = { ...line, id, spokenMs: 0, whole: false };
    seat.audible = seat.task;
    socket.text(line.text);
    socket.finish();
    timer(seat, 'tts', 12_000, () => void reconnect(seat));
  }
  function speakEvent(seat, item) {
    if (seat.task?.id !== item.id) return;
    if (item.kind === 'audio') {
      if (!seat.task.waiting) seat.owed = false;
      if (!seat.task.spokenMs) seat.herWords = tail(`${seat.herWords ?? ''} ${seat.task.text}`, 200);
      seat.task.spokenMs += player.playPcm(item.data, item.rate);
      show();
    } else if (item.kind === 'task_finished' || item.kind === 'task_failed') {
      untimer(seat, 'tts');
      seat.task.whole = item.kind === 'task_finished' && !item.cancelled && seat.task.spokenMs > 0;
      seat.task = null;
      pumpSpeech(seat);
    }
  }
  function cutCascade(seat) {
    const line = seat.audible;
    const playing = player.playing();
    const left = player.leftMs();
    const part = line && (seat.task || playing) && !line.card && !line.waiting ? heardOf({ ...line, leftMs: left }) : null;
    const unsaid = seat.speech.filter(piece => !piece.card && !piece.waiting && (!line?.run || piece.run === line.run)).map(piece => piece.text);
    for (const run of seat.runs.values()) {
      if (!run.aloud || run.done) continue;
      // Never stopped: muted until its next block, then only its result is read.
      Object.assign(run, { muted: true, opening: '', last: '', stream: createSpokenStream(),
        room: SPOKEN_CHARS, said: '', tool: true, openDone: true, flushed: true });
    }
    seat.speech = [];
    seat.audible = null;
    seat.connection?.sockets.speak?.cancel();
    player.dropQueue();
    return tail([part?.unheard, ...unsaid].filter(Boolean).join(' '), 200);
  }
  function hearEvent(seat, item) {
    switch (item.kind) {
      case 'speech_started':
        if (!seat.speaks) seat.overHer = echo.soundedWithin(TOLD_LATE_MS, now());
        seat.speaks = true; seat.transcribing = false; player.duck(); untimer(seat, 'quiet'); show(); return;
      case 'speech_stopped': seat.transcribing = true; show(); return;
      case 'transcription_failed': seat.speaks = seat.transcribing = false; player.duck(false); pumpSpeech(seat); show(); return;
      case 'transcript': {
        seat.speaks = seat.transcribing = false;
        if (isHerLine(seat, item.text) || !item.text || isListening(item.text)) { player.duck(false); pumpSpeech(seat); show(); return; }
        seat.hangUp = null; // they go on talking
        seat.sendingChat = (seat.sendingChat ?? 0) + 1;
        seat.owed = true;
        seat.saidWait = false;
        const unheard = cutCascade(seat);
        seat.herWords = '';
        player.duck(false);
        show({ heard: item.text });
        const request = { project_root: '', ...(app ? { skill_name: app } : {}), ...chat, session_id: seat.session,
          message: item.text, heard: true, ...(unheard ? { unheard } : {}) };
        void Promise.resolve().then(() => sendChat(request)).then(reply => {
          if (reply?.sent === false || (Number.isFinite(reply?.status) && !good(reply))) throw new Error('chat_refused');
        }).catch(() => { if (!active(seat)) return; seat.owed = false; failed(); show({ code: 'chat_refused' }); }).finally(() => {
          seat.sendingChat--;
          if (active(seat)) show();
        });
        quietSoon(seat);
        return;
      }
    }
  }

  function resume() {
    if (!current?.paused || !ready(current) || opening || ending) return view();
    music.talkOn();
    return listenAgain(current);
  }

  // Playback may outlast the TTS task. Start the next queued sentence only
  // after the player reaches quiet, so a cut has one audible line to measure.
  function playerQuiet() {
    show();
    if (activeCascade(current)) pumpSpeech(current);
    else if (current) quietSoon(current);
  }

  function toggleMute() {
    if (!muted) sendMic(echo.end());
    muted = !muted;
    return show();
  }

  return { start, switchMode, end, resume, toggleMute, updatePage, event, view,
    subscribe(listener) { listeners.add(listener); return () => listeners.delete(listener); } };
}
