// speak-aloud.js — read a line aloud in the engine's own voice. Text in, her voice out
// (`POST /api/tts`, one WAV per clause), with `stop()` so a new press of the microphone
// cuts her off. Served by the engine at /shared/speak-aloud.js for any app page.
//
//   import { createSpeakAloud, newPlayerContext } from '/shared/speak-aloud.js';
//   const voice = createSpeakAloud({
//     fetch: (url, init) => window.fetch(url, init),
//     newAudioContext: newPlayerContext,
//   });
//   const now = await voice.status();   // { speaks, natural, reason } — read only
//   voice.prime();                      // inside a click or a press: the page lets sound run
//   voice.say('Nice to meet you.');     // returns when she has finished, or was cut off
//   voice.stop();                       // press to talk, a switch turned off, a page leaving
//
// Whether this Mac can speak is asked of the engine (`GET /api/tts`) and starts nothing: no
// fetch, no model load, no clip made. `natural` says the line will be in her own voice;
// without it the engine speaks with a system voice. The page decides WHEN a line is read
// (the lesson's rule is scripts/voice.mjs); this file only reads what it is handed.
//
// Two players read a line out of /api/tts and play it: this one, for an app's page, and
// the companion's (ui/src/lib/eventHandlers/yinyue.ts `play`), which is tied to her avatar
// and the pet store (lip-sync, bubble, gestures). Two users, so both stay (doc/code-style.md
// principle 5); a change in how a line is cut into clauses or queued is looked at in both.
//
// Pure of the page: the fetch and the audio context are handed in, so node tests drive it
// with fakes (tests/shared/speak-aloud.test.mjs).

/** The longest clause asked of the voice, in characters. The engine cuts a line again
 *  (it drifts on long ones); this only keeps the first sound near. */
export const CLAUSE_CHARS = 240;

/** The most of one answer that is read aloud in Work mode, in characters (three to four minutes of Chinese). An answer is
 *  read to its end, as the person who asked aloud may not be looking (Hanli 2026-12-28); this only stops a flood,
 *  at the end of a sentence. The phone's `speakable.dart` holds the same number. */
export const SPOKEN_CHARS = 1000;

/** What a reply is as it is said: Markdown marks, code and links reduced to the words. */
export function plainSpeech(text) {
  return String(text ?? '')
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/`([^`]*)`/g, '$1')
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/^\s{0,3}(#{1,6}|>|[-*+]|\d+[.)])\s+/gm, '')
    .replace(/[*_~]{1,3}/g, '')
    .replace(/[ \t]+/g, ' ')
    .trim();
}

// A full stop inside a number (3.5) or a name (U.S.A) is not an end: ASCII marks end a sentence before a space.
const SENTENCE_END = /(?<=[.!?…])\s+|(?<=[。！？])\s*|\n+/;

/** A line cut into the clauses she is asked for one by one: at a sentence end or a line
 *  break, short ones joined up to [CLAUSE_CHARS], a long one cut at a space or a comma. */
export function clausesOf(text) {
  const pieces = sentencePieces(plainSpeech(text));
  const clauses = [];
  for (const piece of pieces.flatMap(cutLong)) {
    const last = clauses.length - 1;
    if (last >= 0 && clauses[last].length + 1 + piece.length <= CLAUSE_CHARS) clauses[last] = joinSpeech(clauses[last], piece);
    else clauses.push(piece);
  }
  return clauses;
}

const sentencePieces = (text) => text.split(SENTENCE_END).map((p) => p.trim()).filter(Boolean);
const joinSpeech = (before, after) => before ? before + (/[。！？]$/.test(before) ? '' : ' ') + after : after;

// Where something shown, not said (inline code, a path, a URL, a file name, a
// picture) was taken out of a sentence. Such a sentence would sound broken
// ("I checked and."), so it is not spoken at all: the next whole one is.
const LOST = '\u2063';

// Strip display-only blocks before plainSpeech flattens Markdown into words.
function speakableText(text) {
  let fence = null;
  let list = false;
  const lines = [];
  for (const line of String(text ?? '').split(/\r?\n/)) {
    const mark = /^\s*(`{3,}|~{3,})(.*)$/.exec(line);
    if (fence) {
      if (mark && mark[1][0] === fence[0] && mark[1].length >= fence.length && !mark[2].trim()) fence = null;
      continue;
    }
    if (mark) { fence = mark[1]; continue; }
    const item = /^\s*(?:[-*+]|\d+[.)])\s+(?=\S)/.exec(line);
    if (item || (list && /^\s+\S/.test(line))) { list = true; lines.push(line.slice(item?.[0].length ?? 0).trim()); continue; }
    if (/^(?: {4}|\t)/.test(line)) continue;
    if (line.trim()) list = false;
    if (line.includes('|') || /^\s*(?:[-=_*]\s*){3,}$/.test(line)) continue;
    lines.push(line);
  }
  const clean = lines.join('\n')
    .replace(/<!--[^]*?(?:-->|$)|<(pre|code)\b[^>]*>[^]*?(?:<\/\1\s*>|$)/gi, ' ')
    .replace(/(`+)[^\n]*?(?:\1|(?=\n|$))/g, ` ${LOST} `)
    .replace(/!\[[^\]\n]*\](?:\([^\n]*?\)|\[[^\]\n]*\])?/g, ` ${LOST} `)
    .replace(/\[([^\]\n]*)\]\([^\n]*?\)/g, '$1')
    // URLs, slash paths (absolute or relative), Windows paths, and bare filenames.
    // Keep trailing sentence punctuation, not the path it was attached to.
    .replace(/(?:\b[a-z][a-z0-9+.-]*:\/\/|\bwww\.|\bmailto:|\b[A-Za-z]:[\\/]|[~.]{1,2}[\\/]|[\\/]|[A-Za-z0-9_.-]+[\\/])[^\s<>「」“”"'`，。！？；、]*/giu, keepEnd)
    .replace(/(?<![\w.])(?:[\w-]+\.)+[a-z][a-z0-9]{1,11}\b/gi, ` ${LOST} `);
  return plainSpeech(clean).replace(/[ \t]+([,.!?;:，。！？；：、])/g, '$1');
}

function keepEnd(token) {
  return ` ${LOST}` + (token.match(/[.!?,;:)\]]+$/)?.[0] ?? '');
}

function speakablePieces(text, final) {
  const clean = speakableText(text);
  const pieces = sentencePieces(clean);
  // A streamed ASCII period needs its following space (3.5, filenames,
  // abbreviations); Chinese punctuation is unambiguous at the end of a delta.
  if (!final && !/[。！？]$/.test(clean) && !/\n[ \t]*$/.test(text)
      && !(/[.!?…]$/.test(clean) && /\s$/.test(text))) pieces.pop();
  return pieces.filter((piece) => !piece.includes(LOST) && /[\p{L}\p{N}]/u.test(piece));
}

/** Whole clauses from the start, up to [room] characters. */
function withinRoom(clauses, room) {
  const out = [];
  for (const clause of clauses) {
    room -= clause.length;
    if (room < 0) break;
    out.push(clause);
  }
  return out;
}

/** The speakable words of a whole reply segment. */
export function spokenPart(text) {
  return withinRoom(speakablePieces(text, true).flatMap(cutLong), SPOKEN_CHARS).reduce(joinSpeech, '');
}

/** One extractor per streamed segment. push(delta) returns newly completed
 *  sentences; finish() can return an unpunctuated last line. The caller owns
 *  run IDs and the joint budget across the pre-tool and final segments. */
export function createSpokenStream() {
  let text = '';
  let sent = 0;
  let done = false;
  function take(final) {
    if (done) return [];
    const clauses = speakablePieces(text, final).flatMap(cutLong);
    const kept = withinRoom(clauses, SPOKEN_CHARS);
    const next = kept.slice(sent);
    sent += next.length;
    done = final || kept.length < clauses.length;
    if (done) text = '';
    return next;
  }
  return {
    push(delta) { if (!done) text += delta; return take(false); },
    finish() { return take(true); },
  };
}

/** [next] said in one breath with [line], or null: a pause is left after words with no end mark (an item of a list). */
export function inOneBreath(line, next) {
  const both = joinSpeech(line, next);
  return /[.!?…。！？]$/.test(line) && both.length <= CLAUSE_CHARS ? both : null;
}

function cutLong(piece) {
  const out = [];
  let rest = piece;
  while (rest.length > CLAUSE_CHARS) {
    const window = rest.slice(0, CLAUSE_CHARS);
    const at = Math.max(window.lastIndexOf(' '), window.lastIndexOf(','), window.lastIndexOf('，'), window.lastIndexOf('、'));
    const cut = at > CLAUSE_CHARS / 2 ? at + 1 : CLAUSE_CHARS;
    out.push(rest.slice(0, cut).trim());
    rest = rest.slice(cut).trim();
  }
  if (rest) out.push(rest);
  return out;
}

/**
 * One reader. `deps`:
 *   fetch(url, init)    the page's own `fetch` (data channel); read at call time.
 *   newAudioContext()   the page's audio context (`newPlayerContext`); made on first use.
 * @returns {{
 *   status(): Promise<{ speaks: boolean, natural: boolean, reason: string|null, failed?: true }>,
 *   prime(): void,
 *   say(text: string): Promise<{ spoken: boolean }>,
 *   stop(): void,
 *   speaking(): boolean,
 *   subscribe(fn: () => void): () => void,
 * }}
 */
export function createSpeakAloud(deps) {
  let generation = 0; // bumped by every say and stop: an older line's work is dropped
  let queued = [];
  let endLine = null; // ends the line being said (its `say` returns), when stop or a newer line comes
  let ctx = null;
  let speaking = false;
  const listeners = new Set();
  const emit = () => { for (const fn of [...listeners]) fn(); };
  const setSpeaking = (on) => { if (speaking !== on) { speaking = on; emit(); } };

  async function status() {
    try {
      const reply = await deps.fetch('/api/tts', { method: 'GET', headers: {} });
      const body = await reply.json().catch(() => ({}));
      if (!reply.ok) return { speaks: false, natural: false, reason: null, failed: true };
      return {
        speaks: body.speaks === true,
        natural: body.natural === true,
        reason: typeof body.reason === 'string' && body.reason ? body.reason : null,
      };
    } catch {
      return { speaks: false, natural: false, reason: null, failed: true };
    }
  }

  function context() {
    ctx ??= deps.newAudioContext();
    return ctx;
  }

  /** Inside a click or a press, the one moment a page lets sound run. */
  function prime() {
    try { void context().resume().catch(() => undefined); } catch { /* the page has no sound */ }
  }

  async function clip(text) {
    const reply = await deps.fetch('/api/tts', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ text }),
    });
    if (!reply.ok) throw new Error(`tts ${reply.status}`);
    return reply.arrayBuffer();
  }

  function stopSounds() {
    const sounding = queued;
    queued = [];
    for (const src of sounding) {
      src.onended = null;
      try { src.stop(); } catch { /* it had ended */ }
    }
  }

  function endCurrent() {
    const end = endLine;
    endLine = null;
    end?.();
  }

  async function say(text) {
    const mine = ++generation;
    stopSounds();
    endCurrent();
    const clauses = clausesOf(text);
    if (!clauses.length) { setSpeaking(false); return { spoken: false }; }
    setSpeaking(true);
    let finished = null;
    const ended = new Promise((resolve) => { finished = resolve; });
    endLine = finished;
    let playing = 0;
    let allQueued = false;
    const settle = () => { if (allQueued && playing === 0) finished(); };
    let any = false;
    try {
      const audio = context();
      if (audio.state === 'suspended') await audio.resume();
      let next = clip(clauses[0]);
      let queueEnd = 0;
      for (let i = 0; i < clauses.length; i++) {
        const bytes = await next;
        if (mine !== generation) return { spoken: false };
        // Pipeline: the next clause is made while this one decodes and plays.
        if (i + 1 < clauses.length) {
          next = clip(clauses[i + 1]);
          next.catch(() => undefined); // awaited above; never an unhandled rejection
        }
        const buffer = await audio.decodeAudioData(bytes);
        if (mine !== generation) return { spoken: false };
        const at = Math.max(audio.currentTime, queueEnd);
        const src = audio.createBufferSource();
        src.buffer = buffer;
        src.connect(audio.destination);
        playing++;
        src.onended = () => { playing--; queued = queued.filter((q) => q !== src); settle(); };
        src.start(at);
        queued.push(src);
        queueEnd = at + buffer.duration;
        any = true;
      }
      allQueued = true;
      settle();
      await ended;
      return { spoken: mine === generation && any };
    } catch {
      // Nothing is said, or she stops where she was: never a sentence of the page's own.
      return { spoken: any && mine === generation };
    } finally {
      if (mine === generation) setSpeaking(false);
    }
  }

  function stop() {
    generation++;
    stopSounds();
    endCurrent();
    setSpeaking(false);
  }

  return {
    status,
    prime,
    say,
    stop,
    speaking: () => speaking,
    subscribe(fn) {
      listeners.add(fn);
      return () => { listeners.delete(fn); };
    },
  };
}

// Lingyu's live.js player: each decoded piece starts where the last ends.
// This version also plays raw PCM16LE (base64 realtime or binary duplex TTS),
// and has one gain node so listening sounds can duck instead of stopping it.
const STREAM_LEAD_S = 0.05;
const STREAM_RATE = 24000;

function pcmSamples(pcm) {
  if (typeof pcm === 'string') pcm = Uint8Array.from(atob(pcm), c => c.charCodeAt(0));
  const bytes = ArrayBuffer.isView(pcm) ? new DataView(pcm.buffer, pcm.byteOffset, pcm.byteLength) : new DataView(pcm);
  const samples = new Float32Array(Math.floor(bytes.byteLength / 2));
  for (let i = 0; i < samples.length; i++) samples[i] = bytes.getInt16(2 * i, true) / 0x8000;
  return samples;
}

export function createStreamPlayer(newContext = newPlayerContext, quiet = () => {}) {
  let ctx = null;
  let gain = null;
  let next = 0;
  let ducked = false;
  const sources = new Set();
  function context() {
    if (!ctx) {
      ctx = newContext();
      gain = ctx.createGain();
      gain.gain.value = ducked ? 0.2 : 1;
      gain.connect(ctx.destination);
    }
    return ctx;
  }
  function play(samples, rate = STREAM_RATE) {
    if (!samples.length) return 0;
    const c = context();
    const buffer = c.createBuffer(1, samples.length, rate);
    buffer.getChannelData(0).set(samples);
    const source = c.createBufferSource();
    source.buffer = buffer;
    source.connect(gain);
    // Lead only at the start of a run (or after an underrun), not between pieces.
    const at = next > c.currentTime ? next : c.currentTime + STREAM_LEAD_S;
    source.start(at);
    next = at + buffer.duration;
    sources.add(source);
    source.onended = () => {
      source.disconnect();
      if (sources.delete(source) && !sources.size) quiet();
    };
    return buffer.duration * 1000;
  }
  const playing = () => Boolean(ctx) && sources.size > 0 && next > ctx.currentTime;
  function cut() {
    const hadAudio = sources.size > 0;
    for (const source of sources) {
      source.onended = null;
      try { source.stop(); } catch { /* already over */ }
      source.disconnect();
    }
    sources.clear();
    next = 0;
    if (hadAudio) quiet();
  }
  return {
    prime() { try { void context().resume().catch(() => undefined); } catch { /* no audio */ } },
    play,
    playPcm(pcm, rate = STREAM_RATE) { return play(pcmSamples(pcm), rate); },
    duck(on = true) {
      ducked = on;
      if (gain) gain.gain.value = on ? 0.2 : 1;
    },
    /** A short sound of the page's own beside her voice: no part of her line, so neither cut, ducked nor counted. */
    tone(pcm, rate = STREAM_RATE) {
      const samples = pcmSamples(pcm);
      const c = context();
      const buffer = c.createBuffer(1, samples.length, rate);
      buffer.getChannelData(0).set(samples);
      const source = c.createBufferSource();
      source.buffer = buffer;
      source.connect(c.destination);
      source.onended = () => source.disconnect();
      source.start(c.currentTime + STREAM_LEAD_S);
    },
    cut,
    dropQueue: cut,
    playing,
    leftMs: () => playing() ? (next - ctx.currentTime) * 1000 : 0,
    close() {
      cut();
      if (ctx) void ctx.close().catch(() => undefined);
      ctx = gain = null;
      ducked = false;
    },
  };
}

/** The page's audio context for playing a line. */
export function newPlayerContext() {
  const Ctor = window.AudioContext ?? window.webkitAudioContext;
  return new Ctor();
}
